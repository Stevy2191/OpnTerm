// SPDX-License-Identifier: GPL-3.0-or-later
//! Plain-text session logging with ANSI escapes stripped.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Text,
    Esc,
    /// Escape sequence with intermediates (`ESC ( B`): ends on next byte.
    EscInter,
    Csi,
    Osc,
    OscEsc,
    /// DCS/SOS/PM/APC string, terminated by ST.
    Str,
    StrEsc,
}

/// Streaming writer that strips ANSI escape sequences (CSI, OSC, other ESC
/// sequences, even when split across `write` calls) and normalises line endings.
pub struct SessionLog {
    path: PathBuf,
    out: BufWriter<File>,
    state: State,
    /// Bytes of a partially received UTF-8 char are passed straight through.
    buf: Vec<u8>,
    /// Prefix each line with the local time it started.
    timestamps: bool,
    at_line_start: bool,
}

impl SessionLog {
    pub fn create(dir: &Path, host: &str, now: DateTime<Local>) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let safe: String = host
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\') || c == '\0' {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let path = dir.join(log_file_name(&safe, now));
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(&path)?;
        Ok(Self {
            path,
            out: BufWriter::new(file),
            state: State::Text,
            buf: Vec::new(),
            timestamps: false,
            at_line_start: true,
        })
    }

    /// Starts each line with `[2026-11-30 14:02:11] `.
    pub fn with_timestamps(mut self, on: bool) -> Self {
        self.timestamps = on;
        self
    }

    /// The text kept from one printable byte, with a timestamp before it
    /// when it starts a line.
    fn push_text(&mut self, b: u8) {
        if self.timestamps && self.at_line_start && b != b'\n' {
            let stamp = Local::now().format("[%Y-%m-%d %H:%M:%S] ").to_string();
            self.buf.extend_from_slice(stamp.as_bytes());
            self.at_line_start = false;
        }
        self.buf.push(b);
        if b == b'\n' {
            self.at_line_start = true;
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.buf.clear();
        for &b in bytes {
            self.state = match self.state {
                State::Text => match b {
                    0x1b => State::Esc,
                    _ => {
                        // "\r" is dropped, so "\r\n" becomes "\n".
                        if b == b'\n' || b == b'\t' || b >= 0x20 && b != 0x7f {
                            self.push_text(b);
                        }
                        State::Text
                    }
                },
                State::Esc => match b {
                    b'[' => State::Csi,
                    b']' => State::Osc,
                    b'P' | b'X' | b'^' | b'_' => State::Str,
                    0x20..=0x2f => State::EscInter,
                    0x1b => State::Esc,
                    _ => State::Text,
                },
                State::EscInter => match b {
                    0x20..=0x2f => State::EscInter,
                    _ => State::Text,
                },
                State::Csi => match b {
                    0x40..=0x7e => State::Text,
                    0x1b => State::Esc,
                    _ => State::Csi,
                },
                State::Osc => match b {
                    0x07 => State::Text,
                    0x1b => State::OscEsc,
                    _ => State::Osc,
                },
                State::OscEsc => match b {
                    b'\\' => State::Text,
                    0x1b => State::OscEsc,
                    _ => State::Osc,
                },
                State::Str => match b {
                    0x1b => State::StrEsc,
                    _ => State::Str,
                },
                State::StrEsc => match b {
                    b'\\' => State::Text,
                    0x1b => State::StrEsc,
                    _ => State::Str,
                },
            };
        }
        let _ = self.out.write_all(&self.buf);
        let _ = self.out.flush();
    }
}

/// `<host>-2026-11-30_140211.log`.
pub fn log_file_name(host: &str, now: DateTime<Local>) -> String {
    format!("{host}-{}.log", now.format("%Y-%m-%d_%H%M%S"))
}

/// Chunks of output queued for the log writer thread.
pub const LOG_QUEUE_CHUNKS: usize = 1024;

/// A [`SessionLog`] written on its own thread, so the UI thread never does
/// file I/O. The queue is bounded; when it is full, output is left out of
/// the log and a `[… N bytes not logged …]` line marks the gap.
pub struct LogWriter {
    path: PathBuf,
    tx: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LogWriter {
    pub fn spawn(log: SessionLog) -> io::Result<Self> {
        Self::with_capacity(log, LOG_QUEUE_CHUNKS)
    }

    pub fn with_capacity(mut log: SessionLog, capacity: usize) -> io::Result<Self> {
        use std::sync::atomic::Ordering;
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(capacity.max(1));
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let lost = dropped.clone();
        let path = log.path().to_path_buf();
        let thread = std::thread::Builder::new()
            .name("opnterm-log".into())
            .spawn(move || {
                while let Ok(chunk) = rx.recv() {
                    let n = lost.swap(0, Ordering::Relaxed);
                    if n > 0 {
                        log.write(
                            format!("\n[\u{2026} {n} bytes not logged \u{2026}]\n").as_bytes(),
                        );
                    }
                    log.write(&chunk);
                }
                let n = lost.swap(0, Ordering::Relaxed);
                if n > 0 {
                    log.write(format!("\n[\u{2026} {n} bytes not logged \u{2026}]\n").as_bytes());
                }
            })?;
        Ok(Self {
            path,
            tx: Some(tx),
            dropped,
            thread: Some(thread),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Queues `bytes`; never blocks.
    pub fn write(&self, bytes: &[u8]) {
        use std::sync::mpsc::TrySendError;
        if bytes.is_empty() {
            return;
        }
        if let Some(tx) = &self.tx
            && let Err(TrySendError::Full(b) | TrySendError::Disconnected(b)) =
                tx.try_send(bytes.to_vec())
        {
            self.dropped
                .fetch_add(b.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Stops accepting output and waits until everything queued is written.
    pub fn close(mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for LogWriter {
    /// Dropping does not wait: the thread drains the queue and exits.
    fn drop(&mut self) {
        self.tx = None;
    }
}
