// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where backup files go: the server's local backup folder, or an SFTP
//! server whose host key is pinned. Files are written under a `.partial`
//! name and renamed when complete, so a half-written backup never looks
//! like a backup.

use super::schedule::parse_file_name;
use opnterm_proto::{BackupFile, SftpTarget};
use russh::client;
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const INACTIVITY: Duration = Duration::from_secs(60);

/// Newest first; only files this server named.
fn sorted(mut files: Vec<BackupFile>) -> Vec<BackupFile> {
    files.sort_by_key(|f| std::cmp::Reverse(f.created_at));
    files
}

fn entry(name: String, size: u64) -> Option<BackupFile> {
    let created_at = parse_file_name(&name)?;
    Some(BackupFile {
        name,
        size,
        created_at,
    })
}

// ------------------------------------------------------------------ local

pub fn local_available(dir: &Path) -> bool {
    std::fs::metadata(dir).is_ok_and(|m| m.is_dir() && !m.permissions().readonly())
        && probe_write(dir)
}

fn probe_write(dir: &Path) -> bool {
    let p = dir.join(".opnterm-write-test");
    let ok = std::fs::write(&p, b"").is_ok();
    let _ = std::fs::remove_file(&p);
    ok
}

/// Copies `src` into `dir` as `name` (via `name.partial`, synced, renamed).
pub fn local_put(dir: &Path, src: &Path, name: &str) -> Result<u64, String> {
    let fail = |what: &str, e: std::io::Error| format!("backup folder: {what}: {e}");
    if !std::fs::metadata(dir).is_ok_and(|m| m.is_dir()) {
        return Err(format!(
            "the backup folder {} does not exist (set OPNTERM_BACKUP_DIR in .env and \
             re-run the installer)",
            dir.display()
        ));
    }
    let partial: PathBuf = dir.join(format!(".{name}.partial"));
    let size = std::fs::copy(src, &partial).map_err(|e| fail("cannot write", e))?;
    let sync = std::fs::File::open(&partial).and_then(|f| f.sync_all());
    if let Err(e) = sync {
        let _ = std::fs::remove_file(&partial);
        return Err(fail("cannot write", e));
    }
    std::fs::rename(&partial, dir.join(name)).map_err(|e| {
        let _ = std::fs::remove_file(&partial);
        fail("cannot rename", e)
    })?;
    Ok(size)
}

pub fn local_list(dir: &Path) -> Result<Vec<BackupFile>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("backup folder: cannot list: {e}"))?;
    let mut files = Vec::new();
    for e in rd.flatten() {
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
        files.extend(entry(name, size));
    }
    Ok(sorted(files))
}

pub fn local_remove(dir: &Path, name: &str) -> Result<(), String> {
    debug_assert!(parse_file_name(name).is_some());
    std::fs::remove_file(dir.join(name)).map_err(|e| format!("backup folder: cannot delete: {e}"))
}

// ------------------------------------------------------------------- sftp

/// OpenSSH-style fingerprint: `SHA256:<base64 without padding>`.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

#[derive(Default)]
struct Seen {
    fingerprint: Option<String>,
    key_type: Option<String>,
}

struct Handler {
    /// None: probe (record and refuse). Some: accept only this fingerprint.
    expect: Option<String>,
    seen: Arc<Mutex<Seen>>,
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Only a plain host key can be pinned by fingerprint.
        let PublicKeyOrCertificate::PublicKey { key, .. } = server_public_key else {
            return Ok(false);
        };
        let fp = fingerprint(key);
        let ok = self.expect.as_deref() == Some(fp.as_str());
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        seen.fingerprint = Some(fp);
        seen.key_type = Some(key.algorithm().to_string());
        Ok(ok)
    }
}

pub fn valid_target(t: &SftpTarget) -> Result<(), &'static str> {
    let bad = |s: &str| s.is_empty() || s.len() > 255 || s.chars().any(|c| c.is_control());
    if bad(&t.host) || t.host.contains(char::is_whitespace) {
        return Err("enter the SFTP server's host name");
    }
    if t.port == 0 {
        return Err("the SFTP port must be 1-65535");
    }
    if bad(&t.username) {
        return Err("enter the SFTP user name");
    }
    if bad(&t.directory) {
        return Err("enter the folder on the SFTP server");
    }
    if !t.host_key.starts_with("SHA256:") || t.host_key.len() > 100 {
        return Err("check the SFTP server's host key first");
    }
    Ok(())
}

async fn handshake(
    host: &str,
    port: u16,
    expect: Option<String>,
) -> (Result<client::Handle<Handler>, String>, Arc<Mutex<Seen>>) {
    let config = Arc::new(client::Config {
        inactivity_timeout: Some(INACTIVITY),
        ..Default::default()
    });
    let seen = Arc::new(Mutex::new(Seen::default()));
    let handler = Handler {
        expect,
        seen: seen.clone(),
    };
    let r = tokio::time::timeout(
        CONNECT_TIMEOUT,
        client::connect(config, (host, port), handler),
    )
    .await;
    let r = match r {
        Err(_) => Err(format!("SFTP: {host}:{port} did not answer in time")),
        Ok(Err(e)) => Err(format!("SFTP: cannot connect to {host}:{port}: {e}")),
        Ok(Ok(h)) => Ok(h),
    };
    (r, seen)
}

/// Connects without trusting anything and returns the host key
/// (fingerprint, type) for the admin to confirm.
pub async fn probe(host: &str, port: u16) -> Result<(String, String), String> {
    let (r, seen) = handshake(host, port, None).await;
    let seen = seen.lock().unwrap_or_else(|e| e.into_inner());
    match (seen.fingerprint.clone(), seen.key_type.clone()) {
        (Some(fp), Some(kt)) => Ok((fp, kt)),
        _ => Err(r
            .err()
            .unwrap_or_else(|| "SFTP: the server sent no host key".into())),
    }
}

pub struct Sftp {
    session: SftpSession,
    dir: String,
    _handle: client::Handle<Handler>,
}

impl Sftp {
    pub async fn connect(t: &SftpTarget, key: &PrivateKey) -> Result<Sftp, String> {
        let (r, seen) = handshake(&t.host, t.port, Some(t.host_key.clone())).await;
        let mut handle = match r {
            Ok(h) => h,
            Err(e) => {
                let got = seen
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .fingerprint
                    .clone();
                return Err(match got {
                    Some(fp) if fp != t.host_key => format!(
                        "SFTP: the host key of {} changed (now {fp}); backups stopped. If the \
                         server was reinstalled, check its key and save the backup settings \
                         again",
                        t.host
                    ),
                    _ => e,
                });
            }
        };
        let auth = handle
            .authenticate_publickey(
                &t.username,
                PrivateKeyWithHashAlg::new(Arc::new(key.clone()), None),
            )
            .await
            .map_err(|e| format!("SFTP: sign-in failed: {e}"))?;
        if !auth.success() {
            return Err(format!(
                "SFTP: {} did not accept this server's key for {}; add the key shown in \
                 Settings to its authorized_keys",
                t.host, t.username
            ));
        }
        let channel = handle
            .channel_open_session()
            .await
            .map_err(|e| format!("SFTP: {e}"))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| format!("SFTP: {e}"))?;
        let session = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| format!("SFTP is not available on {}: {e}", t.host))?;
        Ok(Sftp {
            session,
            dir: t.directory.trim_end_matches('/').to_string(),
            _handle: handle,
        })
    }

    fn path(&self, name: &str) -> String {
        if self.dir.is_empty() {
            format!("/{name}")
        } else {
            format!("{}/{name}", self.dir)
        }
    }

    pub async fn put(&self, src: &Path, name: &str) -> Result<u64, String> {
        let partial = self.path(&format!(".{name}.partial"));
        let mut local = tokio::fs::File::open(src)
            .await
            .map_err(|e| format!("cannot read the backup: {e}"))?;
        let mut remote = self
            .session
            .create(partial.clone())
            .await
            .map_err(|e| format!("SFTP: cannot create a file in {}: {e}", self.dir))?;
        let copied = tokio::io::copy(&mut local, &mut remote).await;
        let closed = remote.shutdown().await;
        let size = match (copied, closed) {
            (Ok(n), Ok(())) => n,
            (Err(e), _) | (_, Err(e)) => {
                let _ = self.session.remove_file(partial).await;
                return Err(format!("SFTP: upload failed: {e}"));
            }
        };
        if let Err(e) = self.session.rename(partial.clone(), self.path(name)).await {
            let _ = self.session.remove_file(partial).await;
            return Err(format!("SFTP: cannot rename the upload: {e}"));
        }
        Ok(size)
    }

    pub async fn list(&self) -> Result<Vec<BackupFile>, String> {
        let dir = if self.dir.is_empty() { "/" } else { &self.dir };
        let rd = self
            .session
            .read_dir(dir)
            .await
            .map_err(|e| format!("SFTP: cannot list {dir}: {e}"))?;
        Ok(sorted(
            rd.filter_map(|e| entry(e.file_name(), e.metadata().size.unwrap_or(0)))
                .collect(),
        ))
    }

    pub async fn remove(&self, name: &str) -> Result<(), String> {
        debug_assert!(parse_file_name(name).is_some());
        self.session
            .remove_file(self.path(name))
            .await
            .map_err(|e| format!("SFTP: cannot delete an old backup: {e}"))
    }

    pub async fn close(self) {
        let _ = self.session.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_put_list_remove() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::write(&src, b"abc").unwrap();
        let out = dir.path().join("out");
        assert!(
            local_put(&out, &src, "x")
                .unwrap_err()
                .contains("does not exist")
        );
        std::fs::create_dir(&out).unwrap();
        assert!(local_available(&out));
        let a = super::super::schedule::file_name(100);
        let b = super::super::schedule::file_name(200);
        assert_eq!(local_put(&out, &src, &a).unwrap(), 3);
        local_put(&out, &src, &b).unwrap();
        std::fs::write(out.join("unrelated.obak"), b"").unwrap();
        let l = local_list(&out).unwrap();
        assert_eq!(
            l.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            [b.as_str(), a.as_str()]
        );
        assert_eq!(l[0].size, 3);
        local_remove(&out, &a).unwrap();
        assert_eq!(local_list(&out).unwrap().len(), 1);
        assert!(out.join("unrelated.obak").exists());
        assert!(
            !std::fs::read_dir(&out)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".partial"))
        );
    }

    #[test]
    fn target_validation() {
        let ok = SftpTarget {
            host: "nas.lan".into(),
            port: 22,
            username: "backup".into(),
            directory: "/volume1/opnterm".into(),
            host_key: "SHA256:abc".into(),
        };
        assert!(valid_target(&ok).is_ok());
        for t in [
            SftpTarget {
                host: "".into(),
                ..ok.clone()
            },
            SftpTarget {
                host: "a b".into(),
                ..ok.clone()
            },
            SftpTarget {
                port: 0,
                ..ok.clone()
            },
            SftpTarget {
                username: "".into(),
                ..ok.clone()
            },
            SftpTarget {
                directory: "a\nb".into(),
                ..ok.clone()
            },
            SftpTarget {
                host_key: "MD5:xx".into(),
                ..ok.clone()
            },
        ] {
            assert!(valid_target(&t).is_err(), "{t:?}");
        }
    }
}
