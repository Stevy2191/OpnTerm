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
        let name = format!("{safe}-{}.log", now.format("%Y-%m-%d_%H%M%S"));
        let path = dir.join(name);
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
        })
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
                            self.buf.push(b);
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
