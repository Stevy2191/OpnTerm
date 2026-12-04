// SPDX-License-Identifier: GPL-3.0-or-later
//! "Import SSH config" on this computer: where the config is, your user
//! name and reading key files. The rows and the plan are
//! `opnterm_core::ssh_config_import`, shared with the web page.

use std::path::{Path, PathBuf};

pub use opnterm_core::ssh_config_import::*;

/// A private key file larger than this is not read: it is not a key.
const MAX_KEY_BYTES: u64 = 64 * 1024;

/// The home folder and `~/.ssh/config` in it; `None` when the home folder
/// is unknown.
pub fn ssh_config_location() -> Option<(PathBuf, PathBuf)> {
    let home = dirs::home_dir()?;
    let config = home.join(".ssh").join("config");
    Some((home, config))
}

/// Your user name on this computer: what `ssh` uses when the config names
/// no `User`.
pub fn local_user_name() -> String {
    ["USER", "LOGNAME", "USERNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|u| !u.is_empty()))
        .unwrap_or_else(|| "root".to_string())
}

/// Reads a private key file (at most 64 KB).
pub fn read_key_file(path: &Path) -> std::io::Result<String> {
    if std::fs::metadata(path)?.len() > MAX_KEY_BYTES {
        return Err(std::io::Error::other("the file is too large to be a key"));
    }
    std::fs::read_to_string(path)
}
