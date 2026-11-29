// SPDX-License-Identifier: GPL-3.0-or-later
//! One entry of a folder listing, on this Mac or on a server (SFTP).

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
