// SPDX-License-Identifier: GPL-3.0-or-later
//! What was approved on this computer (`approvals.json` next to the
//! database): proxy commands, and forwards that open this computer's network
//! to others (remote forwards, and local forwards that allow other
//! computers). Hosts can come from export files and other devices, so these
//! never run unseen: each is asked about once here, and again if it changes.
//! Approvals stay on this computer (they are not exported or synced).
//!
//! The file keeps SHA-256 digests, not the text: a command can hold things
//! (a token, an internal name) that should not sit in a plain file.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use opnterm_core::forward::PortForward;
use opnterm_core::ids::HostId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// File name, next to the database.
pub const APPROVALS_FILE: &str = "approvals.json";

#[derive(Default, Serialize, Deserialize)]
struct FileData {
    version: u32,
    /// Lower-case hex SHA-256 of each approval (see [`command_digest`] and
    /// [`forward_digest`]).
    sha256: BTreeSet<String>,
}

/// The approvals, loaded once and saved after each change.
pub struct Approvals {
    path: Option<PathBuf>,
    digests: Mutex<BTreeSet<String>>,
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The digest a proxy command's approval is kept under (any host).
pub fn command_digest(command: &str) -> String {
    digest(&format!("command\0{}", command.trim()))
}

/// The digest a forward's approval is kept under: this host, and this exact
/// forward (kind, ports, destination, who may connect).
pub fn forward_digest(host: HostId, f: &PortForward) -> String {
    digest(&format!(
        "forward\0{}\0{}\0{}",
        host.0,
        f.describe(),
        f.allow_others
    ))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Approvals {
    /// Reads `<data_dir>/approvals.json`; a missing or unreadable file
    /// approves nothing.
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(APPROVALS_FILE);
        let digests = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<FileData>(&t).ok())
            .map(|d| d.sha256)
            .unwrap_or_default();
        Self {
            path: Some(path),
            digests: Mutex::new(digests),
        }
    }

    /// Approvals kept in memory only (nothing is saved).
    pub fn in_memory() -> Self {
        Self {
            path: None,
            digests: Mutex::default(),
        }
    }

    pub fn command_approved(&self, command: &str) -> bool {
        lock(&self.digests).contains(&command_digest(command))
    }

    /// Remembers `command` and saves the file. The approval holds for this
    /// run even if saving fails.
    pub fn approve_command(&self, command: &str) -> std::io::Result<()> {
        self.add([command_digest(command)])
    }

    pub fn forward_approved(&self, host: HostId, f: &PortForward) -> bool {
        lock(&self.digests).contains(&forward_digest(host, f))
    }

    /// Remembers `forwards` of `host` and saves the file.
    pub fn approve_forwards(&self, host: HostId, forwards: &[PortForward]) -> std::io::Result<()> {
        self.add(forwards.iter().map(|f| forward_digest(host, f)))
    }

    /// Forgets every approval: each command and forward asks again.
    pub fn forget_all(&self) -> std::io::Result<()> {
        let snapshot = {
            let mut d = lock(&self.digests);
            d.clear();
            d.clone()
        };
        self.save(snapshot)
    }

    pub fn len(&self) -> usize {
        lock(&self.digests).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn add(&self, new: impl IntoIterator<Item = String>) -> std::io::Result<()> {
        let snapshot = {
            let mut d = lock(&self.digests);
            d.extend(new);
            d.clone()
        };
        self.save(snapshot)
    }

    /// Writes the file atomically, readable by the user only.
    fn save(&self, sha256: BTreeSet<String>) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let data = FileData { version: 1, sha256 };
        let text = serde_json::to_string_pretty(&data).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_kept_by_digest() {
        let dir = tempfile::tempdir().unwrap();
        let a = Approvals::load(dir.path());
        assert!(a.is_empty());
        assert!(!a.command_approved("cloudflared access ssh --hostname %h"));
        a.approve_command(" cloudflared access ssh --hostname %h ")
            .unwrap();
        assert!(a.command_approved("cloudflared access ssh --hostname %h"));
        // A changed command asks again.
        assert!(!a.command_approved("cloudflared access ssh --hostname %h --x"));

        let text = std::fs::read_to_string(dir.path().join(APPROVALS_FILE)).unwrap();
        assert!(!text.contains("cloudflared"), "{text}");

        let again = Approvals::load(dir.path());
        assert!(again.command_approved("cloudflared access ssh --hostname %h"));
        again.forget_all().unwrap();
        assert!(Approvals::load(dir.path()).is_empty());
    }

    #[test]
    fn forwards_are_kept_per_host_and_exact_forward() {
        let dir = tempfile::tempdir().unwrap();
        let a = Approvals::load(dir.path());
        let (h1, h2) = (HostId::new(), HostId::new());
        let remote = PortForward::remote(8080, "192.168.1.1", 80);
        let open = PortForward {
            allow_others: true,
            ..PortForward::local(8080, "web", 80)
        };
        a.approve_forwards(h1, &[remote.clone(), open.clone()])
            .unwrap();
        let a = Approvals::load(dir.path());
        assert!(a.forward_approved(h1, &remote));
        assert!(a.forward_approved(h1, &open));
        // Another host, another destination, or opened to others: asks.
        assert!(!a.forward_approved(h2, &remote));
        assert!(!a.forward_approved(h1, &PortForward::remote(8080, "192.168.1.2", 80)));
        let shared = PortForward {
            allow_others: true,
            ..remote
        };
        assert!(!a.forward_approved(h1, &shared));
        // A command is never mistaken for a forward.
        assert_ne!(command_digest("x"), forward_digest(h1, &open));
    }

    #[test]
    fn a_damaged_file_approves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(APPROVALS_FILE), "{not json").unwrap();
        assert!(Approvals::load(dir.path()).is_empty());
    }
}
