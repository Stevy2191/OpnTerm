// SPDX-License-Identifier: GPL-3.0-or-later
//! Undoing an update of the desktop app: at the first start of another
//! version, before anything is opened, the data of the version before is
//! copied to `before-update/`. "Go back" (Settings > General) installs that
//! version again and leaves a note; at its start that version puts the copy
//! back, and keeps the data from after the update in `before-going-back/`.
//!
//! What goes along: the database, the settings, the highlighting profiles
//! and the skins. What approvals pinned stays as it is: it must not go back.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use opnterm_core::store::Store;
use serde::{Deserialize, Serialize};

use crate::paths::{DB_FILE, ensure_private_dir};
use crate::profiles::data_highlight_dir;
use crate::settings::settings_path;

/// The copies from before updates.
pub const COPIES: &str = "before-update";
/// The data from before going back.
pub const ASIDE: &str = "before-going-back";
/// The version that ran last.
const LAST_RUN: &str = "last-version";
const GO_BACK: &str = "go-back.json";
const INFO: &str = "copy.json";
const KEEP: usize = 3;

/// A copy made before an update.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// The version whose data it is; empty when that one did not note it
    /// (before 0.7.2).
    pub version: String,
    /// Unix seconds.
    pub at: i64,
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct GoBack {
    from: String,
    to: String,
    copy: PathBuf,
}

/// What happened at the start, for Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Started {
    /// This version was gone back to: from which one.
    pub went_back_from: Option<String>,
    pub problem: Option<String>,
}

/// At every start, before the database or the settings are opened.
pub fn at_start(dir: &Path, current: &str) -> Started {
    let mut out = Started::default();
    let last = std::fs::read_to_string(dir.join(LAST_RUN))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let asked: Option<GoBack> = std::fs::read(dir.join(GO_BACK))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    if let Some(g) = asked.filter(|g| g.to == current) {
        match put_back(dir, &g.copy) {
            Ok(()) => out.went_back_from = Some(g.from),
            Err(e) => {
                out.problem = Some(format!(
                    "The data from before the update could not be put back: {e}."
                ));
            }
        }
    } else if last != current
        && dir.join(DB_FILE).is_file()
        && let Err(e) = make_copy(dir, &last)
    {
        out.problem = Some(format!(
            "The data from before this update could not be copied, so there is no going back: {e}."
        ));
    }
    // Another version than asked for, or done: the note is void.
    cancel(dir);
    if last != current {
        let _ = std::fs::write(dir.join(LAST_RUN), current);
    }
    out
}

/// What "Go back" goes back to: the copy from before the last update.
pub fn going_back_to(dir: &Path, current: &str) -> Option<Kept> {
    copies(dir)
        .pop()
        .filter(|k| !k.version.is_empty() && crate::update::is_newer(&k.version, current))
}

/// Asked before going back.
pub fn undo_confirm_text(k: &Kept, open_sessions: usize) -> String {
    let sessions = match open_sessions {
        0 => String::new(),
        1 => " The open session closes.".into(),
        n => format!(" The {n} open sessions close."),
    };
    format!(
        "OpnTerm {} is installed again, with the data of this computer from {}: hosts, \
         passwords and settings changed since then are undone here, a changed vault password \
         too. What the server has is synced again; you may need to sign in to it again. The \
         data from now is kept.\n\nOpnTerm restarts, and no longer installs updates by \
         itself.{sessions}",
        k.version,
        crate::day_and_clock(k.at)
    )
}

/// Notes that version `to.version` puts its copy back when it starts. Call
/// [`cancel`] if it is not installed after all.
pub fn ask(dir: &Path, current: &str, to: &Kept) -> io::Result<()> {
    let g = GoBack {
        from: current.to_string(),
        to: to.version.clone(),
        copy: to.dir.clone(),
    };
    std::fs::write(dir.join(GO_BACK), serde_json::to_vec(&g)?)
}

pub fn cancel(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(GO_BACK));
}

/// The settings, profiles and skins of `dir`.
fn others(dir: &Path) -> [PathBuf; 3] {
    [
        settings_path(dir),
        data_highlight_dir(dir),
        dir.join("skins"),
    ]
}

/// Oldest first; unfinished ones are not among them.
fn copies(dir: &Path) -> Vec<Kept> {
    let Ok(list) = std::fs::read_dir(dir.join(COPIES)) else {
        return Vec::new();
    };
    let mut out: Vec<Kept> = list
        .filter_map(|e| {
            let dir = e.ok()?.path();
            let b = std::fs::read(dir.join(INFO)).ok()?;
            let k: Kept = serde_json::from_slice(&b).ok()?;
            Some(Kept { dir, ..k })
        })
        .collect();
    out.sort_by(|a, b| (a.at, &a.dir).cmp(&(b.at, &b.dir)));
    out
}

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default()
}

fn make_copy(dir: &Path, version: &str) -> Result<(), String> {
    let text = |e: io::Error| e.to_string();
    let all = dir.join(COPIES);
    ensure_private_dir(&all).map_err(text)?;
    let ms = now();
    let to = all.join(ms.to_string());
    let made = (|| {
        std::fs::create_dir(&to).map_err(text)?;
        Store::copy_file(&dir.join(DB_FILE), &to.join(DB_FILE)).map_err(|e| e.to_string())?;
        for from in others(dir) {
            copy_any(&from, &to.join(from.file_name().unwrap_or_default())).map_err(text)?;
        }
        let info = Kept {
            version: version.to_string(),
            at: (ms / 1000) as i64,
            dir: PathBuf::new(),
        };
        // Last: a copy without it is not finished.
        let b = serde_json::to_vec(&info).map_err(|e| e.to_string())?;
        std::fs::write(to.join(INFO), b).map_err(text)
    })();
    if made.is_err() {
        let _ = std::fs::remove_dir_all(&to);
        return made;
    }
    let list = copies(dir);
    for old in list.iter().rev().skip(KEEP) {
        let _ = std::fs::remove_dir_all(&old.dir);
    }
    Ok(())
}

/// Moves the data aside and puts `copy` in its place; on a failure the data
/// is as it was.
fn put_back(dir: &Path, copy: &Path) -> Result<(), String> {
    let text = |e: io::Error| e.to_string();
    if !copy.join(INFO).is_file() || !copy.join(DB_FILE).is_file() {
        return Err("the copy is gone".into());
    }
    let all = dir.join(ASIDE);
    ensure_private_dir(&all).map_err(text)?;
    let aside = all.join(now().to_string());
    std::fs::create_dir(&aside).map_err(text)?;
    let mut ours = vec![dir.join(DB_FILE)];
    for end in ["-wal", "-shm"] {
        ours.push(dir.join(format!("{DB_FILE}{end}")));
    }
    ours.extend(others(dir));
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let done = (|| {
        for from in &ours {
            if from.exists() {
                let to = aside.join(from.file_name().unwrap_or_default());
                std::fs::rename(from, &to)?;
                moved.push((from.clone(), to));
            }
        }
        for to in std::iter::once(dir.join(DB_FILE)).chain(others(dir)) {
            copy_any(&copy.join(to.file_name().unwrap_or_default()), &to)?;
        }
        Ok(())
    })();
    if let Err(e) = done {
        for f in &ours {
            remove_any(f);
        }
        for (from, to) in moved {
            let _ = std::fs::rename(to, from);
        }
        let _ = std::fs::remove_dir(&aside);
        return Err(text(e));
    }
    Ok(())
}

fn remove_any(p: &Path) {
    let _ = if p.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    };
}

/// Copies a file, or a folder with what is in it; nothing when `from` is
/// not there. Links are left out.
fn copy_any(from: &Path, to: &Path) -> io::Result<()> {
    let Ok(meta) = std::fs::symlink_metadata(from) else {
        return Ok(());
    };
    if meta.is_file() {
        std::fs::copy(from, to)?;
    } else if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_any(&e.path(), &to.join(e.file_name()))?;
        }
    }
    Ok(())
}
