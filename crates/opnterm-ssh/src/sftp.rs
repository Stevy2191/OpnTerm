// SPDX-License-Identifier: GPL-3.0-or-later
//! File access on a server over SFTP, for the Files tabs.
//!
//! [`Remote`] is SFTP on a channel, whatever carries it: listings and
//! folder and file operations. The apps use [`Sftp`] (feature `native`),
//! which owns its SSH connection (the Files tab signs in on its own, so it
//! works without a terminal open) and adds copies to and from local files
//! with progress and cancel. The web client runs [`Remote`] over its own
//! connection. Remote paths are POSIX strings.

#[cfg(feature = "client")]
use std::path::Path;
#[cfg(feature = "client")]
use std::sync::atomic::{AtomicBool, Ordering};

use opnterm_core::files::{FileEntry, FileKind};
use russh_sftp::client::SftpSession;
use russh_sftp::client::fs::File;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
#[cfg(feature = "client")]
use tokio::io::AsyncReadExt;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

#[cfg(feature = "client")]
use crate::client::{ExecOutput, SshClient};

/// Bytes per read or write during a transfer.
pub const CHUNK: usize = 256 * 1024;

/// What went wrong, as a sentence for the Files tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SftpError(pub String);

impl std::fmt::Display for SftpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SftpError {}

/// "`what` `path`: why", with russh-sftp's status shortened.
pub fn err(what: &str, path: &str, e: impl std::fmt::Display) -> SftpError {
    SftpError(format!("{what} {path}: {}", plain(&e.to_string())))
}

/// Shortens russh-sftp's status texts ("Failure: No such file") to the part a
/// person needs.
fn plain(e: &str) -> String {
    let e = e.trim();
    let lower = e.to_ascii_lowercase();
    if lower.contains("no such file") {
        "it does not exist".into()
    } else if lower.contains("permission denied") {
        "permission denied".into()
    } else {
        e.to_string()
    }
}

/// Reports bytes moved so far in a transfer.
#[cfg(feature = "client")]
pub type Progress<'a> = &'a (dyn Fn(u64) + Send + Sync);

/// SFTP on one channel.
pub struct Remote {
    session: SftpSession,
}

impl Remote {
    /// Starts SFTP on `stream`, a channel whose `sftp` subsystem was
    /// requested.
    pub async fn new<S>(stream: S) -> Result<Remote, SftpError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        SftpSession::new(stream)
            .await
            .map(|session| Remote { session })
            .map_err(|e| SftpError(format!("SFTP is not available: {e}")))
    }

    #[cfg(feature = "client")]
    fn from_session(session: SftpSession) -> Remote {
        Remote { session }
    }

    /// SFTP on a new channel of `client`, which stays the caller's.
    #[cfg(feature = "client")]
    pub async fn on(client: &SshClient) -> Result<Remote, SftpError> {
        client
            .open_sftp()
            .await
            .map(Remote::from_session)
            .map_err(|e| SftpError(e.to_string()))
    }

    /// The folder SFTP starts in (normally the user's home folder).
    pub async fn home(&self) -> Result<String, SftpError> {
        self.canonicalize(".").await
    }

    /// The absolute form of `path` (resolves `.`, `..` and links).
    pub async fn canonicalize(&self, path: &str) -> Result<String, SftpError> {
        self.session
            .canonicalize(path)
            .await
            .map_err(|e| err("Could not open", path, e))
    }

    /// The entry at `path` (following links).
    pub async fn stat(&self, path: &str) -> Result<FileEntry, SftpError> {
        let attrs = self
            .session
            .metadata(path)
            .await
            .map_err(|e| err("Could not read", path, e))?;
        Ok(entry(file_name(path), &attrs))
    }

    /// The entries of the folder `path`, without `.` and `..`.
    pub async fn list(&self, path: &str) -> Result<Vec<FileEntry>, SftpError> {
        let dir = self
            .session
            .read_dir(path)
            .await
            .map_err(|e| err("Could not open", path, e))?;
        let mut out = Vec::new();
        for d in dir {
            let name = d.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let attrs = d.metadata();
            let mut e = entry(name, &attrs);
            if e.kind == FileKind::Link {
                let full = join(path, &e.name);
                e.link_target = self.session.read_link(full.clone()).await.ok();
                // A link to a folder opens like a folder.
                if let Ok(target) = self.session.metadata(full).await
                    && target.is_dir()
                {
                    e.kind = FileKind::Folder;
                }
            }
            out.push(e);
        }
        Ok(out)
    }

    pub async fn mkdir(&self, path: &str) -> Result<(), SftpError> {
        self.session
            .create_dir(path)
            .await
            .map_err(|e| err("Could not create", path, e))
    }

    /// Creates an empty file; fails if `path` already exists.
    pub async fn create_file(&self, path: &str) -> Result<(), SftpError> {
        let mut f = self
            .session
            .open_with_flags(
                path,
                OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
            )
            .await
            .map_err(|e| err("Could not create", path, e))?;
        f.shutdown()
            .await
            .map_err(|e| err("Could not create", path, e))
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<(), SftpError> {
        self.session
            .rename(from, to)
            .await
            .map_err(|e| err("Could not rename", from, e))
    }

    /// Deletes a file, or a folder with everything in it. A link to a folder
    /// is only a link: what it points to stays.
    pub async fn remove(&self, path: &str, folder: bool) -> Result<(), SftpError> {
        let folder = folder
            && self
                .session
                .symlink_metadata(path)
                .await
                .map_err(|e| err("Could not delete", path, e))?
                .is_dir();
        if !folder {
            return self
                .session
                .remove_file(path)
                .await
                .map_err(|e| err("Could not delete", path, e));
        }
        // Depth first, without recursion (async recursion needs boxing).
        let mut stack = vec![(path.to_string(), false)];
        while let Some((dir, emptied)) = stack.pop() {
            if emptied {
                self.session
                    .remove_dir(&dir)
                    .await
                    .map_err(|e| err("Could not delete", &dir, e))?;
                continue;
            }
            stack.push((dir.clone(), true));
            for e in self.list_raw(&dir).await? {
                let p = join(&dir, &e.name);
                if e.kind == FileKind::Folder {
                    stack.push((p, false));
                } else {
                    self.session
                        .remove_file(&p)
                        .await
                        .map_err(|er| err("Could not delete", &p, er))?;
                }
            }
        }
        Ok(())
    }

    /// Like [`list`](Self::list) but links stay links (deleting a link to a
    /// folder must not delete the folder's contents).
    async fn list_raw(&self, path: &str) -> Result<Vec<FileEntry>, SftpError> {
        let dir = self
            .session
            .read_dir(path)
            .await
            .map_err(|e| err("Could not open", path, e))?;
        Ok(dir
            .filter(|d| d.file_name() != "." && d.file_name() != "..")
            .map(|d| entry(d.file_name(), &d.metadata()))
            .collect())
    }

    /// Every file under the folder `root`, as paths relative to it, with
    /// their sizes; folders are listed too (with `None`) so empty ones can
    /// be created.
    pub async fn walk(&self, root: &str) -> Result<Vec<(String, Option<u64>)>, SftpError> {
        let mut out = Vec::new();
        let mut stack = vec![String::new()];
        while let Some(rel) = stack.pop() {
            let dir = if rel.is_empty() {
                root.to_string()
            } else {
                join(root, &rel)
            };
            for e in self.list_raw(&dir).await? {
                let child = if rel.is_empty() {
                    e.name.clone()
                } else {
                    format!("{rel}/{}", e.name)
                };
                match e.kind {
                    FileKind::Folder => {
                        out.push((child.clone(), None));
                        stack.push(child);
                    }
                    FileKind::File => out.push((child, Some(e.size.unwrap_or(0)))),
                    // Links and special files are skipped in folder copies.
                    FileKind::Link | FileKind::Other => {}
                }
            }
        }
        Ok(out)
    }

    /// Opens the file `path` for reading.
    pub async fn open_read(&self, path: &str) -> Result<File, SftpError> {
        self.session
            .open(path)
            .await
            .map_err(|e| err("Could not open", path, e))
    }

    /// Opens the file `path` for writing, created or emptied.
    pub async fn open_write(&self, path: &str) -> Result<File, SftpError> {
        self.session
            .open_with_flags(
                path,
                OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
            )
            .await
            .map_err(|e| err("Could not create", path, e))
    }

    /// Pastes images (#94): makes `folder` (blank: the default; `~` is the
    /// home folder), deletes images pasted there more than a week ago,
    /// writes each `(extension, bytes)` under a dated name and returns
    /// their absolute paths, to type at the cursor. `now`: seconds since
    /// the Unix epoch.
    pub async fn paste_images(
        &self,
        folder: &str,
        images: &[(&str, &[u8])],
        now: u64,
    ) -> Result<Vec<String>, SftpError> {
        use opnterm_core::paste;
        if let Some((_, big)) = images.iter().find(|(_, b)| b.len() > paste::MAX_BYTES) {
            return Err(SftpError(format!(
                "That image is {} MB; images up to {} MB are pasted.",
                big.len() / (1024 * 1024),
                paste::MAX_BYTES / (1024 * 1024)
            )));
        }
        let home = self.home().await?;
        let dir = paste::resolve_folder(folder, &home);
        for d in paste::folder_chain(&dir) {
            if self.session.metadata(d.clone()).await.is_err() {
                self.mkdir(&d).await?;
            }
        }
        let present = self.list(&dir).await?;
        for e in &present {
            if e.kind == FileKind::File
                && paste::is_pasted_name(&e.name)
                && paste::is_stale(e.modified, now)
            {
                let _ = self.session.remove_file(join(&dir, &e.name)).await;
            }
        }
        let taken: Vec<String> = present.into_iter().map(|e| e.name).collect();
        let exts: Vec<&str> = images.iter().map(|(e, _)| *e).collect();
        let names = paste::file_names(now, &exts, &taken);
        let mut paths = Vec::new();
        for ((_, bytes), name) in images.iter().zip(names) {
            let path = join(&dir, &name);
            let mut f = self.open_write(&path).await?;
            let written = async {
                for chunk in bytes.chunks(CHUNK) {
                    f.write_all(chunk).await?;
                }
                f.shutdown().await
            }
            .await;
            if let Err(e) = written {
                self.discard(&path).await;
                return Err(err("Could not write", &path, e));
            }
            paths.push(path);
        }
        Ok(paths)
    }

    /// Writes `bytes` to the file `path` (created or emptied).
    pub async fn put(&self, path: &str, bytes: &[u8]) -> Result<(), SftpError> {
        let mut f = self.open_write(path).await?;
        f.write_all(bytes)
            .await
            .map_err(|e| err("Could not write", path, e))?;
        f.shutdown()
            .await
            .map_err(|e| err("Could not write", path, e))
    }

    /// Removes a partly written file after a failed or cancelled upload.
    pub async fn discard(&self, path: &str) {
        let _ = self.session.remove_file(path).await;
    }

    /// Ends SFTP (the channel closes; the connection stays).
    pub async fn close(&self) {
        let _ = self.session.close().await;
    }
}

/// A signed-in SFTP session and the connection it runs on.
#[cfg(feature = "client")]
pub struct Sftp {
    remote: Remote,
    /// Kept so the connection stays up; closed by [`Sftp::close`]. Also
    /// runs commands next to SFTP ([`Sftp::exec_output`]).
    client: tokio::sync::Mutex<Option<std::sync::Arc<SshClient>>>,
}

#[cfg(feature = "client")]
impl std::ops::Deref for Sftp {
    type Target = Remote;

    fn deref(&self) -> &Remote {
        &self.remote
    }
}

#[cfg(feature = "client")]
impl Sftp {
    /// SFTP on a connection held elsewhere (a session on the OpnTerm
    /// server): closing it ends SFTP only.
    pub fn over(remote: Remote) -> Sftp {
        Sftp {
            remote,
            client: tokio::sync::Mutex::new(None),
        }
    }

    /// Starts SFTP on `client` (signed in).
    pub async fn open(client: SshClient) -> Result<Sftp, SftpError> {
        match client.open_sftp().await {
            Ok(session) => Ok(Sftp {
                remote: Remote::from_session(session),
                client: tokio::sync::Mutex::new(Some(std::sync::Arc::new(client))),
            }),
            Err(e) => {
                client.close().await;
                Err(SftpError(e.to_string()))
            }
        }
    }

    /// Copies the remote file `remote` to `local`, calling `progress` with
    /// the bytes written so far. Stops (and removes the partial file) when
    /// `cancel` is set.
    pub async fn download(
        &self,
        remote: &str,
        local: &Path,
        progress: Progress<'_>,
        cancel: &AtomicBool,
    ) -> Result<u64, SftpError> {
        let mut src = self.open_read(remote).await?;
        let shown = local.display().to_string();
        let mut dst = tokio::fs::File::create(local)
            .await
            .map_err(|e| err("Could not create", &shown, e))?;
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        let result = async {
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(SftpError("Cancelled".into()));
                }
                let n = src
                    .read(&mut buf)
                    .await
                    .map_err(|e| err("Could not read", remote, e))?;
                if n == 0 {
                    break;
                }
                dst.write_all(&buf[..n])
                    .await
                    .map_err(|e| err("Could not write", &shown, e))?;
                done += n as u64;
                progress(done);
            }
            dst.flush()
                .await
                .map_err(|e| err("Could not write", &shown, e))?;
            Ok(done)
        }
        .await;
        let _ = src.shutdown().await;
        if result.is_err() {
            drop(dst);
            let _ = tokio::fs::remove_file(local).await;
        }
        result
    }

    /// Copies the local file `local` to `remote` (replacing it), calling
    /// `progress` with the bytes sent so far. Stops (and removes the partial
    /// file) when `cancel` is set.
    pub async fn upload(
        &self,
        local: &Path,
        remote: &str,
        progress: Progress<'_>,
        cancel: &AtomicBool,
    ) -> Result<u64, SftpError> {
        let shown = local.display().to_string();
        let mut src = tokio::fs::File::open(local)
            .await
            .map_err(|e| err("Could not open", &shown, e))?;
        let mut dst = self.open_write(remote).await?;
        let mut buf = vec![0u8; CHUNK];
        let mut done = 0u64;
        let result = async {
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(SftpError("Cancelled".into()));
                }
                let n = src
                    .read(&mut buf)
                    .await
                    .map_err(|e| err("Could not read", &shown, e))?;
                if n == 0 {
                    break;
                }
                dst.write_all(&buf[..n])
                    .await
                    .map_err(|e| err("Could not write", remote, e))?;
                done += n as u64;
                progress(done);
            }
            dst.flush()
                .await
                .map_err(|e| err("Could not write", remote, e))?;
            Ok(done)
        }
        .await;
        let _ = dst.shutdown().await;
        if result.is_err() {
            self.discard(remote).await;
        }
        result
    }

    /// Whether commands can run on this SFTP's connection: it has its own
    /// (not SFTP over a session on the OpnTerm server).
    pub async fn can_exec(&self) -> bool {
        self.client.lock().await.is_some()
    }

    /// Runs `command` on the same connection (Compress and Extract in the
    /// Files tab).
    pub async fn exec_output(&self, command: &str) -> Result<ExecOutput, SftpError> {
        let client = self.client.lock().await.clone();
        match client {
            Some(c) => c
                .exec_output(command)
                .await
                .map_err(|e| SftpError(e.to_string())),
            None => Err(SftpError("Commands can't run over this connection.".into())),
        }
    }

    /// Ends SFTP and the connection.
    pub async fn close(&self) {
        self.remote.close().await;
        if let Some(c) = self.client.lock().await.take() {
            c.close().await;
        }
    }
}

fn entry(name: String, a: &FileAttributes) -> FileEntry {
    let kind = if a.is_symlink() {
        FileKind::Link
    } else if a.is_dir() {
        FileKind::Folder
    } else if a.is_regular() {
        FileKind::File
    } else {
        FileKind::Other
    };
    FileEntry {
        name,
        kind,
        size: a.size,
        modified: a.mtime.map(u64::from),
        mode: a.permissions.map(|p| p & 0o7777),
        owner: a.user.clone().or_else(|| a.uid.map(|u| u.to_string())),
        link_target: None,
    }
}

/// `dir` + `/` + `name`, without doubling the slash.
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// The last part of a POSIX path.
pub fn file_name(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .to_string()
}

/// A backup destination's folder on a host (#21), for
/// [`opnterm_core::destinations::save`].
pub struct SftpDest<'a> {
    remote: &'a Remote,
    /// The folder's parts.
    base: Vec<String>,
    /// From `/`; else inside the home folder (where SFTP starts).
    absolute: bool,
}

impl<'a> SftpDest<'a> {
    /// `path`: absolute (`/srv/backups`), or inside the home folder
    /// (`backups`, `~/backups`; blank is the home folder itself).
    pub fn new(remote: &'a Remote, path: &str) -> SftpDest<'a> {
        let p = path.trim();
        let absolute = p.starts_with('/');
        let rel = p
            .strip_prefix("~/")
            .unwrap_or(if p == "~" { "" } else { p });
        SftpDest {
            remote,
            base: opnterm_core::destinations::path_parts(rel),
            absolute,
        }
    }

    fn path(&self, parts: &[String]) -> String {
        let all: Vec<&str> = self.base.iter().chain(parts).map(String::as_str).collect();
        match (self.absolute, all.is_empty()) {
            (true, _) => format!("/{}", all.join("/")),
            (false, true) => ".".into(),
            (false, false) => all.join("/"),
        }
    }
}

impl opnterm_core::destinations::DestFs for SftpDest<'_> {
    async fn list(
        &mut self,
        dir: &[String],
    ) -> Result<Vec<opnterm_core::destinations::Listed>, String> {
        let path = self.path(dir);
        match self.remote.list_raw(&path).await {
            Ok(v) => Ok(v
                .into_iter()
                .map(|e| opnterm_core::destinations::Listed {
                    folder: e.kind == FileKind::Folder,
                    modified: e.modified.unwrap_or(0),
                    name: e.name,
                })
                .collect()),
            Err(e) if e.0.contains("does not exist") => Ok(Vec::new()),
            Err(e) => Err(e.0),
        }
    }

    async fn make_dirs(&mut self, dir: &[String]) -> Result<(), String> {
        let all: Vec<String> = self.base.iter().chain(dir).cloned().collect();
        if all.is_empty() {
            return Ok(());
        }
        // Most saves go to a folder that is already there.
        let deepest = self.path(dir);
        if let Ok(e) = self.remote.stat(&deepest).await {
            return if e.kind == FileKind::Folder {
                Ok(())
            } else {
                Err(format!("{deepest} is a file, not a folder."))
            };
        }
        for n in 1..=all.len() {
            let p = if self.absolute {
                format!("/{}", all[..n].join("/"))
            } else {
                all[..n].join("/")
            };
            match self.remote.stat(&p).await {
                Ok(e) if e.kind == FileKind::Folder => {}
                Ok(_) => return Err(format!("{p} is a file, not a folder.")),
                Err(_) => self.remote.mkdir(&p).await.map_err(|e| e.0)?,
            }
        }
        Ok(())
    }

    async fn read(&mut self, path: &[String]) -> Result<Vec<u8>, String> {
        use tokio::io::AsyncReadExt;
        let p = self.path(path);
        let mut f = self.remote.open_read(&p).await.map_err(|e| e.0)?;
        let mut out = Vec::new();
        f.read_to_end(&mut out)
            .await
            .map_err(|e| err("Could not read", &p, e).0)?;
        Ok(out)
    }

    async fn write(&mut self, path: &[String], bytes: &[u8]) -> Result<(), String> {
        let p = self.path(path);
        let mut f = self.remote.open_write(&p).await.map_err(|e| e.0)?;
        f.write_all(bytes)
            .await
            .map_err(|e| err("Could not write", &p, e).0)?;
        f.shutdown()
            .await
            .map_err(|e| err("Could not write", &p, e).0)
    }

    async fn replace(&mut self, from: &[String], to: &[String]) -> Result<(), String> {
        let (from, to) = (self.path(from), self.path(to));
        // SFTP's rename refuses a name that exists (OpenSSH): the old file
        // is moved aside first and removed once the new one is in place,
        // so the file is never half-written.
        if self.remote.stat(&to).await.is_err() {
            return self.remote.rename(&from, &to).await.map_err(|e| e.0);
        }
        let aside = format!("{to}.opnterm-old");
        let _ = self.remote.remove(&aside, false).await;
        self.remote.rename(&to, &aside).await.map_err(|e| e.0)?;
        if let Err(e) = self.remote.rename(&from, &to).await {
            let _ = self.remote.rename(&aside, &to).await;
            return Err(e.0);
        }
        let _ = self.remote.remove(&aside, false).await;
        Ok(())
    }

    async fn remove(&mut self, path: &[String]) -> Result<(), String> {
        let p = self.path(path);
        self.remote.remove(&p, false).await.map_err(|e| e.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(join("/opt", "stacks"), "/opt/stacks");
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(file_name("/opt/stacks/OpnTerm"), "OpnTerm");
        assert_eq!(file_name("/opt/stacks/"), "stacks");
        assert_eq!(file_name("notes.md"), "notes.md");
    }

    #[test]
    fn friendly_errors() {
        assert_eq!(plain("Failure: No such file"), "it does not exist");
        assert_eq!(plain("Permission denied"), "permission denied");
        assert_eq!(plain("Something else"), "Something else");
    }

    #[test]
    fn entries_from_attributes() {
        let mut a = FileAttributes::empty();
        a.size = Some(42);
        a.permissions = Some(0o100644);
        a.mtime = Some(1_700_000_000);
        a.uid = Some(1000);
        let e = entry("notes.md".into(), &a);
        assert_eq!(e.kind, FileKind::File);
        assert_eq!(e.mode, Some(0o644));
        assert_eq!(e.owner.as_deref(), Some("1000"));
        a.permissions = Some(0o040755);
        assert_eq!(entry("d".into(), &a).kind, FileKind::Folder);
        a.permissions = Some(0o120777);
        assert_eq!(entry("l".into(), &a).kind, FileKind::Link);
    }
}
