// SPDX-License-Identifier: GPL-3.0-or-later
//! Files: a host's files over SFTP, opened from a connected SSH session
//! (its questions, a password asked every time, come as the terminal's).
//! Blocking: call these off the main thread.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use opnterm_core::archive::{self, Dest, Format};

use opnterm_core::files::{FileEntry, FileKind};
use opnterm_ssh::sftp::{Sftp, file_name, join};

use crate::error::MobileError;
use crate::session::{Commands, Session};

/// Told how far a copy has got. Implemented in Kotlin.
#[uniffi::export(with_foreign)]
pub trait TransferListener: Send + Sync {
    /// `done` bytes copied so far.
    fn on_progress(&self, done: u64);
}

/// One entry of a folder.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileItem {
    pub name: String,
    /// The full remote path.
    pub path: String,
    pub folder: bool,
    /// A symbolic link (open it as a folder if it is one).
    pub link: bool,
    pub size: Option<u64>,
    /// Unix seconds.
    pub modified: Option<u64>,
}

/// An SFTP connection to one host.
#[derive(uniffi::Object)]
pub struct Files {
    sftp: Sftp,
    /// The session on the server it runs in, ended with it.
    on_server: Option<Commands>,
    handle: tokio::runtime::Handle,
    cancel: AtomicBool,
    /// The host's name, for titles.
    host: String,
    /// The terminal Files was opened from: Compress and Extract run their
    /// commands on its command connection (direct, or on the server).
    session: Weak<Session>,
}

/// What Compress makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ArchiveFormat {
    Zip,
    TarGz,
}

impl From<ArchiveFormat> for Format {
    fn from(f: ArchiveFormat) -> Format {
        match f {
            ArchiveFormat::Zip => Format::Zip,
            ArchiveFormat::TarGz => Format::TarGz,
        }
    }
}

/// What kind of archive a file is ("ZIP (.zip)"), or `None` when it is
/// none OpnTerm can extract.
#[uniffi::export]
pub fn archive_kind(name: String) -> Option<String> {
    Format::of(&name).map(|f| f.label().to_string())
}

/// The archive name Compress suggests for these items.
#[uniffi::export]
pub fn archive_suggest(names: Vec<String>, format: ArchiveFormat) -> String {
    archive::archive_name(&names, format.into())
}

/// The folder "Extract to" makes for an archive ("logs.tar.gz": "logs").
#[uniffi::export]
pub fn extract_folder(name: String) -> String {
    archive::folder_name(&name)
}

fn fail(e: impl std::fmt::Display) -> MobileError {
    MobileError::Invalid(e.to_string())
}

/// Folders first, then by name (case ignored).
fn items(dir: &str, entries: Vec<FileEntry>) -> Vec<FileItem> {
    let mut v: Vec<FileItem> = entries
        .into_iter()
        .filter(|e| e.name != "." && e.name != "..")
        .map(|e| FileItem {
            path: join(dir, &e.name),
            folder: e.kind == FileKind::Folder,
            link: e.kind == FileKind::Link,
            size: e.size,
            modified: e.modified,
            name: e.name,
        })
        .collect();
    v.sort_by(|a, b| {
        b.folder
            .cmp(&a.folder)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    v
}

/// The folder a path is in ("/" for "/" itself).
#[uniffi::export]
pub fn parent_path(path: String) -> String {
    let t = path.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => t[..i].into(),
    }
}

#[uniffi::export]
impl Session {
    /// Opens Files on this session's host (SSH only).
    pub fn open_files(self: Arc<Self>) -> Result<Arc<Files>, MobileError> {
        let (origin, prompter) = self.sftp_origin(
            "Connect first: Files signs in like the terminal.",
            "Files needs SSH: it works over SFTP.",
        )?;
        let host = match &origin.target {
            opnterm_connect::Target::Remote { host, .. } => host.name.clone(),
            _ => String::new(),
        };
        let (sftp, on_server) = origin
            .open_sftp(prompter)
            .map_err(|e| MobileError::Invalid(format!("Files couldn't open: {e}")))?;
        Ok(Arc::new(Files {
            sftp,
            on_server,
            handle: origin.handle.clone(),
            cancel: AtomicBool::new(false),
            host,
            session: Arc::downgrade(&self),
        }))
    }
}

#[uniffi::export]
impl Files {
    pub fn host_name(&self) -> String {
        self.host.clone()
    }

    /// The signed-in user's home folder.
    pub fn home(&self) -> Result<String, MobileError> {
        self.handle.block_on(self.sftp.home()).map_err(fail)
    }

    /// A folder's entries, folders first. A link to a folder opens as one.
    pub fn list(&self, path: String) -> Result<Vec<FileItem>, MobileError> {
        let entries = self.handle.block_on(self.sftp.list(&path)).map_err(fail)?;
        Ok(items(&path, entries))
    }

    /// Whether `path` is a folder (following links).
    pub fn is_folder(&self, path: String) -> Result<bool, MobileError> {
        let e = self.handle.block_on(self.sftp.stat(&path)).map_err(fail)?;
        Ok(e.kind == FileKind::Folder)
    }

    pub fn new_folder(&self, dir: String, name: String) -> Result<(), MobileError> {
        let name = checked_name(&name)?;
        self.handle
            .block_on(self.sftp.mkdir(&join(&dir, name)))
            .map_err(fail)
    }

    /// Renames within its folder.
    pub fn rename(&self, path: String, name: String) -> Result<(), MobileError> {
        let name = checked_name(&name)?;
        let to = join(&parent_path(path.clone()), name);
        self.handle
            .block_on(self.sftp.rename(&path, &to))
            .map_err(fail)
    }

    /// Deletes a file, or a folder with everything in it.
    pub fn delete(&self, path: String, folder: bool) -> Result<(), MobileError> {
        self.handle
            .block_on(self.sftp.remove(&path, folder))
            .map_err(fail)
    }

    /// Copies `remote` to the local file `local` (a path, or
    /// `/proc/self/fd/N` for a file the user picked). Returns the bytes.
    pub fn download(
        &self,
        remote: String,
        local: String,
        listener: Arc<dyn TransferListener>,
    ) -> Result<u64, MobileError> {
        self.cancel.store(false, Ordering::Relaxed);
        let progress = move |n: u64| listener.on_progress(n);
        self.handle
            .block_on(
                self.sftp
                    .download(&remote, Path::new(&local), &progress, &self.cancel),
            )
            .map_err(fail)
    }

    /// Copies the local file `local` into the folder `dir` as `name`.
    /// Returns the remote path.
    pub fn upload(
        &self,
        local: String,
        dir: String,
        name: String,
        listener: Arc<dyn TransferListener>,
    ) -> Result<String, MobileError> {
        let name = checked_name(&name)?;
        let remote = join(&dir, name);
        self.cancel.store(false, Ordering::Relaxed);
        let progress = move |n: u64| listener.on_progress(n);
        self.handle
            .block_on(
                self.sftp
                    .upload(Path::new(&local), &remote, &progress, &self.cancel),
            )
            .map_err(fail)?;
        Ok(remote)
    }

    /// Stops the copy under way.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Ends SFTP and its connection.
    pub fn disconnect(&self) {
        self.handle.block_on(async {
            self.sftp.close().await;
            if let Some(s) = self.on_server.clone() {
                s.close().await;
            }
        });
    }

    /// Packs `names` (entries of `dir`) into `dir/out` on the host, with
    /// its own zip or tar. Never overwrites. Can take long: call it off the
    /// main thread.
    pub fn compress(
        &self,
        dir: String,
        names: Vec<String>,
        out: String,
        format: ArchiveFormat,
    ) -> Result<(), MobileError> {
        let cmd = archive::compress_command(&dir, &names, out.trim(), format.into())
            .map_err(|e| MobileError::Invalid(e.into()))?;
        self.run_archive(&cmd)
    }

    /// Unpacks `dir/name` on the host: into `dir` itself, or into a new
    /// folder `into_folder` next to it. Keeps files that are already there.
    pub fn extract(
        &self,
        dir: String,
        name: String,
        into_folder: Option<String>,
    ) -> Result<(), MobileError> {
        let dest = match into_folder {
            Some(f) => Dest::Folder(f.trim().to_string()),
            None => Dest::Here,
        };
        let cmd = archive::extract_command(&dir, &name, &dest)
            .map_err(|e| MobileError::Invalid(e.into()))?;
        self.run_archive(&cmd)
    }
}

impl Files {
    fn run_archive(&self, cmd: &str) -> Result<(), MobileError> {
        let session = self.session.upgrade().ok_or_else(|| {
            MobileError::Invalid(
                "The terminal Files was opened from is closed. Open Files again.".into(),
            )
        })?;
        let (exit, stderr) = session.exec_archive(cmd)?;
        match archive::outcome(exit, &stderr).message() {
            None => Ok(()),
            Some(m) => Err(MobileError::Invalid(m)),
        }
    }
}

/// A file or folder name: not empty, no "/", not "." or "..".
fn checked_name(name: &str) -> Result<&str, MobileError> {
    let n = name.trim();
    if n.is_empty() || n.contains('/') || n == "." || n == ".." {
        return Err(MobileError::Invalid(
            "A name can't be empty or contain \"/\".".into(),
        ));
    }
    Ok(n)
}

/// The name to give a downloaded file.
#[uniffi::export]
pub fn remote_file_name(path: String) -> String {
    file_name(&path)
}

/// Where Files opens: the host's "Files open in" folder (#103) made
/// absolute against `home` (`~` and relative paths), else `home`.
#[uniffi::export]
pub fn files_start(files_path: String, home: String) -> String {
    let p = files_path.trim();
    if p.is_empty() {
        home
    } else {
        opnterm_core::files::remote_resolve(p, &home, &home)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_exports() {
        assert_eq!(
            archive_kind("a.tgz".into()).as_deref(),
            Some("Gzipped tar (.tar.gz)")
        );
        assert_eq!(archive_kind("a.RAR".into()).as_deref(), Some("RAR (.rar)"));
        assert_eq!(archive_kind("notes.txt".into()), None);
        assert_eq!(
            archive_suggest(vec!["site".into()], ArchiveFormat::Zip),
            "site.zip"
        );
        assert_eq!(
            archive_suggest(vec!["a".into(), "b".into()], ArchiveFormat::TarGz),
            "Archive.tar.gz"
        );
        assert_eq!(extract_folder("logs.tar.gz".into()), "logs");
        assert_eq!(Format::from(ArchiveFormat::TarGz), Format::TarGz);
    }

    #[test]
    fn parents_and_names() {
        assert_eq!(parent_path("/home/me/notes.txt".into()), "/home/me");
        assert_eq!(parent_path("/home".into()), "/");
        assert_eq!(files_start("".into(), "/home/me".into()), "/home/me");
        assert_eq!(
            files_start("~/logs".into(), "/home/me".into()),
            "/home/me/logs"
        );
        assert_eq!(
            files_start("/var/log".into(), "/home/me".into()),
            "/var/log"
        );
        assert_eq!(parent_path("/".into()), "/");
        assert_eq!(parent_path("/srv/www/".into()), "/srv");
        assert!(
            checked_name("a/b").is_err()
                && checked_name(" ").is_err()
                && checked_name("..").is_err()
        );
        assert_eq!(checked_name(" notes ").unwrap(), "notes");
    }

    #[test]
    fn folders_come_first() {
        let e = |name: &str, kind| FileEntry {
            name: name.into(),
            kind,
            size: None,
            modified: None,
            mode: None,
            owner: None,
            link_target: None,
        };
        let v = items(
            "/srv",
            vec![
                e("b.txt", FileKind::File),
                e("..", FileKind::Folder),
                e("Zeta", FileKind::Folder),
                e("a.txt", FileKind::File),
                e("alpha", FileKind::Folder),
            ],
        );
        let names: Vec<&str> = v.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "a.txt", "b.txt"]);
        assert_eq!(v[0].path, "/srv/alpha");
    }
}
