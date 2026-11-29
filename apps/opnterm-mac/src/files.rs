// SPDX-License-Identifier: GPL-3.0-or-later
//! The server side of a Files tab: SFTP operations run on the tokio runtime
//! and report back on the main thread.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gpui::{App, AsyncApp};
use opnterm_connect::Sftp;
use opnterm_core::files::FileEntry;
use opnterm_state::Direction;
use opnterm_ui::{FsDone, FsProgress, RemoteFs, TransferJob};

use crate::runtime::Runtime;

/// A signed-in SFTP session for one Files tab.
pub struct AppRemoteFs {
    pub sftp: Arc<Sftp>,
}

impl AppRemoteFs {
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
                if cx.update(|cx| progress(n, total, cx)).is_err() {
                    break;
                }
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

    fn close(&self, cx: &mut App) {
        let sftp = self.sftp.clone();
        cx.global::<Runtime>()
            .spawn(async move { sftp.close().await });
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
