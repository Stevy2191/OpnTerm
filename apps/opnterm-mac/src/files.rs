// SPDX-License-Identifier: GPL-3.0-or-later
//! The server side of a Files tab: SFTP operations run on the tokio runtime
//! and report back on the main thread.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use gpui::{App, AsyncApp};
use opnterm_connect::{Sftp, sftp};
use opnterm_core::files::{FileEntry, FileKind};
use opnterm_core::root_file;
use opnterm_core::secret::Secret;
use opnterm_state::Direction;
use opnterm_ui::{FsDone, FsProgress, OpenedFile, RemoteFs, SavedFile, TransferJob};

use crate::host_stats::ServerExec;
use crate::runtime::Runtime;

/// A signed-in SFTP session for one Files tab.
pub struct AppRemoteFs {
    pub sftp: Arc<Sftp>,
    /// Where Compress and Extract run their commands.
    pub exec: Exec,
    /// The host's saved sudo password as it is now, for files only root may
    /// read or change.
    pub sudo: SudoPassword,
}

pub type SudoPassword = Box<dyn Fn(&App) -> Option<Secret>>;

/// How a Files tab runs a command on its host.
pub enum Exec {
    /// On the SFTP connection's own SSH client.
    Direct,
    /// Through the server session the tab's SFTP runs over.
    Server(ServerExec),
}

/// What the editor needs for a file only root may use.
struct AsRoot {
    sftp: Arc<Sftp>,
    /// Over the server session, when the tab's SFTP runs over one.
    server: Option<ServerExec>,
    password: Option<Secret>,
}

impl AsRoot {
    /// Runs a short command; its output, or why it failed.
    async fn run(&self, command: &str) -> Result<(), String> {
        let (ok, out) = match &self.server {
            None => {
                let o = tokio::time::timeout(ROOT_LIMIT, self.sftp.exec_output(command))
                    .await
                    .map_err(|_| "The host did not answer in time.".to_string())?
                    .map_err(|e| e.0)?;
                (
                    o.status == Some(0),
                    String::from_utf8_lossy(&o.stdout).into_owned(),
                )
            }
            Some(on) => {
                let o =
                    opnterm_sync::server_session_exec(&on.client, &on.shared, on.session, command)
                        .await
                        .map_err(|e| e.user_message())?;
                (o.status == Some(0), o.stdout)
            }
        };
        if ok {
            Ok(())
        } else {
            Err(root_file::error_text(&out, self.password.is_some()))
        }
    }

    fn password(&self) -> Option<&str> {
        self.password.as_ref().map(|p| p.expose())
    }

    async fn read(&self, path: &str, max: u64) -> Result<Vec<u8>, String> {
        let dir = root_file::folder(uuid::Uuid::new_v4());
        self.run(&root_file::make_folder(&dir)).await?;
        let r = async {
            self.run(&root_file::read_command(path, &dir, max, self.password()))
                .await?;
            read_all(&self.sftp, &root_file::copy_in(&dir), max).await
        }
        .await;
        let _ = self.run(&root_file::remove_folder(&dir)).await;
        r
    }

    async fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let dir = root_file::folder(uuid::Uuid::new_v4());
        self.run(&root_file::make_folder(&dir)).await?;
        let r = async {
            self.sftp
                .put(&root_file::copy_in(&dir), bytes)
                .await
                .map_err(|e| e.0)?;
            self.run(&root_file::write_command(path, &dir, self.password()))
                .await
        }
        .await;
        let _ = self.run(&root_file::remove_folder(&dir)).await;
        r
    }
}

/// How long one command for the editor may take.
const ROOT_LIMIT: Duration = Duration::from_secs(30);

/// The bytes of the file `path`, at most `max`.
async fn read_all(on: &Sftp, path: &str, max: u64) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncReadExt;
    let f = on.open_read(path).await.map_err(|e| e.0)?;
    let mut out = Vec::new();
    f.take(max)
        .read_to_end(&mut out)
        .await
        .map_err(|e| sftp::err("Could not read", path, e).0)?;
    Ok(out)
}

/// How long Compress or Extract may run before the tab stops waiting.
const EXEC_LIMIT: Duration = Duration::from_secs(60 * 60);
/// How often a command started over a server session is checked on.
const POLL_EVERY: Duration = Duration::from_secs(2);
/// Failed checks in a row before the tab gives up on it.
const POLL_TRIES: u32 = 5;
const TOO_LONG: &str = "It took longer than an hour; the tab stopped waiting.";

impl AppRemoteFs {
    fn as_root(&self, cx: &App) -> AsRoot {
        AsRoot {
            sftp: self.sftp.clone(),
            server: match &self.exec {
                Exec::Direct => None,
                Exec::Server(on) => Some(ServerExec {
                    client: on.client.clone(),
                    shared: on.shared.clone(),
                    session: on.session,
                }),
            },
            password: (self.sudo)(cx),
        }
    }

    fn run<T, F>(&self, cx: &mut App, f: impl FnOnce(Arc<Sftp>) -> F, done: FsDone<T>)
    where
        T: Send + 'static,
        F: std::future::Future<Output = Result<T, String>> + Send + 'static,
    {
        let fut = f(self.sftp.clone());
        cx.global::<Runtime>()
            .spawn_bridged(cx, fut, move |r, cx| done(r, cx))
            .detach();
    }
}

impl RemoteFs for AppRemoteFs {
    fn home(&self, cx: &mut App, done: FsDone<String>) {
        self.run(cx, |s| async move { s.home().await.map_err(|e| e.0) }, done);
    }

    fn stat(&self, path: String, cx: &mut App, done: FsDone<FileEntry>) {
        self.run(
            cx,
            |s| async move { s.stat(&path).await.map_err(|e| e.0) },
            done,
        );
    }

    fn list(&self, path: String, cx: &mut App, done: FsDone<(String, Vec<FileEntry>)>) {
        self.run(
            cx,
            |s| async move {
                let canonical = s.canonicalize(&path).await.map_err(|e| e.0)?;
                let entries = s.list(&canonical).await.map_err(|e| e.0)?;
                Ok((canonical, entries))
            },
            done,
        );
    }

    fn mkdir(&self, path: String, cx: &mut App, done: FsDone<()>) {
        self.run(
            cx,
            |s| async move { s.mkdir(&path).await.map_err(|e| e.0) },
            done,
        );
    }

    fn create_file(&self, path: String, cx: &mut App, done: FsDone<()>) {
        self.run(
            cx,
            |s| async move { s.create_file(&path).await.map_err(|e| e.0) },
            done,
        );
    }

    fn rename(&self, from: String, to: String, cx: &mut App, done: FsDone<()>) {
        self.run(
            cx,
            |s| async move { s.rename(&from, &to).await.map_err(|e| e.0) },
            done,
        );
    }

    fn remove(&self, path: String, folder: bool, cx: &mut App, done: FsDone<()>) {
        self.run(
            cx,
            |s| async move { s.remove(&path, folder).await.map_err(|e| e.0) },
            done,
        );
    }

    fn transfer(
        &self,
        job: TransferJob,
        cx: &mut App,
        mut progress: FsProgress,
        done: FsDone<u64>,
    ) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = async_channel::bounded::<(u64, Option<u64>)>(4);
        // Progress: tokio -> main thread (dropped updates are fine).
        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Ok((n, total)) = rx.recv().await {
                cx.update(|cx| progress(n, total, cx));
            }
        })
        .detach();
        let (sftp, stop) = (self.sftp.clone(), cancel.clone());
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move { run_transfer(&sftp, job, &stop, tx).await },
                move |r, cx| done(r, cx),
            )
            .detach();
        cancel
    }

    fn can_exec(&self) -> bool {
        true
    }

    fn exec(&self, command: String, cx: &mut App, done: FsDone<(Option<i64>, String)>) {
        let fut: std::pin::Pin<Box<dyn std::future::Future<Output = _> + Send>> = match &self.exec {
            Exec::Direct => {
                let s = self.sftp.clone();
                Box::pin(async move {
                    let out = tokio::time::timeout(EXEC_LIMIT, s.exec_output(&command))
                        .await
                        .map_err(|_| TOO_LONG.to_string())?
                        .map_err(|e| e.0)?;
                    Ok((
                        out.status.map(i64::from),
                        String::from_utf8_lossy(&out.stderr).into_owned(),
                    ))
                })
            }
            Exec::Server(on) => {
                let on = ServerExec {
                    client: on.client.clone(),
                    shared: on.shared.clone(),
                    session: on.session,
                };
                Box::pin(async move { server_exec(&on, &command).await })
            }
        };
        cx.global::<Runtime>()
            .spawn_bridged(cx, fut, move |r, cx| done(r, cx))
            .detach();
    }

    fn read_file(&self, path: String, max: u64, cx: &mut App, done: FsDone<OpenedFile>) {
        let root = self.as_root(cx);
        self.run(
            cx,
            move |s| async move {
                let mut entry = s.stat(&path).await.map_err(|e| e.0)?;
                match entry.kind {
                    FileKind::Folder => return Err("it is a folder".into()),
                    // Reading a device or a pipe may never end.
                    FileKind::Other => return Err("it is not a file".into()),
                    _ => {}
                }
                // One byte more shows that the file is longer.
                let (bytes, sudo) = match read_all(&s, &path, max + 1).await {
                    Err(e) if root_file::is_denied(&e) => (root.read(&path, max + 1).await?, true),
                    r => (r?, false),
                };
                entry.name = sftp::file_name(&path);
                Ok(OpenedFile {
                    path,
                    bytes,
                    entry,
                    sudo,
                })
            },
            done,
        );
    }

    fn write_file(&self, path: String, bytes: Vec<u8>, cx: &mut App, done: FsDone<SavedFile>) {
        let root = self.as_root(cx);
        self.run(
            cx,
            move |s| async move {
                // Refused when the file is opened, before it is emptied.
                let sudo = match s.put(&path, &bytes).await {
                    Err(e) if root_file::is_denied(&e.0) => {
                        root.write(&path, &bytes).await?;
                        true
                    }
                    r => {
                        r.map_err(|e| e.0)?;
                        false
                    }
                };
                let entry = s.stat(&path).await.map_err(|e| e.0)?;
                Ok(SavedFile { entry, sudo })
            },
            done,
        );
    }

    fn close(&self, cx: &mut App) {
        let sftp = self.sftp.clone();
        cx.global::<Runtime>()
            .spawn(async move { sftp.close().await });
    }
}

/// Runs `command` over a server session. The server waits only a short
/// while for a command, so it starts detached on the host, writing its
/// stderr and exit status to a temporary folder that is then checked on.
async fn server_exec(on: &ServerExec, command: &str) -> Result<(Option<i64>, String), String> {
    let run = |command: String| async move {
        opnterm_sync::server_session_exec(&on.client, &on.shared, on.session, &command)
            .await
            .map_err(|e| e.user_message())
    };
    let out = run(opnterm_core::archive::background_start(command)).await?;
    let dir = out.stdout.trim().to_string();
    if out.status != Some(0) || !dir.starts_with('/') || dir.contains('\n') {
        return Err("The command could not be started on the host.".into());
    }
    let check = opnterm_core::archive::background_check(&dir);
    let started = std::time::Instant::now();
    let mut failed = 0;
    loop {
        tokio::time::sleep(POLL_EVERY).await;
        match run(check.clone()).await {
            Ok(out) => {
                failed = 0;
                if let Some(r) = opnterm_core::archive::read_background(&out.stdout) {
                    return r;
                }
            }
            Err(e) => {
                failed += 1;
                if failed >= POLL_TRIES {
                    return Err(e);
                }
            }
        }
        if started.elapsed() > EXEC_LIMIT {
            return Err(TOO_LONG.into());
        }
    }
}

/// One file to copy within a transfer: paths on both sides and its size.
struct Item {
    local: PathBuf,
    remote: String,
    size: u64,
}

async fn run_transfer(
    sftp: &Sftp,
    job: TransferJob,
    cancel: &AtomicBool,
    tx: async_channel::Sender<(u64, Option<u64>)>,
) -> Result<u64, String> {
    // Plan: the folders to create and the files to copy.
    let (dirs, items) = match (job.direction, job.folder) {
        (Direction::Download, false) => {
            let size = sftp
                .stat(&job.remote)
                .await
                .map_err(|e| e.0)?
                .size
                .unwrap_or(0);
            (
                Vec::new(),
                vec![Item {
                    local: job.local.clone(),
                    remote: job.remote.clone(),
                    size,
                }],
            )
        }
        (Direction::Upload, false) => {
            let size = std::fs::metadata(&job.local).map(|m| m.len()).unwrap_or(0);
            (
                Vec::new(),
                vec![Item {
                    local: job.local.clone(),
                    remote: job.remote.clone(),
                    size,
                }],
            )
        }
        (Direction::Download, true) => {
            let mut dirs = vec![(job.local.clone(), job.remote.clone())];
            let mut items = Vec::new();
            for (rel, size) in sftp.walk(&job.remote).await.map_err(|e| e.0)? {
                let pair = (job.local.join(&rel), format!("{}/{rel}", job.remote));
                match size {
                    None => dirs.push(pair),
                    Some(size) => items.push(Item {
                        local: pair.0,
                        remote: pair.1,
                        size,
                    }),
                }
            }
            (dirs, items)
        }
        (Direction::Upload, true) => {
            let mut dirs = vec![(job.local.clone(), job.remote.clone())];
            let mut items = Vec::new();
            walk_local(&job.local, &job.local, &job.remote, &mut dirs, &mut items)
                .map_err(|e| format!("Could not read {}: {e}", job.local.display()))?;
            (dirs, items)
        }
    };
    let total: u64 = items.iter().map(|i| i.size).sum();
    let _ = tx.try_send((0, Some(total)));

    for (local, remote) in &dirs {
        match job.direction {
            Direction::Download => std::fs::create_dir_all(local)
                .map_err(|e| format!("Could not create {}: {e}", local.display()))?,
            // An existing folder is fine (files in it are replaced).
            Direction::Upload => {
                if sftp.mkdir(remote).await.is_err()
                    && !matches!(sftp.stat(remote).await, Ok(e) if e.is_folder())
                {
                    return Err(format!("Could not create {remote}"));
                }
            }
        }
    }

    let before = AtomicU64::new(0);
    for item in &items {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let base = before.load(Ordering::Relaxed);
        let report = |n: u64| {
            let _ = tx.try_send((base + n, Some(total)));
        };
        let moved = match job.direction {
            Direction::Download => {
                sftp.download(&item.remote, &item.local, &report, cancel)
                    .await
            }
            Direction::Upload => {
                sftp.upload(&item.local, &item.remote, &report, cancel)
                    .await
            }
        }
        .map_err(|e| e.0)?;
        before.fetch_add(moved, Ordering::Relaxed);
    }
    let moved = before.load(Ordering::Relaxed);
    let _ = tx.try_send((moved, Some(total)));
    Ok(moved)
}

/// Collects the folders and files under the local folder `dir` (links are
/// skipped), mapping each to its place under `remote_root`.
fn walk_local(
    root: &Path,
    dir: &Path,
    remote_root: &str,
    dirs: &mut Vec<(PathBuf, String)>,
    items: &mut Vec<Item>,
) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let ft = e.file_type()?;
        let path = e.path();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let remote = format!("{remote_root}/{rel}");
        if ft.is_dir() {
            dirs.push((path.clone(), remote));
            walk_local(root, &path, remote_root, dirs, items)?;
        } else if ft.is_file() {
            let size = e.metadata()?.len();
            items.push(Item {
                local: path,
                remote,
                size,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_walk_maps_to_remote_paths() {
        let root = std::env::temp_dir().join(format!("opnterm-walk-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("top.txt"), b"12").unwrap();
        std::fs::write(root.join("a/b/deep.txt"), b"12345").unwrap();
        let (mut dirs, mut items) = (Vec::new(), Vec::new());
        walk_local(&root, &root, "/srv/x", &mut dirs, &mut items).unwrap();
        let mut remotes: Vec<_> = dirs.iter().map(|d| d.1.clone()).collect();
        remotes.sort();
        assert_eq!(remotes, ["/srv/x/a", "/srv/x/a/b"]);
        let mut files: Vec<_> = items.iter().map(|i| (i.remote.clone(), i.size)).collect();
        files.sort();
        assert_eq!(
            files,
            [
                ("/srv/x/a/b/deep.txt".to_string(), 5),
                ("/srv/x/top.txt".to_string(), 2)
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
