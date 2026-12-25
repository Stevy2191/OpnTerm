// SPDX-License-Identifier: GPL-3.0-or-later
//! Folder listings, on this Mac or on a server (SFTP), and what the Files
//! tabs (the apps' and the web client's) show about them: sizes,
//! permissions, server paths, sorting and the transfer list.

/// A file, folder or link in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub kind: FileKind,
    /// Bytes; `None` when unknown.
    pub size: Option<u64>,
    /// Seconds since the Unix epoch; `None` when unknown.
    pub modified: Option<u64>,
    /// Unix permission bits (`0o755`), when known.
    pub mode: Option<u32>,
    /// The owning user's name (or uid), when known.
    pub owner: Option<String>,
    /// Where a symbolic link points, when known.
    pub link_target: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileKind {
    Folder,
    File,
    /// A symbolic link (it may point to a file or a folder).
    Link,
    Other,
}

impl FileEntry {
    pub fn is_folder(&self) -> bool {
        self.kind == FileKind::Folder
    }

    /// Hidden on Unix: the name starts with a dot.
    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }
}

/// Folders first, then by name ignoring case (like Finder).
pub fn sort_entries(entries: &mut [FileEntry]) {
    entries.sort_by(|a, b| {
        b.is_folder()
            .cmp(&a.is_folder())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// The entries to show: sorted, without dot-files unless `show_hidden`.
pub fn visible_entries(entries: &[FileEntry], show_hidden: bool) -> Vec<FileEntry> {
    let mut out: Vec<FileEntry> = entries
        .iter()
        .filter(|e| show_hidden || !e.is_hidden())
        .cloned()
        .collect();
    sort_entries(&mut out);
    out
}

/// "2 KB", "340 MB", "1.1 GB" (decimal units, like Finder); "—" for folders
/// and unknown sizes.
pub fn size_text(e: &FileEntry) -> String {
    match (e.kind, e.size) {
        (FileKind::Folder, _) | (_, None) => "\u{2014}".into(),
        (_, Some(n)) => bytes_text(n),
    }
}

/// A byte count for people: "512 bytes", "2 KB", "1.1 GB".
pub fn bytes_text(n: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if n < 1000 {
        return if n == 1 {
            "1 byte".into()
        } else {
            format!("{n} bytes")
        };
    }
    let mut v = n as f64 / 1000.0;
    let mut unit = 0;
    while v >= 999.5 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    if v < 10.0 && unit > 0 {
        format!("{v:.1} {}", UNITS[unit])
    } else {
        format!("{v:.0} {}", UNITS[unit])
    }
}

/// `drwxr-xr-x` style permissions.
pub fn mode_text(e: &FileEntry) -> String {
    let Some(mode) = e.mode else {
        return String::new();
    };
    let kind = match e.kind {
        // A link shows as a link even when it points to a folder.
        _ if e.link_target.is_some() => 'l',
        FileKind::Folder => 'd',
        FileKind::Link => 'l',
        _ => '-',
    };
    let mut s = String::from(kind);
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 0o7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
}

/// The folder above `path` on the server ("/" stays "/").
pub fn remote_parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => trimmed[..i].to_string(),
    }
}

/// `name` inside the server folder `dir`.
pub fn remote_join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// A typed server path made absolute: `~` and `~/x` against `home`, a
/// relative path against `cwd`.
pub fn remote_resolve(typed: &str, cwd: &str, home: &str) -> String {
    let t = typed.trim();
    if t.is_empty() {
        return cwd.to_string();
    }
    if t == "~" {
        return home.to_string();
    }
    if let Some(rest) = t.strip_prefix("~/") {
        return remote_join(home, rest);
    }
    if t.starts_with('/') {
        t.to_string()
    } else {
        remote_join(cwd, t)
    }
}

/// Which way a transfer goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Mac to server.
    Upload,
    /// Server to Mac.
    Download,
}

/// How a transfer stands.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TransferState {
    Running,
    Done,
    Cancelled,
    Failed(String),
}

/// One line of the transfer list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TransferRow {
    pub id: u64,
    pub name: String,
    pub direction: Direction,
    pub done: u64,
    /// Bytes in total, when known.
    pub total: Option<u64>,
    pub state: TransferState,
}

impl TransferRow {
    /// Fraction done (0–1), when the total is known.
    pub fn fraction(&self) -> Option<f32> {
        match (&self.state, self.total) {
            (TransferState::Done, _) => Some(1.0),
            (_, Some(0)) => Some(1.0),
            (_, Some(t)) => Some((self.done as f64 / t as f64).clamp(0.0, 1.0) as f32),
            _ => None,
        }
    }

    /// "682 MB of 1.1 GB", "Done", "Cancelled", or the error.
    pub fn status_text(&self) -> String {
        match &self.state {
            TransferState::Running => match self.total {
                Some(t) => format!("{} of {}", bytes_text(self.done), bytes_text(t)),
                None => bytes_text(self.done),
            },
            TransferState::Done => match self.total {
                Some(t) => format!("Done \u{b7} {}", bytes_text(t)),
                None => "Done".into(),
            },
            TransferState::Cancelled => "Cancelled".into(),
            TransferState::Failed(e) => e.clone(),
        }
    }

    /// "↑ name" for uploads, "↓ name" for downloads.
    pub fn label(&self) -> String {
        let arrow = match self.direction {
            Direction::Upload => '\u{2191}',
            Direction::Download => '\u{2193}',
        };
        format!("{arrow} {}", self.name)
    }
}

/// "2 active · 1 done" for the transfer list's heading.
pub fn transfers_summary(rows: &[TransferRow]) -> String {
    let active = rows
        .iter()
        .filter(|r| r.state == TransferState::Running)
        .count();
    let finished = rows.len() - active;
    match (active, finished) {
        (0, 0) => String::new(),
        (a, 0) => format!("{a} active"),
        (0, f) => format!("{f} finished"),
        (a, f) => format!("{a} active \u{b7} {f} finished"),
    }
}

/// The question before deleting `names` on the server.
pub fn delete_question(names: &[String], folders: usize) -> (String, String) {
    let title = match names {
        [one] => format!("Delete \u{201c}{one}\u{201d}?"),
        many => {
            let count = |n: usize, what: &str| match n {
                1 => format!("1 {what}"),
                n => format!("{n} {what}s"),
            };
            let files = many.len().saturating_sub(folders);
            match (files, folders) {
                (f, 0) => format!("Delete {}?", count(f, "file")),
                (0, d) => format!("Delete {}?", count(d, "folder")),
                (f, d) => format!("Delete {} and {}?", count(f, "file"), count(d, "folder")),
            }
        }
    };
    let body = if folders > 0 {
        "Folders are deleted with everything in them. This cannot be undone.".to_string()
    } else {
        "This cannot be undone.".to_string()
    };
    (title, body)
}

/// The parts of a server path for the breadcrumb bar, each with the path it
/// opens: `/opt/stacks` → `/`, `opt`, `stacks`.
pub fn breadcrumbs(path: &str) -> Vec<(String, String)> {
    let mut out = vec![("/".to_string(), "/".to_string())];
    let mut acc = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        acc.push('/');
        acc.push_str(part);
        out.push((part.to_string(), acc.clone()));
    }
    out
}

/// `path` and every folder above it, from the root down (for opening the
/// folder tree to the current folder).
pub fn ancestors(path: &str) -> Vec<String> {
    breadcrumbs(path).into_iter().map(|(_, p)| p).collect()
}

/// Back and forward for a Files tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    back: Vec<String>,
    forward: Vec<String>,
}

impl History {
    /// Going from `from` to a new folder: `from` goes on the back stack and
    /// forward is cleared.
    pub fn visit(&mut self, from: &str, to: &str) {
        if from.is_empty() || from == to {
            return;
        }
        self.back.push(from.to_string());
        self.forward.clear();
    }

    /// The folder Back opens, given the current one.
    pub fn back(&mut self, current: &str) -> Option<String> {
        let to = self.back.pop()?;
        self.forward.push(current.to_string());
        Some(to)
    }

    /// The folder Forward opens, given the current one.
    pub fn forward(&mut self, current: &str) -> Option<String> {
        let to = self.forward.pop()?;
        self.back.push(current.to_string());
        Some(to)
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

/// How a listing is sorted (folders always come first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    Modified,
}

impl SortBy {
    pub const ALL: [SortBy; 3] = [SortBy::Name, SortBy::Size, SortBy::Modified];

    pub fn label(self) -> &'static str {
        match self {
            SortBy::Name => "Name",
            SortBy::Size => "Size",
            SortBy::Modified => "Modified",
        }
    }
}

/// The entries to show: without dot-files unless `show_hidden`, matching
/// `query` (case-insensitive, in the name) when given, folders first, then
/// by `by`, ascending or not.
pub fn shown_entries(
    entries: &[FileEntry],
    show_hidden: bool,
    query: &str,
    by: SortBy,
    ascending: bool,
) -> Vec<FileEntry> {
    let q = query.trim().to_lowercase();
    let mut out: Vec<FileEntry> = entries
        .iter()
        .filter(|e| show_hidden || !e.is_hidden())
        .filter(|e| q.is_empty() || e.name.to_lowercase().contains(&q))
        .cloned()
        .collect();
    out.sort_by(|a, b| {
        let order = match by {
            SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortBy::Size => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
            SortBy::Modified => a.modified.unwrap_or(0).cmp(&b.modified.unwrap_or(0)),
        }
        .then_with(|| a.name.cmp(&b.name));
        b.is_folder()
            .cmp(&a.is_folder())
            .then(if ascending { order } else { order.reverse() })
    });
    out
}

/// The line under a tile: where a link points, a file's size, or nothing.
pub fn tile_subtitle(e: &FileEntry) -> String {
    if let Some(t) = &e.link_target {
        return format!("\u{2192} {t}");
    }
    match (e.kind, e.size) {
        (FileKind::File, Some(n)) => bytes_text(n),
        _ => String::new(),
    }
}

/// "24 items", "1 item", or "3 of 24 items" while searching.
pub fn items_text(shown: usize, total: usize, searching: bool) -> String {
    let noun = |n: usize| if n == 1 { "item" } else { "items" };
    if searching && shown != total {
        format!("{shown} of {total} {}", noun(total))
    } else {
        format!("{shown} {}", noun(shown))
    }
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

/// What the header's tick box does: chooses every item shown, or none when
/// all of them are already chosen.
pub fn toggle_all(chosen: &[String], order: &[String]) -> Vec<String> {
    if all_chosen(chosen, order) {
        Vec::new()
    } else {
        order.to_vec()
    }
}

/// Whether every item shown is chosen (never for an empty folder).
pub fn all_chosen(chosen: &[String], order: &[String]) -> bool {
    !order.is_empty() && order.iter().all(|n| chosen.contains(n))
}

/// The .zip a download of `chosen` (items of the folder `dir`) is saved as:
/// the item's name for one, the folder's for several.
pub fn download_name(dir: &str, chosen: &[String]) -> String {
    let name = match chosen {
        [one] => one.as_str(),
        _ => dir.rsplit('/').find(|p| !p.is_empty()).unwrap_or("Files"),
    };
    format!("{name}.zip")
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
