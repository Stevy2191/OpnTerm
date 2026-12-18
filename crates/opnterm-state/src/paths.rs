// SPDX-License-Identifier: GPL-3.0-or-later
//! Where OpnTerm keeps its data.
//!
//! - macOS: `~/Library/Application Support/OpnTerm/`
//! - Linux: `$XDG_DATA_HOME/opnterm/` (default `~/.local/share/opnterm/`)
//! - Windows: `%APPDATA%\OpnTerm\`
//! - `OPNTERM_DATA_DIR` overrides both (tests, portable setups).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Environment variable that overrides the data directory.
pub const DATA_DIR_ENV: &str = "OPNTERM_DATA_DIR";
/// The database file inside the data directory.
pub const DB_FILE: &str = "opnterm.db";

/// The data directory from an override (`OPNTERM_DATA_DIR`) or the
/// platform's data directory (`dirs::data_dir()`).
pub fn resolve_data_dir(
    override_dir: Option<OsString>,
    platform_data: Option<PathBuf>,
    macos: bool,
) -> Option<PathBuf> {
    if let Some(d) = override_dir.filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    let name = if macos { "OpnTerm" } else { "opnterm" };
    platform_data.map(|d| d.join(name))
}

/// This machine's data directory.
pub fn data_dir() -> Option<PathBuf> {
    resolve_data_dir(
        std::env::var_os(DATA_DIR_ENV),
        dirs::data_dir(),
        cfg!(any(target_os = "macos", windows)),
    )
}

/// Creates `dir` (and parents) and makes it private to the user (0700).
pub fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Creates an empty database file readable by the user only (0600) when
/// none exists, so SQLite (which copies the main file's mode to its
/// `-wal`/`-shm` files) never makes them world-readable.
pub fn create_private_file(path: &Path) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// Makes the database and its `-wal` / `-shm` files 0600 (existing ones
/// from an older build included).
pub fn restrict_db_files(db: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for suffix in ["", "-wal", "-shm"] {
            let mut p = db.as_os_str().to_owned();
            p.push(suffix);
            let p = std::path::PathBuf::from(p);
            if p.exists() {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))?;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = db;
    Ok(())
}

/// Where session logs are written: `~/OpnTerm Logs`.
pub fn log_dir() -> PathBuf {
    opnterm_core::home_os()
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("OpnTerm Logs")
}
