// SPDX-License-Identifier: GPL-3.0-or-later
//! Where OpnTerm keeps its data.
//!
//! - macOS: `~/Library/Application Support/OpnTerm/`
//! - Linux: `$XDG_DATA_HOME/opnterm/` (default `~/.local/share/opnterm/`)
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
        cfg!(target_os = "macos"),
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
