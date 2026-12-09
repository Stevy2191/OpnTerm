// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving files to a backup destination (#21), for the desktop and the
//! phone: a folder on this computer, a folder on a host over SFTP, or a
//! share over SMB (the pure-Rust `smb2` client, so no share is mounted).
//!
//! [`open`] connects once; [`DestConn::save`] then writes each file with
//! [`opnterm_core::destinations::save`] (temporary name and rename,
//! retention, "only when changed"). SFTP signs in like a script run: with
//! the host's saved credential, and an unknown host key is refused.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use opnterm_core::destinations::{
    DestFs, Destination, Listed, Place, Saved, plain_error, save as save_file,
};
use opnterm_core::output_name::NameVars;
use opnterm_ssh::client::SshClient;
use opnterm_ssh::sftp::{Remote, SftpDest};
use zeroize::Zeroizing;

use crate::{CredentialPrompter, Target, open_client};

/// How long connecting to an SMB server may take.
const SMB_TIMEOUT: Duration = Duration::from_secs(15);

/// What [`open`] needs besides the destination.
pub enum Access {
    /// A folder destination.
    Folder,
    /// The SFTP destination's host.
    Sftp {
        target: Box<Target>,
        prompter: Arc<dyn CredentialPrompter>,
    },
    /// The SMB destination's sign-in (all empty: as a guest).
    Smb {
        username: String,
        domain: String,
        password: Zeroizing<String>,
    },
}

/// A destination, connected.
pub struct DestConn {
    dest: Destination,
    inner: Inner,
}

enum Inner {
    Folder(FolderDest),
    Sftp(Box<SftpConn>),
    Smb(Box<SmbDest>),
}

struct SftpConn {
    client: SshClient,
    remote: Remote,
    path: String,
}

/// Connects to `dest`. The error is a sentence.
pub async fn open(dest: &Destination, access: Access) -> Result<DestConn, String> {
    let inner = match (&dest.place, access) {
        (Place::Folder { path }, _) => {
            let base = PathBuf::from(path.trim());
            if !base.is_dir() {
                return Err(format!("The folder {} is not there.", base.display()));
            }
            Inner::Folder(FolderDest { base })
        }
        (Place::Sftp { path, .. }, Access::Sftp { target, prompter }) => {
            let (client, _) = open_client(&target, prompter)
                .await
                .map_err(|e| e.to_string())?;
            let remote = match Remote::on(&client).await {
                Ok(r) => r,
                Err(e) => {
                    client.close().await;
                    return Err(e.to_string());
                }
            };
            Inner::Sftp(Box::new(SftpConn {
                client,
                remote,
                path: path.clone(),
            }))
        }
        (
            Place::Smb {
                server,
                share,
                path,
                ..
            },
            Access::Smb {
                username,
                domain,
                password,
            },
        ) => Inner::Smb(Box::new(
            SmbDest::open(server, share, path, &username, &domain, &password).await?,
        )),
        _ => return Err("The destination and its sign-in do not match.".into()),
    };
    Ok(DestConn {
        dest: dest.clone(),
        inner,
    })
}

/// Seconds since 1970.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl DestConn {
    pub fn destination(&self) -> &Destination {
        &self.dest
    }

    /// Writes one file; the error is a sentence.
    pub async fn save(&mut self, vars: &NameVars, bytes: &[u8]) -> Result<Saved, String> {
        let r = match &mut self.inner {
            Inner::Folder(f) => save_file(f, &self.dest, vars, bytes, now()).await,
            Inner::Sftp(c) => {
                let mut f = SftpDest::new(&c.remote, &c.path);
                save_file(&mut f, &self.dest, vars, bytes, now()).await
            }
            Inner::Smb(s) => save_file(s.as_mut(), &self.dest, vars, bytes, now()).await,
        };
        r.map_err(|e| plain_error(&e))
    }

    pub async fn close(self) {
        match self.inner {
            Inner::Folder(_) => {}
            Inner::Sftp(c) => {
                c.remote.close().await;
                c.client.close().await;
            }
            Inner::Smb(s) => s.close().await,
        }
    }
}

/// A folder on this computer.
struct FolderDest {
    base: PathBuf,
}

impl FolderDest {
    fn path(&self, parts: &[String]) -> PathBuf {
        let mut p = self.base.clone();
        p.extend(parts);
        p
    }
}

fn io(what: &str, p: &std::path::Path, e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::StorageFull {
        return "The destination is full; the earlier files are kept.".into();
    }
    format!("Could not {what} {}: {e}", p.display())
}

impl DestFs for FolderDest {
    async fn list(&mut self, dir: &[String]) -> Result<Vec<Listed>, String> {
        let p = self.path(dir);
        let rd = match std::fs::read_dir(&p) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io("read", &p, e)),
        };
        Ok(rd
            .flatten()
            .map(|e| {
                let meta = e.metadata().ok();
                Listed {
                    name: e.file_name().to_string_lossy().into_owned(),
                    modified: meta
                        .as_ref()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_secs()),
                    folder: meta.is_some_and(|m| m.is_dir()),
                }
            })
            .collect())
    }

    async fn make_dirs(&mut self, dir: &[String]) -> Result<(), String> {
        let p = self.path(dir);
        std::fs::create_dir_all(&p).map_err(|e| io("create", &p, e))
    }

    async fn read(&mut self, path: &[String]) -> Result<Vec<u8>, String> {
        let p = self.path(path);
        std::fs::read(&p).map_err(|e| io("read", &p, e))
    }

    async fn write(&mut self, path: &[String], bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let p = self.path(path);
        let mut f = std::fs::File::create(&p).map_err(|e| io("create", &p, e))?;
        f.write_all(bytes).map_err(|e| io("write", &p, e))?;
        f.sync_all().map_err(|e| io("write", &p, e))
    }

    async fn replace(&mut self, from: &[String], to: &[String]) -> Result<(), String> {
        let (a, b) = (self.path(from), self.path(to));
        std::fs::rename(&a, &b).map_err(|e| io("rename", &a, e))
    }

    async fn remove(&mut self, path: &[String]) -> Result<(), String> {
        let p = self.path(path);
        std::fs::remove_file(&p).map_err(|e| io("delete", &p, e))
    }
}

/// A folder in an SMB share.
struct SmbDest {
    client: smb2::SmbClient,
    tree: smb2::Tree,
    base: Vec<String>,
}

/// An SMB failure as a sentence.
fn smb_error(what: &str, path: &str, e: &smb2::Error) -> String {
    use smb2::ErrorKind as K;
    match e.kind() {
        K::DiskFull => "The destination is full; the earlier files are kept.".into(),
        K::AuthRequired => "The server refused the user name or password.".into(),
        K::AccessDenied => format!("Permission denied: {what} {path}."),
        K::ConnectionLost | K::TimedOut => format!("The server stopped answering ({e})."),
        _ => format!("Could not {what} {path}: {e}"),
    }
}

impl SmbDest {
    async fn open(
        server: &str,
        share: &str,
        path: &str,
        username: &str,
        domain: &str,
        password: &str,
    ) -> Result<SmbDest, String> {
        let server = server.trim();
        let addr = if server.contains(':') && !server.starts_with('[') {
            server.to_string()
        } else {
            format!("{server}:445")
        };
        let config = smb2::ClientConfig {
            addr,
            timeout: SMB_TIMEOUT,
            username: username.to_string(),
            password: password.to_string(),
            domain: domain.to_string(),
            ..Default::default()
        };
        let mut client = smb2::SmbClient::connect(config).await.map_err(|e| {
            use smb2::ErrorKind as K;
            match e.kind() {
                K::AuthRequired | K::AccessDenied => {
                    "The server refused the user name or password.".to_string()
                }
                _ => format!("Could not connect to {server}: {e}"),
            }
        })?;
        let tree = client.connect_share(share.trim()).await.map_err(|e| {
            if e.kind() == smb2::ErrorKind::NotFound {
                format!("{server} has no share named {}.", share.trim())
            } else {
                smb_error("open the share", share, &e)
            }
        })?;
        Ok(SmbDest {
            client,
            tree,
            base: opnterm_core::destinations::path_parts(path),
        })
    }

    fn path(&self, parts: &[String]) -> String {
        self.base
            .iter()
            .chain(parts)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("/")
    }

    async fn close(mut self) {
        let _ = self.client.disconnect_share(&self.tree).await;
    }
}

impl DestFs for SmbDest {
    async fn list(&mut self, dir: &[String]) -> Result<Vec<Listed>, String> {
        let p = self.path(dir);
        match self.client.list_directory(&mut self.tree, &p).await {
            Ok(v) => Ok(v
                .into_iter()
                .filter(|e| e.name != "." && e.name != "..")
                .map(|e| Listed {
                    modified: e
                        .modified
                        .to_system_time()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_secs()),
                    folder: e.is_directory,
                    name: e.name,
                })
                .collect()),
            Err(e) if e.kind() == smb2::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(smb_error("list", &p, &e)),
        }
    }

    async fn make_dirs(&mut self, dir: &[String]) -> Result<(), String> {
        let all: Vec<String> = self.base.iter().chain(dir).cloned().collect();
        for n in 1..=all.len() {
            let p = all[..n].join("/");
            match self.client.create_directory(&self.tree, &p).await {
                Ok(()) => {}
                Err(e) if e.kind() == smb2::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(smb_error("create", &p, &e)),
            }
        }
        Ok(())
    }

    async fn read(&mut self, path: &[String]) -> Result<Vec<u8>, String> {
        let p = self.path(path);
        self.client
            .read_file_pipelined(&mut self.tree, &p)
            .await
            .map_err(|e| smb_error("read", &p, &e))
    }

    async fn write(&mut self, path: &[String], bytes: &[u8]) -> Result<(), String> {
        let p = self.path(path);
        self.client
            .write_file_pipelined(&self.tree, &p, bytes)
            .await
            .map(|_| ())
            .map_err(|e| smb_error("write", &p, &e))
    }

    async fn replace(&mut self, from: &[String], to: &[String]) -> Result<(), String> {
        let (a, b) = (self.path(from), self.path(to));
        self.client
            .rename_with(
                &self.tree,
                &a,
                &b,
                smb2::RenameOptions::new().replace_if_exists(true),
            )
            .await
            .map_err(|e| smb_error("rename", &a, &e))
    }

    async fn remove(&mut self, path: &[String]) -> Result<(), String> {
        let p = self.path(path);
        self.client
            .delete_file(&self.tree, &p)
            .await
            .map_err(|e| smb_error("delete", &p, &e))
    }
}
