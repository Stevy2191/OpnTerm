// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs a proxy command (see [`opnterm_core::proxy`]) and uses its input and
//! output as the connection. The command stops when the connection is
//! dropped. What it prints on its error output is kept (the end of it) to
//! explain a connection that fails.

use std::io;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// The most error output kept.
const STDERR_KEEP: usize = 2048;

/// Folders where command-line tools are often installed but that a Mac app
/// started from the Finder does not have in its `PATH`.
const EXTRA_PATH: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"];

/// A running proxy command, read and written like a socket.
pub struct ProxyStream {
    stdout: ChildStdout,
    stdin: ChildStdin,
    /// Killed when the stream is dropped.
    _child: Child,
}

/// The end of what the command printed on its error output.
#[derive(Clone)]
pub struct ProxyErrors {
    text: Arc<Mutex<Vec<u8>>>,
    /// Set once the error output has ended (the command closed it, usually
    /// by exiting).
    done: tokio::sync::watch::Receiver<bool>,
}

impl ProxyErrors {
    /// Waits until the error output has ended, at most `max`: a command that
    /// failed has usually printed why and exited by the time the connection
    /// over it fails, but its last words may still be on the way.
    pub async fn settle(&self, max: std::time::Duration) {
        let mut done = self.done.clone();
        let _ = tokio::time::timeout(max, done.wait_for(|d| *d)).await;
    }

    /// The last line or two, trimmed; empty when it printed nothing.
    pub fn tail(&self) -> String {
        let bytes = self.text.lock().map(|b| b.clone()).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let start = lines.len().saturating_sub(2);
        lines[start..].join(" ")
    }
}

/// `PATH` with the [`EXTRA_PATH`] folders it lacks added at the end.
fn search_path(current: Option<&str>) -> String {
    let mut parts: Vec<&str> = current
        .unwrap_or("")
        .split(':')
        .filter(|p| !p.is_empty())
        .collect();
    for extra in EXTRA_PATH {
        if !parts.contains(&extra) {
            parts.push(extra);
        }
    }
    parts.join(":")
}

/// Starts `command` (tokens already replaced) with `/bin/sh -c`.
pub fn spawn(command: &str) -> io::Result<(ProxyStream, ProxyErrors)> {
    let path = search_path(std::env::var("PATH").ok().as_deref());
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let (Some(stdin), Some(stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(io::Error::other(
            "the command's input and output are missing",
        ));
    };
    let (done_tx, done) = tokio::sync::watch::channel(false);
    let errors = ProxyErrors {
        text: Arc::default(),
        done,
    };
    let keep = errors.text.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 512];
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 {
                break;
            }
            if let Ok(mut k) = keep.lock() {
                k.extend_from_slice(&buf[..n]);
                let extra = k.len().saturating_sub(STDERR_KEEP);
                k.drain(..extra);
            }
        }
        let _ = done_tx.send(true);
    });
    Ok((
        ProxyStream {
            stdout,
            stdin,
            _child: child,
        },
        errors,
    ))
}

impl AsyncRead for ProxyStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl AsyncWrite for ProxyStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stdin).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdin).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdin).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn path_gets_the_usual_folders() {
        assert_eq!(
            search_path(Some("/usr/bin:/bin")),
            "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin"
        );
        assert_eq!(
            search_path(None),
            "/opt/homebrew/bin:/usr/local/bin:/usr/bin"
        );
    }

    #[tokio::test]
    async fn carries_data_both_ways() {
        let (mut s, _) = spawn("cat").unwrap();
        s.write_all(b"through the pipe").await.unwrap();
        let mut buf = [0u8; 16];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"through the pipe");
    }

    #[tokio::test]
    async fn keeps_the_end_of_the_error_output() {
        let (mut s, errors) = spawn("echo first >&2; echo 'no route to host' >&2; exit 1").unwrap();
        let mut rest = Vec::new();
        s.read_to_end(&mut rest).await.unwrap();
        // The error output is read by its own task.
        errors.settle(std::time::Duration::from_secs(5)).await;
        assert_eq!(errors.tail(), "first no route to host");
    }
}
