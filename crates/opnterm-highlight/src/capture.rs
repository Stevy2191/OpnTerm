// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving what a command prints (#17): send a snippet, read the output
//! until the device's prompt is back, and give it back clean.
//!
//! - The prompt is the line the terminal showed before sending
//!   (`core-1#`, `steve@box:~$`), so this works for every device, with or
//!   without a profile. The output is complete when that prompt is the last
//!   line again and nothing more has come for [`SETTLE_MS`]: a line that
//!   looks like the prompt in the middle of the output does not end it.
//! - Paging: with the profile's [`crate::Paging`], its off command is sent
//!   first (its output is dropped), and a pager prompt that still shows is
//!   answered with a space and erased.
//! - The bytes go through a small line interpreter: carriage returns,
//!   backspaces, tabs and erase-line are applied, other escape sequences
//!   are dropped, so the pager's erasing leaves nothing behind.
//! - The echoed command and the final prompt are removed, line endings
//!   become `\n`, and blank lines at the ends are trimmed.
//! - A snippet with several lines sends them one at a time, each after the
//!   prompt came back.
//!
//! Time is given in milliseconds by the caller (the app's clock, or the
//! browser's), which also calls [`Capture::tick`] now and then.

use crate::{Profile, Regex, compile};

/// How long nothing must arrive, with the prompt showing, to call the
/// output complete.
pub const SETTLE_MS: u64 = 400;
/// With nothing arriving for this long and no prompt, the capture stops
/// with what came.
pub const IDLE_LIMIT_MS: u64 = 15_000;
/// The most bytes read for one capture.
pub const MAX_CAPTURE_BYTES: usize = 16 << 20;
/// Lines longer than this are not taken for a pager prompt.
const MAX_PAGER_LINE: usize = 80;

/// What the caller does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Send these bytes to the terminal.
    Send(Vec<u8>),
    /// The capture is over.
    Done(Outcome),
}

/// The output, and how the capture ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub text: String,
    pub ending: Ending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The prompt came back: the output is complete.
    Prompt,
    /// Nothing came for [`IDLE_LIMIT_MS`] and the prompt did not come
    /// back: the output may be cut short.
    Quiet,
    /// Over [`MAX_CAPTURE_BYTES`]: cut short.
    TooLarge,
}

/// One command's capture in progress.
pub struct Capture {
    prompt: String,
    /// Still to send: the paging-off command (output dropped), then the
    /// snippet's lines.
    queue: Vec<(String, bool)>,
    /// The line being waited for, and whether its output is kept.
    current: Option<(String, bool)>,
    more: Option<Regex>,
    screen: Screen,
    /// Kept output, each line's echo removed.
    kept: Vec<String>,
    last_byte_ms: u64,
    bytes: usize,
    finished: bool,
    /// [`Capture::prompt_may_change`]: the start of the prompt that stays
    /// (the device's name).
    stem: Option<String>,
}

/// The part of a prompt that stays when the device's mode changes: up to
/// the first `(`, `:`, `#`, `>`, `$` or `%` (`core-1(config)#` and
/// `core-1>` give `core-1`; `steve@box:~$` gives `steve@box`).
pub fn prompt_stem(prompt: &str) -> &str {
    let p = prompt.trim_end();
    let end = p
        .char_indices()
        .skip(1)
        .find(|(_, c)| matches!(c, '(' | ':' | '#' | '>' | '$' | '%'))
        .map_or(p.len(), |(i, _)| i);
    p[..end].trim_end()
}

/// Whether `line` looks like a prompt with `stem`: it starts with it, ends
/// in a prompt character, and is short.
fn like_prompt(line: &str, stem: &str) -> bool {
    let l = line.trim_end();
    stem.chars().count() >= 2
        && l.starts_with(stem)
        && l.len() <= stem.len() + 64
        && l.ends_with(['#', '>', '$', '%', ']'])
}

/// Whether `line` is the prompt of the device that showed `prompt`, in
/// whatever mode it is now (`core-1>` and `core-1#`).
pub fn same_device_prompt(line: &str, prompt: &str) -> bool {
    line.trim_end() == prompt.trim_end() || like_prompt(line, prompt_stem(prompt))
}

impl Capture {
    /// A capture of `command` (one or more lines), sent at a terminal
    /// whose current line is `prompt`. `profile` gives the paging.
    pub fn new(prompt: &str, command: &str, profile: Option<&Profile>, now_ms: u64) -> Capture {
        let paging = profile.and_then(|p| p.paging.as_ref());
        let mut queue: Vec<(String, bool)> = Vec::new();
        if let Some(off) = paging.and_then(|p| p.off_command.as_deref()) {
            queue.push((off.trim().to_string(), false));
        }
        for line in command
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
        {
            queue.push((line.to_string(), true));
        }
        queue.reverse();
        Capture {
            prompt: prompt.trim_end().to_string(),
            queue,
            current: None,
            more: paging
                .and_then(|p| p.more_pattern.as_deref())
                .and_then(|m| compile(m).ok()),
            screen: Screen::default(),
            kept: Vec::new(),
            last_byte_ms: now_ms,
            bytes: 0,
            finished: false,
            stem: None,
        }
    }

    /// The prompt may change (`enable`, `configure terminal`, `cd`): a line
    /// that starts as the prompt did and ends in a prompt character also
    /// ends the output.
    pub fn prompt_may_change(mut self) -> Capture {
        let stem = prompt_stem(&self.prompt);
        self.stem = Some(stem.to_string());
        self
    }

    /// The line the terminal shows now (the prompt, once done).
    pub fn current_line(&self) -> String {
        self.screen.current_text()
    }

    /// The first bytes to send; `None` when there is nothing to send.
    pub fn start(&mut self, now_ms: u64) -> Option<Vec<u8>> {
        self.last_byte_ms = now_ms;
        self.next_line()
    }

    fn next_line(&mut self) -> Option<Vec<u8>> {
        let (line, keep) = self.queue.pop()?;
        let mut out = line.clone().into_bytes();
        out.push(b'\r');
        self.current = Some((line, keep));
        self.screen = Screen::default();
        Some(out)
    }

    /// Bytes the terminal received. Returns a pager's answer to send.
    pub fn feed(&mut self, bytes: &[u8], now_ms: u64) -> Option<Step> {
        if self.finished {
            return None;
        }
        self.last_byte_ms = now_ms;
        self.bytes += bytes.len();
        if self.bytes > MAX_CAPTURE_BYTES {
            return Some(self.finish(Ending::TooLarge));
        }
        self.screen.feed(bytes);
        let line = self.screen.current_text();
        if let Some(re) = &self.more
            && !line.is_empty()
            && line.chars().count() <= MAX_PAGER_LINE
            && re.is_match(&line)
        {
            self.screen.clear_line();
            return Some(Step::Send(b" ".to_vec()));
        }
        None
    }

    /// Whether the prompt is back as the last line.
    fn at_prompt(&self) -> bool {
        if self.prompt.is_empty() || self.screen.lines.is_empty() {
            return false;
        }
        let line = self.screen.current_text();
        line == self.prompt || self.stem.as_deref().is_some_and(|s| like_prompt(&line, s))
    }

    /// Called now and then: ends the capture, or sends the next line.
    pub fn tick(&mut self, now_ms: u64) -> Option<Step> {
        if self.finished {
            return None;
        }
        let quiet = now_ms.saturating_sub(self.last_byte_ms);
        if self.at_prompt() && quiet >= SETTLE_MS {
            self.take_output();
            return Some(match self.next_line() {
                Some(b) => {
                    self.last_byte_ms = now_ms;
                    Step::Send(b)
                }
                None => self.finish(Ending::Prompt),
            });
        }
        if quiet >= IDLE_LIMIT_MS {
            return Some(self.finish(Ending::Quiet));
        }
        None
    }

    /// Ends the capture now (the tab closed), with what came.
    pub fn stop(&mut self) -> Outcome {
        match self.finish(Ending::Quiet) {
            Step::Done(o) => o,
            Step::Send(_) => Outcome {
                text: String::new(),
                ending: Ending::Quiet,
            },
        }
    }

    /// The current line's output, without its echo, into `kept`.
    fn take_output(&mut self) {
        let Some((cmd, keep)) = self.current.take() else {
            return;
        };
        if !keep {
            return;
        }
        let mut lines = std::mem::take(&mut self.screen.lines);
        if lines
            .first()
            .is_some_and(|l| l.trim_end().ends_with(cmd.trim()))
        {
            lines.remove(0);
        }
        self.kept.extend(lines);
    }

    fn finish(&mut self, ending: Ending) -> Step {
        self.finished = true;
        if ending != Ending::Prompt {
            // What came of the last line, its last partial line included
            // (it is not the prompt).
            let partial = self.screen.current_text();
            if !partial.is_empty() {
                self.screen.lines.push(partial);
            }
            self.take_output();
        }
        let mut lines = std::mem::take(&mut self.kept);
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        let start = lines
            .iter()
            .position(|l| !l.trim().is_empty())
            .unwrap_or(lines.len());
        let mut text = lines[start..].join("\n");
        if !text.is_empty() {
            text.push('\n');
        }
        Step::Done(Outcome { text, ending })
    }
}

/// The lines a terminal shows, with carriage returns, backspaces and
/// erase-line applied and other escape sequences dropped: for finding a
/// device's prompt before a [`Capture`] (a script's session, #19).
#[derive(Default)]
pub struct Lines {
    screen: Screen,
}

const KEPT_LINES: usize = 200;

impl Lines {
    pub fn feed(&mut self, bytes: &[u8]) {
        self.screen.feed(bytes);
        let n = self.screen.lines.len();
        if n > KEPT_LINES {
            self.screen.lines.drain(..n - KEPT_LINES);
        }
    }

    /// The line being written (the prompt, once the device waits), its
    /// trailing spaces removed.
    pub fn current(&self) -> String {
        self.screen.current_text()
    }

    /// The finished lines (the last 200), then the current one.
    pub fn all(&self) -> Vec<String> {
        let mut v = self.screen.lines.clone();
        v.push(self.current());
        v
    }
}

/// A line interpreter: finished lines, and the line being written with
/// its cursor.
#[derive(Default)]
struct Screen {
    lines: Vec<String>,
    line: Vec<char>,
    col: usize,
    esc: Esc,
    /// A UTF-8 sequence cut between two reads.
    pending: Vec<u8>,
}

#[derive(Default, Clone, PartialEq, Eq)]
enum Esc {
    #[default]
    None,
    /// After ESC.
    Start,
    /// A CSI sequence, its parameters so far.
    Csi(String),
    /// An OSC (or other string) sequence, until BEL or ESC \.
    Osc,
    /// ESC inside an OSC string.
    OscEnd,
}

/// The longest line kept, in characters (a runaway line is cut).
const MAX_LINE: usize = 64 * 1024;

impl Screen {
    fn feed(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        let buf = std::mem::take(&mut self.pending);
        let mut rest: &[u8] = &buf;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    self.text(s);
                    break;
                }
                Err(e) => {
                    let (ok, bad) = rest.split_at(e.valid_up_to());
                    self.text(std::str::from_utf8(ok).unwrap_or_default());
                    match e.error_len() {
                        Some(n) => {
                            self.put('\u{fffd}');
                            rest = &bad[n..];
                        }
                        None => {
                            // Cut short: wait for the rest.
                            self.pending = bad.to_vec();
                            break;
                        }
                    }
                }
            }
        }
    }

    fn text(&mut self, s: &str) {
        for c in s.chars() {
            self.char(c);
        }
    }

    fn char(&mut self, c: char) {
        match std::mem::take(&mut self.esc) {
            Esc::None => {}
            Esc::Start => {
                self.esc = match c {
                    '[' => Esc::Csi(String::new()),
                    ']' | 'P' | '_' | '^' | 'X' => Esc::Osc,
                    _ => Esc::None,
                };
                return;
            }
            Esc::Csi(mut params) => {
                if ('\u{40}'..='\u{7e}').contains(&c) {
                    self.csi(&params, c);
                } else if params.len() < 32 {
                    params.push(c);
                    self.esc = Esc::Csi(params);
                } else {
                    self.esc = Esc::Csi(params);
                }
                return;
            }
            Esc::Osc => {
                self.esc = match c {
                    '\u{7}' => Esc::None,
                    '\u{1b}' => Esc::OscEnd,
                    _ => Esc::Osc,
                };
                return;
            }
            Esc::OscEnd => {
                self.esc = if c == '\\' { Esc::None } else { Esc::Osc };
                return;
            }
        }
        match c {
            '\u{1b}' => self.esc = Esc::Start,
            '\r' => self.col = 0,
            '\n' => self.newline(),
            '\u{8}' => self.col = self.col.saturating_sub(1),
            '\t' => {
                let to = (self.col / 8 + 1) * 8;
                while self.col < to {
                    self.put(' ');
                }
            }
            c if c.is_control() => {}
            c => self.put(c),
        }
    }

    fn csi(&mut self, params: &str, f: char) {
        let n = |d: usize| {
            params
                .trim_start_matches('?')
                .split(';')
                .next()
                .and_then(|p| p.parse::<usize>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(d)
        };
        match f {
            // Erase in line: to the end, to the start, or all of it.
            'K' => match params {
                "1" => {
                    for c in self.line.iter_mut().take(self.col + 1) {
                        *c = ' ';
                    }
                }
                "2" => self.line.clear(),
                _ => self.line.truncate(self.col),
            },
            'C' => self.col = (self.col + n(1)).min(MAX_LINE),
            'D' => self.col = self.col.saturating_sub(n(1)),
            'G' => self.col = (n(1) - 1).min(MAX_LINE),
            _ => {}
        }
    }

    fn put(&mut self, c: char) {
        if self.col >= MAX_LINE {
            return;
        }
        while self.line.len() < self.col {
            self.line.push(' ');
        }
        if self.col < self.line.len() {
            self.line[self.col] = c;
        } else {
            self.line.push(c);
        }
        self.col += 1;
    }

    fn newline(&mut self) {
        let text = self.current_text();
        self.lines.push(text);
        self.line.clear();
        self.col = 0;
    }

    fn current_text(&self) -> String {
        let s: String = self.line.iter().collect();
        s.trim_end().to_string()
    }

    fn clear_line(&mut self) {
        self.line.clear();
        self.col = 0;
    }
}
