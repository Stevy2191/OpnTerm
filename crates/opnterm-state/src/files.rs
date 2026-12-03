// SPDX-License-Identifier: GPL-3.0-or-later
//! The Files tab, without rendering: sorting and filtering listings, the
//! texts for sizes, dates and permissions, paths on both sides, reading
//! folders on this Mac, and transfer progress.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Datelike, Local, TimeZone};
use opnterm_core::files::{FileEntry, FileKind};

// The parts the web client shares live in opnterm-core.
pub use opnterm_core::files::{
    Direction, History, SortBy, TransferRow, TransferState, ancestors, breadcrumbs, bytes_text,
    delete_question, items_text, mode_text, remote_join, remote_parent, remote_resolve,
    shown_entries, size_text, sort_entries, tile_subtitle, transfers_summary, visible_entries,
};

/// "Today 09:12", "Yesterday", "Nov 27", or "Nov 27, 2024" for other years,
/// for a time in seconds since the epoch, relative to `now`.
pub fn modified_text(modified: Option<u64>, now: SystemTime) -> String {
    let Some(secs) = modified else {
        return String::new();
    };
    let Some(t) = Local.timestamp_opt(secs as i64, 0).single() else {
        return String::new();
    };
    let now: DateTime<Local> = now.into();
    let (day, today) = (t.date_naive(), now.date_naive());
    if day == today {
        format!("Today {}", t.format("%H:%M"))
    } else if today.pred_opt() == Some(day) {
        "Yesterday".into()
    } else if t.year() == now.year() {
        t.format("%b %-d").to_string()
    } else {
        t.format("%b %-d, %Y").to_string()
    }
}

/// A local path for display: the home folder shows as `~`.
pub fn local_display(path: &Path, home: Option<&Path>) -> String {
    if let Some(h) = home
        && let Ok(rest) = path.strip_prefix(h)
    {
        let rest = rest.display().to_string();
        return if rest.is_empty() {
            "~".into()
        } else {
            format!("~/{rest}")
        };
    }
    path.display().to_string()
}

/// A typed local path made absolute: `~` against `home`, relative against
/// `cwd`.
pub fn local_resolve(typed: &str, cwd: &Path, home: Option<&Path>) -> PathBuf {
    let t = typed.trim();
    if t.is_empty() {
        return cwd.to_path_buf();
    }
    if let Some(h) = home {
        if t == "~" {
            return h.to_path_buf();
        }
        if let Some(rest) = t.strip_prefix("~/") {
            return h.join(rest);
        }
    }
    let p = Path::new(t);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

/// The entries of the local folder `dir`.
pub fn read_local_dir(dir: &Path) -> Result<Vec<FileEntry>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| local_error(dir, &e))?;
    let mut out = Vec::new();
    for item in rd.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        let Ok(link_meta) = item
            .metadata()
            .or_else(|_| std::fs::symlink_metadata(item.path()))
        else {
            continue;
        };
        // `DirEntry::metadata` does not follow links; a link to a folder
        // opens like a folder.
        let followed = std::fs::metadata(item.path()).ok();
        let is_link = item.file_type().map(|t| t.is_symlink()).unwrap_or(false);
        let meta = followed.as_ref().unwrap_or(&link_meta);
        let kind = if meta.is_dir() {
            FileKind::Folder
        } else if is_link && followed.is_none() {
            FileKind::Link
        } else if meta.is_file() {
            FileKind::File
        } else {
            FileKind::Other
        };
        out.push(FileEntry {
            name,
            kind,
            size: meta.is_file().then_some(meta.len()),
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
            mode: unix_mode(meta),
            owner: None,
            link_target: if is_link {
                std::fs::read_link(item.path())
                    .ok()
                    .map(|p| p.display().to_string())
            } else {
                None
            },
        });
    }
    Ok(out)
}

#[cfg(unix)]
fn unix_mode(m: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(m.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn unix_mode(_: &std::fs::Metadata) -> Option<u32> {
    None
}

/// "Could not open ~/x: permission denied".
pub fn local_error(path: &Path, e: &std::io::Error) -> String {
    let why = match e.kind() {
        std::io::ErrorKind::NotFound => "it does not exist".to_string(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        _ => e.to_string(),
    };
    format!("Could not open {}: {why}", path.display())
}

/// The folder a remote shell is in, for "Files here", best source first:
/// the working directory the shell reported (OSC 7), the window title
/// (Ubuntu's and Debian's default prompt sets `user@host: <dir>`), then the
/// prompt on the cursor's line (`user@host:<dir>$`). May start with `~`
/// (resolved against the SFTP home folder); `None` when none of them tells.
pub fn shell_folder(
    reported: Option<&str>,
    title: Option<&str>,
    prompt_line: Option<&str>,
) -> Option<String> {
    if let Some(p) = reported.map(str::trim).filter(|p| p.starts_with('/')) {
        return Some(p.to_string());
    }
    title
        .and_then(folder_after_user_at_host)
        .or_else(|| prompt_line.and_then(prompt_folder))
}

/// `<dir>` in `user@host: <dir>` / `user@host:<dir>`, when it is a path.
fn folder_after_user_at_host(s: &str) -> Option<String> {
    let at = s.find('@')?;
    let colon = at + s[at..].find(':')?;
    let user_host = &s[..colon];
    // Spaces before the ':' mean this is not `user@host:`.
    if user_host.trim().contains(' ') {
        return None;
    }
    let dir = s[colon + 1..].trim();
    is_path(dir).then(|| dir.to_string())
}

/// The folder in a prompt line such as `sysadmin@media:/opt/stacks$ ls`.
fn prompt_folder(line: &str) -> Option<String> {
    let line = line.trim_start();
    let at = line.find('@')?;
    let colon = at + line[at..].find(':')?;
    if line[..colon].contains(' ') {
        return None;
    }
    let rest = &line[colon + 1..];
    // The prompt ends at the first "$" or "#" followed by a space or the
    // end of the line.
    let end = rest
        .char_indices()
        .find(|&(i, c)| {
            (c == '$' || c == '#')
                && rest[i + c.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        })
        .map(|(i, _)| i)?;
    let dir = rest[..end].trim();
    is_path(dir).then(|| dir.to_string())
}

fn is_path(s: &str) -> bool {
    !s.is_empty() && (s.starts_with('/') || s == "~" || s.starts_with("~/"))
}

/// Files larger than this are not opened with "Edit on my Mac" by a
/// double-click (they would be downloaded first); Download is offered.
pub const EDIT_MAX_BYTES: u64 = 50 * 1000 * 1000;

/// Where "Edit on my Mac" keeps its copy of the server file `remote`: its
/// own folder (`id`) under `base`, named like the server file.
pub fn edit_copy_path(base: &Path, id: u64, remote: &str) -> PathBuf {
    let name = remote
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or("file");
    base.join(id.to_string()).join(name)
}

/// What identifies a version of a server file: its modification time and
/// size.
pub type FileStamp = (Option<u64>, Option<u64>);

pub fn stamp_of(e: &FileEntry) -> FileStamp {
    (e.modified, e.size)
}

/// Whether the server file changed since it was opened (or last saved
/// back), so saving would overwrite someone else's change.
pub fn remote_changed(opened: FileStamp, now: FileStamp) -> bool {
    opened != now
}

/// A time of day in local time, "14:02".
pub fn clock_text(t: SystemTime) -> String {
    let t: DateTime<Local> = t.into();
    t.format("%H:%M").to_string()
}

/// How a click changes a multi-selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickMode {
    /// A plain click: just this item.
    Single,
    /// ⌘-click (Ctrl-click on Linux): add or remove this item.
    Toggle,
    /// Shift-click: everything from the anchor to this item, in view order.
    Range,
}

/// The items chosen after clicking `clicked` (names in `order`, the order
/// shown), given the current choice and its anchor. Returns the new choice
/// (in view order) and the new anchor.
pub fn click_selection(
    chosen: &[String],
    anchor: Option<&str>,
    order: &[String],
    clicked: &str,
    mode: ClickMode,
) -> (Vec<String>, Option<String>) {
    let pos = |n: &str| order.iter().position(|o| o == n);
    let in_order = |set: &[String]| -> Vec<String> {
        order.iter().filter(|o| set.contains(o)).cloned().collect()
    };
    match mode {
        ClickMode::Single => (vec![clicked.to_string()], Some(clicked.to_string())),
        ClickMode::Toggle => {
            let mut set = chosen.to_vec();
            if let Some(i) = set.iter().position(|n| n == clicked) {
                set.remove(i);
                let anchor = set.last().cloned();
                (in_order(&set), anchor)
            } else {
                set.push(clicked.to_string());
                (in_order(&set), Some(clicked.to_string()))
            }
        }
        ClickMode::Range => match (anchor.and_then(pos), pos(clicked)) {
            (Some(a), Some(b)) => {
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                (order[lo..=hi].to_vec(), anchor.map(str::to_string))
            }
            _ => (vec![clicked.to_string()], Some(clicked.to_string())),
        },
    }
}

/// "3 items selected · 12 MB".
pub fn selection_summary(entries: &[FileEntry], chosen: &[String]) -> Option<String> {
    if chosen.len() < 2 {
        return None;
    }
    let bytes: u64 = entries
        .iter()
        .filter(|e| chosen.contains(&e.name) && !e.is_folder())
        .filter_map(|e| e.size)
        .sum();
    let mut s = format!("{} items selected", chosen.len());
    if bytes > 0 {
        s.push_str(&format!(" \u{b7} {}", bytes_text(bytes)));
    }
    Some(s)
}
