// SPDX-License-Identifier: AGPL-3.0-or-later
//! `opnterm-server restore [--check] [--force] <file>`: put a backup back,
//! with the server stopped. Never reachable over the network.
//!
//! The backup is decrypted and verified completely (every chunk, the
//! database's integrity and schema version) before anything in the data
//! directory changes. The database it replaces is kept next to it.

use super::format::{self, BackupKey};
use super::schedule::file_name;
use crate::config::DB_FILE;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

pub const SECRET_FILE: &str = "restored-secret-key";
const TMP: &str = "restore-tmp.db";

pub struct Options {
    pub file: PathBuf,
    pub data_dir: PathBuf,
    /// Only verify the backup.
    pub check: bool,
    /// Replace an existing database.
    pub force: bool,
    /// `OPNTERM_SECRET_KEY` of this install, if set (raw bytes).
    pub current_secret: Option<Vec<u8>>,
}

/// Runs the restore; returns what to tell the user.
pub fn run(opts: &Options, key: &BackupKey) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let open = || {
        std::fs::File::open(&opts.file)
            .map(BufReader::new)
            .map_err(|e| format!("cannot open {}: {e}", opts.file.display()))
    };
    let (header, _) = format::read_header(&mut open()?).map_err(|e| e.to_string())?;
    out.push(format!(
        "Backup from {} (server {}, database version {}, key {}).",
        file_name(header.created_at)
            .trim_start_matches("opnterm-backup-")
            .trim_end_matches(".obak"),
        header.server_version,
        header.schema_version,
        header.key_id
    ));
    let supported = crate::db::supported_version();
    if header.schema_version > supported {
        return Err(format!(
            "this backup is from a newer opnterm-server (database version {}, this one \
             supports {supported}); restore it with that version or newer",
            header.schema_version
        ));
    }
    std::fs::create_dir_all(&opts.data_dir)
        .map_err(|e| format!("cannot create {}: {e}", opts.data_dir.display()))?;
    let tmp = opts.data_dir.join(TMP);
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        let f = std::fs::File::create(&tmp)
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        let restored =
            format::decrypt(open()?, key, BufWriter::new(f)).map_err(|e| e.to_string())?;
        verify_db(&tmp)?;
        Ok(restored)
    })();
    let restored = match result {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    out.push("The backup decrypted and checked out.".into());
    if opts.check {
        let _ = std::fs::remove_file(&tmp);
        return Ok(out);
    }
    let db = opts.data_dir.join(DB_FILE);
    if db.exists() {
        if !opts.force {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "{} already exists. Stop the server and run again with --force to replace \
                 it (the current database is kept next to it)",
                db.display()
            ));
        }
        let stamp = file_name(crate::now());
        let stamp = stamp
            .trim_start_matches("opnterm-backup-")
            .trim_end_matches(".obak");
        let kept = keep_aside(&db, stamp)?;
        out.push(format!(
            "The previous database is kept as {}.",
            kept.display()
        ));
    }
    std::fs::rename(&tmp, &db).map_err(|e| format!("cannot move the restored database: {e}"))?;
    crate::rolled_back::write(&opts.data_dir)?;
    out.push(format!("Restored {}.", db.display()));
    let secret = &restored.secret_key;
    if opts.current_secret.as_deref() == Some(&secret[..]) {
        out.push("OPNTERM_SECRET_KEY in .env already matches the backup.".into());
    } else {
        let path = opts.data_dir.join(SECRET_FILE);
        write_private(&path, URL_SAFE_NO_PAD.encode(&secret[..]).as_bytes())
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        out.push(format!(
            "The backup's server secret key differs from OPNTERM_SECRET_KEY. It is in {}: \
             put it in .env as OPNTERM_SECRET_KEY, then delete that file (install.sh \
             --restore does both). Without it, nobody with two-factor can sign in.",
            path.display()
        ));
    }
    Ok(out)
}

fn verify_db(path: &Path) -> Result<(), String> {
    let bad = |e: rusqlite::Error| format!("the database in the backup is not usable: {e}");
    let c = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(bad)?;
    let check: String = c
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(bad)?;
    if check != "ok" {
        return Err(format!("the database in the backup is damaged: {check}"));
    }
    let v: u32 = c
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(bad)?;
    if v > crate::db::supported_version() {
        return Err("the database in the backup is from a newer opnterm-server".into());
    }
    Ok(())
}

/// Moves the database and its -wal/-shm files to `<name>.before-restore-<stamp>`.
fn keep_aside(db: &Path, stamp: &str) -> Result<PathBuf, String> {
    let kept = PathBuf::from(format!("{}.before-restore-{stamp}", db.display()));
    for suffix in ["", "-wal", "-shm"] {
        let from = PathBuf::from(format!("{}{suffix}", db.display()));
        if from.exists() {
            let to = PathBuf::from(format!("{}{suffix}", kept.display()));
            std::fs::rename(&from, &to)
                .map_err(|e| format!("cannot keep {} aside: {e}", from.display()))?;
        }
    }
    Ok(kept)
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::format::Encryptor;

    fn backup_of(db: &Path, key: &BackupKey, out: &Path) {
        let bytes = std::fs::read(db).unwrap();
        let mut e = Encryptor::new(
            std::fs::File::create(out).unwrap(),
            key,
            1_796_121_000,
            crate::db::supported_version(),
            b"0123456789abcdef0123456789abcdef",
            bytes.len() as u64,
        )
        .unwrap();
        e.write_all(&bytes).unwrap();
        e.finish().unwrap();
    }

    fn sample_db(dir: &Path) -> PathBuf {
        let p = dir.join("src.db");
        let c = rusqlite::Connection::open(&p).unwrap();
        c.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES ('restored');")
            .unwrap();
        p
    }

    #[test]
    fn restore_check_force_and_secret_file() {
        let dir = tempfile::tempdir().unwrap();
        let key = BackupKey::random();
        let file = dir.path().join("b.obak");
        backup_of(&sample_db(dir.path()), &key, &file);
        let data = dir.path().join("data");
        let mut opts = Options {
            file,
            data_dir: data.clone(),
            check: true,
            force: false,
            current_secret: None,
        };
        let msg = run(&opts, &key).unwrap().join("\n");
        assert!(
            msg.contains("2026-12-01") || msg.contains("20261201"),
            "{msg}"
        );
        assert!(!data.join(DB_FILE).exists(), "--check changes nothing");
        assert!(!data.join(crate::rolled_back::FILE).exists());
        assert!(!data.join(TMP).exists());

        assert!(
            run(&opts, &BackupKey::random())
                .unwrap_err()
                .contains("different backup key")
        );

        opts.check = false;
        let msg = run(&opts, &key).unwrap().join("\n");
        let c = rusqlite::Connection::open(data.join(DB_FILE)).unwrap();
        let x: String = c.query_row("SELECT x FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(x, "restored");
        drop(c);
        let secret = std::fs::read_to_string(data.join(SECRET_FILE)).unwrap();
        assert_eq!(
            URL_SAFE_NO_PAD.decode(secret).unwrap(),
            b"0123456789abcdef0123456789abcdef"
        );
        assert!(msg.contains("OPNTERM_SECRET_KEY"), "{msg}");
        // The apps learn that this data is older than theirs.
        let back = std::fs::read(data.join(crate::rolled_back::FILE)).unwrap();
        let back: opnterm_proto::RolledBack = serde_json::from_slice(&back).unwrap();
        assert_eq!(back.id.len(), 32);
        assert!(back.at > 1_700_000_000);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(data.join(SECRET_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // A second restore needs --force and keeps the old database.
        assert!(run(&opts, &key).unwrap_err().contains("--force"));
        opts.force = true;
        opts.current_secret = Some(b"0123456789abcdef0123456789abcdef".to_vec());
        std::fs::remove_file(data.join(SECRET_FILE)).unwrap();
        let msg = run(&opts, &key).unwrap().join("\n");
        assert!(msg.contains("already matches"), "{msg}");
        assert!(!data.join(SECRET_FILE).exists());
        let kept = std::fs::read_dir(&data)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("before-restore"))
            .count();
        assert_eq!(kept, 1);
    }

    #[test]
    fn damaged_backup_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let key = BackupKey::random();
        let file = dir.path().join("b.obak");
        backup_of(&sample_db(dir.path()), &key, &file);
        let mut bytes = std::fs::read(&file).unwrap();
        let n = bytes.len();
        bytes[n - 20] ^= 0xff;
        std::fs::write(&file, bytes).unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join(DB_FILE), b"current").unwrap();
        let opts = Options {
            file,
            data_dir: data.clone(),
            check: false,
            force: true,
            current_secret: None,
        };
        assert!(run(&opts, &key).unwrap_err().contains("damaged"));
        assert_eq!(std::fs::read(data.join(DB_FILE)).unwrap(), b"current");
        assert_eq!(std::fs::read_dir(&data).unwrap().count(), 1);
    }
}
