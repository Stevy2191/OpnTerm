// SPDX-License-Identifier: GPL-3.0-or-later
//! Writing a .zip a piece at a time, for downloading several files at once:
//! the files are copied as they are (stored, not compressed), so nothing has
//! to fit in memory and the host needs no archive tool.
//!
//! [`ZipStream`] returns the bytes that go around the files' own; the caller
//! writes both, in order. Sizes and checksums follow each file's bytes
//! (they aren't known before), and the wide (ZIP64) fields are used only
//! where the old ones are too small.

/// Bit 3: sizes follow the file. Bit 11: names are UTF-8.
const FLAGS: u16 = 0x0808;
const MAX32: u64 = u32::MAX as u64;
/// Expected sizes from here up get the wide fields: a little under the old
/// limit, for a file that is still growing.
const WIDE_FROM: u64 = MAX32 - (64 << 20);

struct Entry {
    name: String,
    folder: bool,
    offset: u64,
    size: u64,
    crc: u32,
    /// DOS time and date.
    time: (u16, u16),
    wide: bool,
}

/// An archive being written.
#[derive(Default)]
pub struct ZipStream {
    /// Bytes written so far.
    at: u64,
    entries: Vec<Entry>,
    crc: crc32fast::Hasher,
}

impl ZipStream {
    pub fn new() -> ZipStream {
        ZipStream::default()
    }

    /// A folder (`name` without its last `/`).
    pub fn folder(&mut self, name: &str, modified: Option<u64>) -> Vec<u8> {
        self.header(format!("{name}/"), true, false, modified)
    }

    /// Starts the file `name` (its path in the archive, with `/`). `size` is
    /// what it is expected to have.
    pub fn start_file(&mut self, name: &str, size: Option<u64>, modified: Option<u64>) -> Vec<u8> {
        self.crc = crc32fast::Hasher::new();
        let wide = size.is_some_and(|s| s >= WIDE_FROM);
        self.header(name.to_string(), false, wide, modified)
    }

    /// Counts the next bytes of the file started last.
    pub fn data(&mut self, bytes: &[u8]) {
        self.crc.update(bytes);
        self.at += bytes.len() as u64;
        if let Some(e) = self.entries.last_mut() {
            e.size += bytes.len() as u64;
        }
    }

    /// What follows the file's bytes. Fails for a file that grew past 4 GB
    /// while it was being read.
    pub fn end_file(&mut self) -> Result<Vec<u8>, String> {
        let crc = std::mem::take(&mut self.crc).finalize();
        let Some(e) = self.entries.last_mut() else {
            return Ok(Vec::new());
        };
        if !e.wide && e.size >= MAX32 {
            return Err(format!(
                "{} grew while it was downloading. Try again.",
                e.name
            ));
        }
        e.crc = crc;
        let mut out = Vec::with_capacity(24);
        out.extend(0x0807_4b50u32.to_le_bytes());
        out.extend(crc.to_le_bytes());
        for _ in 0..2 {
            if e.wide {
                out.extend(e.size.to_le_bytes());
            } else {
                out.extend((e.size as u32).to_le_bytes());
            }
        }
        self.at += out.len() as u64;
        Ok(out)
    }

    /// The list of contents that ends the archive.
    pub fn finish(self) -> Vec<u8> {
        let mut out = Vec::new();
        for e in &self.entries {
            e.central(&mut out);
        }
        let (start, len, count) = (self.at, out.len() as u64, self.entries.len() as u64);
        if start >= MAX32 || len >= MAX32 || count >= u64::from(u16::MAX) {
            let end64 = start + len;
            out.extend(0x0606_4b50u32.to_le_bytes());
            out.extend(44u64.to_le_bytes());
            out.extend(45u16.to_le_bytes());
            out.extend(45u16.to_le_bytes());
            out.extend([0; 8]); // This disk, and the one the list starts on.
            for v in [count, count, len, start] {
                out.extend(v.to_le_bytes());
            }
            out.extend(0x0706_4b50u32.to_le_bytes());
            out.extend([0; 4]);
            out.extend(end64.to_le_bytes());
            out.extend(1u32.to_le_bytes());
        }
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0; 4]);
        for _ in 0..2 {
            out.extend((count.min(u64::from(u16::MAX)) as u16).to_le_bytes());
        }
        out.extend((len.min(MAX32) as u32).to_le_bytes());
        out.extend((start.min(MAX32) as u32).to_le_bytes());
        out.extend([0; 2]);
        out
    }

    fn header(&mut self, name: String, folder: bool, wide: bool, modified: Option<u64>) -> Vec<u8> {
        let time = dos_time(modified);
        let mut out = Vec::with_capacity(50 + name.len());
        out.extend(0x0403_4b50u32.to_le_bytes());
        out.extend(needs(wide).to_le_bytes());
        // A folder has no bytes, so nothing follows it.
        let flags = if folder { FLAGS & !8 } else { FLAGS };
        out.extend(flags.to_le_bytes());
        out.extend([0; 2]); // Stored.
        out.extend(time.0.to_le_bytes());
        out.extend(time.1.to_le_bytes());
        out.extend([0; 4]);
        let size = if wide { u32::MAX } else { 0 };
        out.extend(size.to_le_bytes());
        out.extend(size.to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend((if wide { 20u16 } else { 0 }).to_le_bytes());
        out.extend(name.as_bytes());
        if wide {
            out.extend(1u16.to_le_bytes());
            out.extend(16u16.to_le_bytes());
            out.extend([0; 16]);
        }
        self.entries.push(Entry {
            name,
            folder,
            offset: self.at,
            size: 0,
            crc: 0,
            time,
            wide,
        });
        self.at += out.len() as u64;
        out
    }
}

impl Entry {
    fn central(&self, out: &mut Vec<u8>) {
        let mut extra = Vec::new();
        if self.wide {
            extra.extend(self.size.to_le_bytes());
            extra.extend(self.size.to_le_bytes());
        }
        let far = self.offset >= MAX32;
        if far {
            extra.extend(self.offset.to_le_bytes());
        }
        let extra_len = if extra.is_empty() { 0 } else { extra.len() + 4 };
        out.extend(0x0201_4b50u32.to_le_bytes());
        out.extend((0x0300 | needs(self.wide || far)).to_le_bytes()); // Made on Unix.
        out.extend(needs(self.wide || far).to_le_bytes());
        let flags = if self.folder { FLAGS & !8 } else { FLAGS };
        out.extend(flags.to_le_bytes());
        out.extend([0; 2]);
        out.extend(self.time.0.to_le_bytes());
        out.extend(self.time.1.to_le_bytes());
        out.extend(self.crc.to_le_bytes());
        let size = if self.wide {
            u32::MAX
        } else {
            self.size as u32
        };
        out.extend(size.to_le_bytes());
        out.extend(size.to_le_bytes());
        out.extend((self.name.len() as u16).to_le_bytes());
        out.extend((extra_len as u16).to_le_bytes());
        out.extend([0; 6]); // No comment, first disk, binary.
        let mode: u32 = if self.folder {
            (0o040755 << 16) | 0x10
        } else {
            0o100644 << 16
        };
        out.extend(mode.to_le_bytes());
        let offset = if far { u32::MAX } else { self.offset as u32 };
        out.extend(offset.to_le_bytes());
        out.extend(self.name.as_bytes());
        if !extra.is_empty() {
            out.extend(1u16.to_le_bytes());
            out.extend((extra.len() as u16).to_le_bytes());
            out.extend(extra);
        }
    }
}

/// The ZIP version a reader needs.
fn needs(wide: bool) -> u16 {
    if wide { 45 } else { 20 }
}

/// Seconds since 1970 as DOS time and date (UTC), which start in 1980.
fn dos_time(secs: Option<u64>) -> (u16, u16) {
    const FIRST: (u16, u16) = (0, (1 << 5) | 1);
    let Some(secs) = secs else { return FIRST };
    // Days since 0000-03-01, in 400-year cycles.
    let days = secs / 86_400 + 719_468;
    let (cycle, day) = (days / 146_097, days % 146_097);
    let y = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let in_year = day - (365 * y + y / 4 - y / 100);
    let m = (5 * in_year + 2) / 153;
    let d = in_year - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = cycle * 400 + y + u64::from(month <= 2);
    if !(1980..=2107).contains(&year) {
        return FIRST;
    }
    let s = secs % 86_400;
    let time = (s / 3_600) << 11 | (s / 60 % 60) << 5 | (s % 60 / 2);
    (time as u16, ((year - 1980) << 9 | month << 5 | d) as u16)
}
