// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server backups: an encrypted copy of the database and the server secret
//! key, made on a schedule or on demand, kept in the local backup folder or
//! on an SFTP server. Restoring is a command-line step (`restore.rs`).
//!
//! What is stored in the `backup` row: the settings, the backup key and the
//! server's SFTP key (both sealed with a subkey of `OPNTERM_SECRET_KEY`), and
//! the last run. The backup key is shown to the admin once; without it a
//! backup can't be opened, wherever it is kept.

pub mod format;
pub mod restore;
pub mod schedule;
pub mod target;

use crate::db::Db;
use crate::error::AppError;
use crate::{now, totp};
use format::{BackupKey, Encryptor};
use opnterm_proto::{BackupFile, BackupRun, BackupSettings, BackupStatus, BackupTarget};
use rusqlite::{Connection, params};
use russh::keys::{PrivateKey, PublicKey};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use zeroize::Zeroizing;

/// AAD labels of the sealed secrets in the `backup` row.
const SEAL_BACKUP_KEY: &str = "backup key";
const SEAL_SSH_KEY: &str = "backup ssh key";
const SNAPSHOT: &str = "backup-snapshot.db";
const UPLOAD: &str = "backup-upload.obak";
/// How often the scheduler looks at the clock.
const TICK: Duration = Duration::from_secs(30);

pub struct Backups {
    db: Db,
    seal: Zeroizing<[u8; 32]>,
    secret_key: Zeroizing<Vec<u8>>,
    data_dir: PathBuf,
    db_path: PathBuf,
    /// The local backup folder (`/backups` in the container).
    pub dir: PathBuf,
    /// Debug builds: an OpenSSH private key file to use instead of the
    /// generated SFTP key (tests).
    test_ssh_key: Option<PathBuf>,
    running: AtomicBool,
}

/// Clears `running` when a run ends, however it ends.
struct Running<'a>(&'a AtomicBool);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

struct Row {
    settings: Option<BackupSettings>,
    key_sealed: Option<Vec<u8>>,
    key_id: Option<String>,
    key_created: Option<i64>,
    last_run: Option<BackupRun>,
    last_slot: Option<i64>,
    files: Vec<BackupFile>,
}

fn json<T: serde::de::DeserializeOwned>(s: Option<String>) -> Option<T> {
    s.and_then(|s| serde_json::from_str(&s).ok())
}

fn load(c: &Connection) -> Result<Row, AppError> {
    Ok(c.query_row(
        "SELECT settings, key_sealed, key_id, key_created, last_run, last_slot, files
         FROM backup WHERE id = 1",
        [],
        |r| {
            Ok(Row {
                settings: json(r.get(0)?),
                key_sealed: r.get(1)?,
                key_id: r.get(2)?,
                key_created: r.get(3)?,
                last_run: json(r.get(4)?),
                last_slot: r.get(5)?,
                files: json(r.get(6)?).unwrap_or_default(),
            })
        },
    )?)
}

impl Backups {
    pub fn new(
        db: Db,
        seal: Zeroizing<[u8; 32]>,
        secret_key: Zeroizing<Vec<u8>>,
        data_dir: PathBuf,
        db_path: PathBuf,
        dir: PathBuf,
        test_ssh_key: Option<PathBuf>,
    ) -> Backups {
        Backups {
            db,
            seal,
            secret_key,
            data_dir,
            db_path,
            dir,
            test_ssh_key,
            running: AtomicBool::new(false),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// The server's SFTP key, created on first use.
    async fn ssh_key(&self) -> Result<PrivateKey, AppError> {
        if let Some(path) = &self.test_ssh_key {
            let pem = std::fs::read_to_string(path).map_err(AppError::internal)?;
            return russh::keys::decode_secret_key(&pem, None).map_err(AppError::internal);
        }
        let seal = self.seal.clone();
        let seed = self
            .db
            .call(move |c| {
                let tx = c.transaction()?;
                let sealed: Option<Vec<u8>> =
                    tx.query_row("SELECT ssh_key_sealed FROM backup WHERE id = 1", [], |r| {
                        r.get(0)
                    })?;
                let seed = match sealed {
                    Some(s) => totp::unseal(&seal, SEAL_SSH_KEY, &s)?,
                    None => {
                        let seed = Zeroizing::new(crate::crypto::random_bytes::<32>().to_vec());
                        tx.execute(
                            "UPDATE backup SET ssh_key_sealed = ?1 WHERE id = 1",
                            [totp::seal(&seal, SEAL_SSH_KEY, &seed)],
                        )?;
                        tx.commit()?;
                        seed
                    }
                };
                Ok(seed)
            })
            .await?;
        let seed: &[u8; 32] = seed[..]
            .try_into()
            .map_err(|_| AppError::internal("sealed SFTP key is malformed"))?;
        Ok(PrivateKey::from(
            russh::keys::ssh_key::private::Ed25519Keypair::from_seed(seed),
        ))
    }

    pub async fn status(&self) -> Result<BackupStatus, AppError> {
        let key = self.ssh_key().await?;
        let public = PublicKey::new(key.public_key().key_data().clone(), "opnterm-server-backup")
            .to_openssh()
            .map_err(AppError::internal)?;
        let row = self.db.call(|c| load(c)).await?;
        let next_run_at = row
            .settings
            .as_ref()
            .filter(|_| row.key_sealed.is_some())
            .and_then(|s| schedule::next_slot(&s.schedule, now()));
        let dir = self.dir.clone();
        let local_available = tokio::task::spawn_blocking(move || target::local_available(&dir))
            .await
            .unwrap_or(false);
        Ok(BackupStatus {
            settings: row.settings,
            key_id: row.key_id,
            key_created_at: row.key_created,
            sftp_public_key: public,
            local_available,
            running: self.is_running(),
            last_run: row.last_run,
            next_run_at,
            backups: row.files,
        })
    }

    /// Saves settings. The next scheduled run is the next slot from now, so
    /// saving never starts a backup by itself.
    pub async fn save_settings(&self, s: BackupSettings) -> Result<(), AppError> {
        let slot = schedule::last_slot(&s.schedule, now());
        let text = serde_json::to_string(&s).map_err(AppError::internal)?;
        self.db
            .call(move |c| {
                c.execute(
                    "UPDATE backup SET settings = ?1, last_slot = ?2 WHERE id = 1",
                    params![text, slot],
                )?;
                Ok(())
            })
            .await
    }

    /// A new backup key; returns it for showing once. Older backups still
    /// need the old key.
    pub async fn new_key(&self) -> Result<(Zeroizing<String>, String), AppError> {
        let key = BackupKey::random();
        let id = key.id();
        let sealed = totp::seal(&self.seal, SEAL_BACKUP_KEY, key.0.as_ref());
        let stored_id = id.clone();
        self.db
            .call(move |c| {
                c.execute(
                    "UPDATE backup SET key_sealed = ?1, key_id = ?2, key_created = ?3 WHERE id = 1",
                    params![sealed, stored_id, now()],
                )?;
                Ok(())
            })
            .await?;
        Ok((key.display(), id))
    }

    /// Starts a backup in the background unless one is running or it can't
    /// run (no settings or no key: `bad_request`).
    pub async fn start(self: &Arc<Self>) -> Result<(), AppError> {
        let row = self.db.call(|c| load(c)).await?;
        if row.settings.is_none() {
            return Err(AppError::bad_request("save the backup settings first"));
        }
        if row.key_sealed.is_none() {
            return Err(AppError::bad_request("create a backup key first"));
        }
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(());
        }
        let me = self.clone();
        tokio::spawn(async move {
            let _running = Running(&me.running);
            me.run().await;
        });
        Ok(())
    }

    /// One backup run; the outcome is stored as `last_run`.
    async fn run(&self) {
        let started_at = now();
        let outcome = self.make_and_deliver(started_at).await;
        let (run, files) = match outcome {
            Ok((name, size, files, note)) => {
                tracing::info!("backup finished");
                let mut message = format!("Backed up {}.", human_size(size));
                if let Some(n) = note {
                    message.push(' ');
                    message.push_str(&n);
                }
                (
                    BackupRun {
                        started_at,
                        finished_at: now(),
                        ok: true,
                        message,
                        file: Some(name),
                        size: Some(size),
                    },
                    Some(files),
                )
            }
            Err(message) => {
                tracing::warn!("backup failed");
                (
                    BackupRun {
                        started_at,
                        finished_at: now(),
                        ok: false,
                        message,
                        file: None,
                        size: None,
                    },
                    None,
                )
            }
        };
        let run = serde_json::to_string(&run).unwrap_or_default();
        let files = files.map(|f| serde_json::to_string(&f).unwrap_or_default());
        let saved = self
            .db
            .call(move |c| {
                c.execute(
                    "UPDATE backup SET last_run = ?1, files = COALESCE(?2, files) WHERE id = 1",
                    params![run, files],
                )?;
                Ok(())
            })
            .await;
        if let Err(e) = saved {
            tracing::error!("cannot record the backup result: {e}");
        }
    }

    /// Returns (file name, size, the target's backups after pruning, a note).
    async fn make_and_deliver(
        &self,
        at: i64,
    ) -> Result<(String, u64, Vec<BackupFile>, Option<String>), String> {
        let internal = |e: AppError| {
            tracing::error!("backup: {e}");
            "the server could not prepare the backup (see its log)".to_string()
        };
        let row = self.db.call(|c| load(c)).await.map_err(internal)?;
        let settings = row.settings.ok_or("no backup settings")?;
        let sealed = row.key_sealed.ok_or("no backup key")?;
        let key = totp::unseal(&self.seal, SEAL_BACKUP_KEY, &sealed).map_err(internal)?;
        let key: [u8; 32] = key[..]
            .try_into()
            .map_err(|_| "the backup key is damaged")?;
        let key = BackupKey(Zeroizing::new(key));
        let name = schedule::file_name(at);
        let upload = self.data_dir.join(UPLOAD);
        let (db_path, data_dir, secret) = (
            self.db_path.clone(),
            self.data_dir.clone(),
            self.secret_key.clone(),
        );
        let up = upload.clone();
        tokio::task::spawn_blocking(move || {
            write_encrypted(&db_path, &data_dir, &up, &key, &secret, at)
        })
        .await
        .map_err(|e| e.to_string())??;
        let result = self.deliver(&settings, &upload, &name).await;
        let _ = std::fs::remove_file(&upload);
        let (size, files, note) = result?;
        Ok((name, size, files, note))
    }

    async fn deliver(
        &self,
        settings: &BackupSettings,
        upload: &Path,
        name: &str,
    ) -> Result<(u64, Vec<BackupFile>, Option<String>), String> {
        let keep = settings.keep.max(1) as usize;
        match &settings.target {
            BackupTarget::Local => {
                let (dir, up, name) = (self.dir.clone(), upload.to_path_buf(), name.to_string());
                tokio::task::spawn_blocking(move || {
                    let size = target::local_put(&dir, &up, &name)?;
                    let mut files = target::local_list(&dir)?;
                    let mut note = None;
                    for old in files.split_off(keep.min(files.len())) {
                        if let Err(e) = target::local_remove(&dir, &old.name) {
                            note = Some(format!("Could not delete an old backup: {e}"));
                        }
                    }
                    Ok((size, files, note))
                })
                .await
                .map_err(|e| e.to_string())?
            }
            BackupTarget::Sftp(t) => {
                let key = self.ssh_key().await.map_err(|e| {
                    tracing::error!("backup: {e}");
                    "the server's SFTP key is not readable".to_string()
                })?;
                let sftp = target::Sftp::connect(t, &key).await?;
                let size = sftp.put(upload, name).await?;
                let mut files = sftp.list().await?;
                let mut note = None;
                for old in files.split_off(keep.min(files.len())) {
                    if let Err(e) = sftp.remove(&old.name).await {
                        note = Some(format!("Could not delete an old backup: {e}"));
                    }
                }
                sftp.close().await;
                Ok((size, files, note))
            }
        }
    }

    /// Runs scheduled backups until the server stops.
    pub fn spawn_scheduler(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(TICK).await;
                if let Err(e) = me.tick().await {
                    tracing::warn!("backup scheduler: {e}");
                }
            }
        });
    }

    async fn tick(self: &Arc<Self>) -> Result<(), AppError> {
        let now = now();
        let due = self
            .db
            .call(move |c| {
                let row = load(c)?;
                let Some(settings) = row.settings else {
                    return Ok(false);
                };
                let Some(slot) = schedule::last_slot(&settings.schedule, now) else {
                    return Ok(false);
                };
                if row.last_slot.is_some_and(|l| l >= slot) || row.key_sealed.is_none() {
                    return Ok(false);
                }
                c.execute("UPDATE backup SET last_slot = ?1 WHERE id = 1", [slot])?;
                Ok(true)
            })
            .await?;
        if due {
            self.start().await?;
        }
        Ok(())
    }
}

/// A consistent copy of the live database (a second, read-only connection;
/// the server keeps running), encrypted to `out`.
fn write_encrypted(
    db_path: &Path,
    data_dir: &Path,
    out: &Path,
    key: &BackupKey,
    secret: &[u8],
    at: i64,
) -> Result<(), String> {
    let snapshot = data_dir.join(SNAPSHOT);
    let _ = std::fs::remove_file(&snapshot);
    let r = (|| {
        let fail = |e: rusqlite::Error| {
            tracing::error!("backup snapshot: {e}");
            "the server could not copy its database".to_string()
        };
        let c = Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(fail)?;
        c.busy_timeout(Duration::from_secs(30)).map_err(fail)?;
        let version: u32 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(fail)?;
        c.execute("VACUUM INTO ?1", [snapshot.to_string_lossy()])
            .map_err(fail)?;
        drop(c);
        let io = |e: std::io::Error| format!("cannot write the backup: {e}");
        let len = std::fs::metadata(&snapshot).map_err(io)?.len();
        let file = std::fs::File::create(out).map_err(io)?;
        let mut enc = Encryptor::new(std::io::BufWriter::new(file), key, at, version, secret, len)
            .map_err(io)?;
        std::io::copy(&mut std::fs::File::open(&snapshot).map_err(io)?, &mut enc).map_err(io)?;
        let (w, _) = enc.finish().map_err(io)?;
        w.into_inner()
            .map_err(|e| io(e.into_error()))?
            .sync_all()
            .map_err(io)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&snapshot);
    if r.is_err() {
        let _ = std::fs::remove_file(out);
    }
    r
}

/// Leftovers of a run the server didn't finish (it stopped mid-backup).
pub fn clean_leftovers(data_dir: &Path) {
    for f in [SNAPSHOT, UPLOAD] {
        let _ = std::fs::remove_file(data_dir.join(f));
    }
}

pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if n < 1000 {
        return format!("{n} bytes");
    }
    let mut v = n as f64 / 1000.0;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    format!("{v:.1} {}", UNITS[u])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(12), "12 bytes");
        assert_eq!(human_size(1500), "1.5 KB");
        assert_eq!(human_size(2_500_000), "2.5 MB");
    }
}
