// SPDX-License-Identifier: GPL-3.0-or-later
//! Command history per host (#105): what is recorded from a terminal, and
//! the list kept for each host.
//!
//! [`Recorder`] watches one terminal: the keys sent to the host and what
//! the host sends back. A line counts once Enter is pressed and the host
//! has echoed it (its first word shows in the host's output since typing
//! started), so nothing typed with echo off (a password prompt) is kept.
//! The terminal's own replies (cursor position, colours) are not typing. Lines edited with plain typing are taken as typed; after Tab,
//! arrows or other editing keys the line is read from the screen instead
//! (the prompt, read when typing started, is taken off its front).
//!
//! Not recorded: lines at a prompt that asks for a password, passphrase
//! or code; lines starting with a space (the shell's own "keep out of
//! history"); anything while a full-screen program (the alternate screen)
//! runs; lines longer than [`MAX_LEN`].
//!
//! [`CommandHistory`] keeps the lines per host, newest first: running a
//! command again moves it to the top, and at most [`MAX_PER_HOST`] are
//! kept. It lives in the device's vault and is never synced.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Commands kept per host; the oldest go first.
pub const MAX_PER_HOST: usize = 1000;
/// Longer lines (a big paste) are not kept.
pub const MAX_LEN: usize = 4096;
/// Lines waiting for their echo at once; older ones are dropped.
const MAX_WAITING: usize = 8;

/// What a terminal shows on the cursor's line, for [`Recorder::input`]:
/// the text before the cursor and the whole line (wrapped rows joined,
/// trailing spaces dropped).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CursorLine {
    pub before: String,
    pub whole: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Esc {
    #[default]
    None,
    /// After ESC.
    Start,
    /// In `ESC [ ...` until its final byte; the bytes so far.
    Csi,
    /// `ESC O x` (keys in application mode).
    Ss3,
    /// In `ESC ] ...` until BEL or `ESC \`.
    Osc,
    /// ESC inside an OSC (maybe its `ESC \` end).
    OscEnd,
}

/// Watches one terminal and says which lines become history.
#[derive(Clone, Debug, Default)]
pub struct Recorder {
    /// Typing has started on this line (a key since the last Enter).
    started: bool,
    /// The line as typed (plain typing only).
    typed: String,
    /// Keys the typed copy can't follow were used: read the screen.
    edited: bool,
    /// The screen before the cursor when typing started.
    prompt: String,
    /// What the host has shown since typing started (text only).
    seen: String,
    /// Lines that ended, oldest first, waiting for the host's echo to be
    /// kept, each with what the host has shown since its typing started.
    pending: std::collections::VecDeque<(String, String)>,
    key_esc: Esc,
    csi: String,
    out_esc: Esc,
}

impl Recorder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keys about to be sent to the host. `screen` reads the cursor's line
    /// (only called when needed); `alt`: a full-screen program is running.
    /// Returns a line to keep, when Enter ends one the host has already
    /// echoed.
    pub fn input(
        &mut self,
        bytes: &[u8],
        mut screen: impl FnMut() -> CursorLine,
        alt: bool,
    ) -> Option<String> {
        if alt {
            self.reset_line();
            self.key_esc = Esc::None;
            return None;
        }
        let mut kept = None;
        for ch in String::from_utf8_lossy(bytes).chars() {
            match self.key_esc {
                Esc::Start => {
                    self.key_esc = match ch {
                        '[' => {
                            self.csi.clear();
                            Esc::Csi
                        }
                        'O' => Esc::Ss3,
                        // OSC, DCS, APC: the terminal answering a query.
                        ']' | 'P' | '_' => Esc::Osc,
                        // Alt and a key.
                        _ => {
                            self.edited = true;
                            Esc::None
                        }
                    };
                    continue;
                }
                Esc::Csi => {
                    if ('\x40'..='\x7e').contains(&ch) {
                        self.key_esc = Esc::None;
                        // Bracketed paste's markers: the paste is typing.
                        let paste = ch == '~' && (self.csi == "200" || self.csi == "201");
                        // The terminal's replies: cursor position, device
                        // attributes and status, focus, window, modes.
                        let reply = matches!(ch, 'R' | 'c' | 'n' | 'I' | 'O' | 't' | 'y')
                            // SGR mouse reports.
                            || self.csi.starts_with('<');
                        if !paste && !reply {
                            self.start(&mut screen);
                            self.edited = true;
                        }
                    } else {
                        self.csi.push(ch);
                    }
                    continue;
                }
                Esc::Ss3 => {
                    self.key_esc = Esc::None;
                    self.start(&mut screen);
                    self.edited = true;
                    continue;
                }
                Esc::Osc => {
                    match ch {
                        '\x07' => self.key_esc = Esc::None,
                        '\x1b' => self.key_esc = Esc::OscEnd,
                        _ => {}
                    }
                    continue;
                }
                Esc::OscEnd => {
                    self.key_esc = if ch == '\\' { Esc::None } else { Esc::Osc };
                    continue;
                }
                Esc::None => {}
            }
            match ch {
                '\x1b' => self.key_esc = Esc::Start,
                '\r' | '\n' => {
                    if let Some(line) = self.enter(&mut screen) {
                        kept = Some(line);
                    }
                }
                // Ctrl-C, Ctrl-D: the line is dropped.
                '\x03' | '\x04' => self.reset_line(),
                '\x7f' | '\x08' => {
                    self.start(&mut screen);
                    self.typed.pop();
                }
                // Ctrl-U: everything before the cursor (all of it when
                // only typing was used).
                '\x15' => {
                    self.start(&mut screen);
                    self.typed.clear();
                }
                // Ctrl-W: the word before the cursor.
                '\x17' => {
                    self.start(&mut screen);
                    let t = self.typed.trim_end_matches(' ').len();
                    self.typed.truncate(t);
                    let w = self.typed.rfind(' ').map_or(0, |i| i + 1);
                    self.typed.truncate(w);
                }
                c if c.is_control() => {
                    self.start(&mut screen);
                    self.edited = true;
                }
                c => {
                    self.start(&mut screen);
                    self.typed.push(c);
                }
            }
        }
        kept
    }

    /// What the host sent. Returns a line to keep once its echo shows.
    pub fn output(&mut self, bytes: &[u8]) -> Option<String> {
        let mut kept = None;
        for &b in bytes {
            match self.out_esc {
                Esc::Start => {
                    self.out_esc = match b {
                        b'[' => Esc::Csi,
                        b']' => Esc::Osc,
                        _ => Esc::None,
                    };
                    continue;
                }
                Esc::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.out_esc = Esc::None;
                    }
                    continue;
                }
                Esc::Osc => {
                    match b {
                        0x07 => self.out_esc = Esc::None,
                        0x1b => self.out_esc = Esc::OscEnd,
                        _ => {}
                    }
                    continue;
                }
                Esc::OscEnd => {
                    self.out_esc = if b == b'\\' { Esc::None } else { Esc::Osc };
                    continue;
                }
                Esc::Ss3 | Esc::None => {}
            }
            match b {
                0x1b => self.out_esc = Esc::Start,
                // A new line before the oldest waiting line's echo: echo
                // was off for it.
                b'\n' => {
                    self.pending.pop_front();
                }
                b if b >= 0x20 && b != 0x7f => {
                    if let Some((line, seen)) = self.pending.front_mut() {
                        push_seen(seen, b);
                        if echoes(line, seen) {
                            kept = self.pending.pop_front().map(|(l, _)| l);
                        }
                    }
                    if self.started {
                        push_seen(&mut self.seen, b);
                    }
                }
                _ => {}
            }
        }
        kept
    }

    fn start(&mut self, screen: &mut impl FnMut() -> CursorLine) {
        if !self.started {
            self.started = true;
            self.seen.clear();
            self.prompt = screen().before;
        }
    }

    fn reset_line(&mut self) {
        self.started = false;
        self.typed.clear();
        self.edited = false;
        self.prompt.clear();
        self.seen.clear();
    }

    fn enter(&mut self, screen: &mut impl FnMut() -> CursorLine) -> Option<String> {
        if !self.started {
            return None;
        }
        let line = if self.edited {
            let whole = screen().whole;
            whole.strip_prefix(self.prompt.as_str()).map(str::to_string)
        } else {
            Some(self.typed.clone())
        };
        let keep = line.filter(|l| {
            !l.trim().is_empty()
                && !l.starts_with(' ')
                && l.len() <= MAX_LEN
                && !asks_for_secret(&self.prompt)
        });
        let seen = std::mem::take(&mut self.seen);
        self.reset_line();
        let line = keep?.trim_end().to_string();
        if echoes(&line, &seen) {
            Some(line)
        } else {
            if self.pending.len() >= MAX_WAITING {
                self.pending.pop_front();
            }
            self.pending.push_back((line, seen));
            None
        }
    }
}

/// Keeps a byte of the host's text output (bounded).
fn push_seen(seen: &mut String, b: u8) {
    if seen.len() < 2 * MAX_LEN {
        seen.push(char::from(b));
    }
}

/// Whether `seen` holds the echo of `line`: its first word (at most 8
/// characters), which is in the output when echo is on, and not when
/// something else was printed instead.
fn echoes(line: &str, seen: &str) -> bool {
    let first = line.trim_start().split(' ').next().unwrap_or("");
    let key: String = first.chars().take(8).collect();
    // Bytes, as `seen` holds them (non-ASCII as Latin-1 characters).
    let key: String = key.bytes().map(char::from).collect();
    !key.is_empty() && seen.contains(&key)
}

/// Whether a prompt asks for something secret.
fn asks_for_secret(prompt: &str) -> bool {
    let p = prompt.to_lowercase();
    [
        "password",
        "passphrase",
        "passcode",
        "pin:",
        "verification code",
        "one-time",
        "otp",
        "token:",
    ]
    .iter()
    .any(|w| p.contains(w))
}

/// One kept command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub command: String,
    /// Unix seconds it was last run.
    pub at: i64,
}

/// The commands kept on this device, per host id, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandHistory {
    #[serde(default)]
    pub hosts: BTreeMap<String, Vec<Entry>>,
}

impl CommandHistory {
    /// Keeps `command` for `host` at the top (moved there if it was kept
    /// already). Returns whether anything changed.
    pub fn add(&mut self, host: &str, command: &str, at: i64) -> bool {
        let command = command.trim_end();
        if command.trim().is_empty() || command.len() > MAX_LEN {
            return false;
        }
        let list = self.hosts.entry(host.to_string()).or_default();
        list.retain(|e| e.command != command);
        list.insert(
            0,
            Entry {
                command: command.to_string(),
                at,
            },
        );
        list.truncate(MAX_PER_HOST);
        true
    }

    /// `host`'s commands, newest first, those containing `query` (any
    /// case) when it isn't empty.
    pub fn list(&self, host: &str, query: &str) -> Vec<&Entry> {
        let q = query.trim().to_lowercase();
        self.hosts
            .get(host)
            .map(|l| {
                l.iter()
                    .filter(|e| q.is_empty() || e.command.to_lowercase().contains(&q))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Drops `commands` from `host`'s history.
    pub fn delete(&mut self, host: &str, commands: &[String]) {
        if let Some(l) = self.hosts.get_mut(host) {
            l.retain(|e| !commands.contains(&e.command));
            if l.is_empty() {
                self.hosts.remove(host);
            }
        }
    }

    /// Forgets `host`'s history.
    pub fn clear_host(&mut self, host: &str) {
        self.hosts.remove(host);
    }

    /// Forgets everything.
    pub fn clear(&mut self) {
        self.hosts.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }
}

/// The text of a snippet made from history lines: `commands` in the order
/// given, one per line (#105 "Add to snippets").
pub fn as_snippet(commands: &[String]) -> String {
    commands.join("\n")
}

/// A name for that snippet: its first command, shortened.
pub fn snippet_name(commands: &[String]) -> String {
    let first = commands.first().map(|c| c.trim()).unwrap_or("");
    let mut name: String = first.chars().take(40).collect();
    if first.chars().count() > 40 {
        name.push('…');
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> CursorLine {
        CursorLine {
            before: "me@box:~$ ".into(),
            whole: "me@box:~$".into(),
        }
    }

    /// Types `keys` with the host echoing each one back, then Enter.
    fn typed_with_echo(r: &mut Recorder, keys: &str) -> Option<String> {
        for k in keys.chars() {
            let mut b = [0; 4];
            let s = k.encode_utf8(&mut b);
            assert_eq!(r.input(s.as_bytes(), prompt, false), None);
            assert_eq!(r.output(s.as_bytes()), None);
        }
        r.input(b"\r", prompt, false)
    }

    #[test]
    fn a_typed_line_echoed_is_kept() {
        let mut r = Recorder::new();
        assert_eq!(typed_with_echo(&mut r, "ls -la"), Some("ls -la".into()));
        // The next line is its own.
        assert_eq!(typed_with_echo(&mut r, "pwd"), Some("pwd".into()));
    }

    #[test]
    fn echo_that_arrives_after_enter_still_counts() {
        let mut r = Recorder::new();
        // Typed fast: Enter goes before the host echoed anything.
        assert_eq!(r.input(b"uptime\r", prompt, false), None);
        assert_eq!(r.output(b"upt"), None);
        assert_eq!(r.output(b"ime\r\n 10:00 up"), Some("uptime".into()));
    }

    #[test]
    fn nothing_typed_with_echo_off_is_kept() {
        let mut r = Recorder::new();
        let secret = || CursorLine {
            before: "Enter code: ".into(),
            whole: "Enter code:".into(),
        };
        assert_eq!(r.input(b"hunter2", secret, false), None);
        assert_eq!(r.input(b"\r", secret, false), None);
        // The host answers with a new line, then a prompt: not the echo.
        assert_eq!(r.output(b"\r\n"), None);
        assert_eq!(r.output(b"me@box:~$ "), None);
    }

    #[test]
    fn other_output_is_not_taken_for_the_echo() {
        // `read -s x; echo got-it`: the secret is typed with echo off and
        // the host prints something else.
        let mut r = Recorder::new();
        let bare = || CursorLine::default();
        r.input(b"hidden-thing", bare, false);
        assert_eq!(r.input(b"\r", bare, false), None);
        assert_eq!(r.output(b"got-it\r\n"), None);
        assert_eq!(r.output(b"me@box:~$ "), None);
    }

    #[test]
    fn a_line_typed_while_another_waits_is_kept() {
        // The secret, then the next command typed before the host printed
        // anything: its echo comes after the first command's output.
        let mut r = Recorder::new();
        let bare = || CursorLine::default();
        r.input(b"hidden-thing\r", bare, false);
        r.input(b"uname -a\r", bare, false);
        assert_eq!(r.output(b"got-it\r\n"), None);
        assert_eq!(r.output(b"$ uname -a\r\nLinux"), Some("uname -a".into()));
    }

    #[test]
    fn mouse_reports_are_not_typing() {
        let mut r = Recorder::new();
        r.input(b"ls\x1b[<0;12;5M\x1b[<0;12;5m", prompt, false);
        r.output(b"ls");
        assert_eq!(r.input(b"\r", prompt, false), Some("ls".into()));
    }

    #[test]
    fn the_terminals_replies_are_not_typing() {
        let mut r = Recorder::new();
        // A cursor position report and an OSC colour answer mid-line.
        r.input(b"ech", prompt, false);
        r.input(b"\x1b[12;5R\x1b]11;rgb:0000/0000/0000\x1b\\", prompt, false);
        r.input(b"o hi", prompt, false);
        r.output(b"echo hi");
        assert_eq!(r.input(b"\r", prompt, false), Some("echo hi".into()));
    }

    #[test]
    fn non_ascii_lines_are_kept() {
        let mut r = Recorder::new();
        assert_eq!(
            typed_with_echo(&mut r, "echo héllo"),
            Some("echo héllo".into())
        );
    }

    #[test]
    fn a_password_prompt_is_never_kept_even_with_echo() {
        let mut r = Recorder::new();
        let pw = || CursorLine {
            before: "[sudo] password for me: ".into(),
            whole: String::new(),
        };
        r.input(b"x", pw, false);
        r.output(b"*");
        assert_eq!(r.input(b"\r", pw, false), None);
        assert_eq!(r.output(b"\r\nok"), None);
    }

    #[test]
    fn backspace_ctrl_u_and_ctrl_w_edit_the_typed_line() {
        let mut r = Recorder::new();
        r.output(b"x");
        assert_eq!(typed_with_echo(&mut r, "lss\x7f -l"), Some("ls -l".into()));
        assert_eq!(
            typed_with_echo(&mut r, "rm -rf /\x15echo hi"),
            Some("echo hi".into())
        );
        assert_eq!(
            typed_with_echo(&mut r, "git push origin\x17main"),
            Some("git push main".into())
        );
    }

    #[test]
    fn after_tab_or_arrows_the_screen_is_read() {
        let mut r = Recorder::new();
        let mut shown = "me@box:~$ ".to_string();
        let screen = |s: &str| {
            let s = s.to_string();
            move || CursorLine {
                before: s.clone(),
                whole: s.trim_end().to_string(),
            }
        };
        r.input(b"sys", screen(&shown), false);
        r.output(b"sys");
        r.input(b"\t", screen(&shown), false);
        // The shell echoes the completion, then the rest typed.
        r.output(b"temctl status nginx");
        shown.push_str("systemctl status nginx");
        assert_eq!(
            r.input(b"\r", screen(&shown), false),
            Some("systemctl status nginx".into())
        );
        // Up arrow recalls a line.
        let shown = "me@box:~$ df -h".to_string();
        r.input(b"\x1b[A", screen("me@box:~$ "), false);
        r.output(b"df -h");
        assert_eq!(r.input(b"\r", screen(&shown), false), Some("df -h".into()));
    }

    #[test]
    fn a_screen_line_without_the_prompt_is_not_guessed() {
        let mut r = Recorder::new();
        r.input(b"\x1b[A", prompt, false);
        r.output(b"x");
        let other = || CursorLine {
            before: String::new(),
            whole: "something else".into(),
        };
        assert_eq!(r.input(b"\r", other, false), None);
    }

    #[test]
    fn skipped_lines() {
        let mut r = Recorder::new();
        // A leading space keeps it out, as in the shell.
        assert_eq!(typed_with_echo(&mut r, " export TOKEN=x"), None);
        // Ctrl-C drops the line.
        r.input(b"rm -rf\x03", prompt, false);
        assert_eq!(r.input(b"\r", prompt, false), None);
        // An empty line.
        assert_eq!(r.input(b"\r", prompt, false), None);
        // A full-screen program.
        r.input(b":wq", prompt, true);
        assert_eq!(r.input(b"\r", prompt, true), None);
    }

    #[test]
    fn colours_in_the_output_are_not_an_echo() {
        let mut r = Recorder::new();
        r.input(b"secret\r", prompt, false);
        // Only escape sequences, then the new line: echo was off.
        assert_eq!(r.output(b"\x1b[0m\x1b]0;title\x07\r\n"), None);
        assert_eq!(r.output(b"prompt$ "), None);
    }

    #[test]
    fn bracketed_paste_is_typing() {
        let mut r = Recorder::new();
        assert_eq!(
            r.input(b"\x1b[200~echo pasted\x1b[201~", prompt, false),
            None
        );
        r.output(b"echo pasted");
        assert_eq!(r.input(b"\r", prompt, false), Some("echo pasted".into()));
    }

    #[test]
    fn history_merges_caps_and_searches() {
        let mut h = CommandHistory::default();
        assert!(h.add("a", "ls", 1));
        assert!(h.add("a", "df -h", 2));
        assert!(h.add("a", "ls", 3));
        assert!(!h.add("a", "   ", 4));
        let l: Vec<_> = h.list("a", "").iter().map(|e| e.command.clone()).collect();
        assert_eq!(l, ["ls", "df -h"]);
        assert_eq!(h.list("a", "DF").len(), 1);
        assert!(h.list("b", "").is_empty());
        for i in 0..MAX_PER_HOST + 5 {
            h.add("a", &format!("echo {i}"), i as i64);
        }
        assert_eq!(h.list("a", "").len(), MAX_PER_HOST);
        assert_eq!(
            h.list("a", "")[0].command,
            format!("echo {}", MAX_PER_HOST + 4)
        );
        h.delete("a", &["echo 1004".into()]);
        assert_eq!(h.list("a", "")[0].command, "echo 1003");
        h.clear_host("a");
        assert!(h.is_empty());
        let json = serde_json::to_string(&h).unwrap();
        assert_eq!(serde_json::from_str::<CommandHistory>(&json).unwrap(), h);
    }

    #[test]
    fn a_snippet_from_history() {
        let c = vec!["cd /srv".to_string(), "docker compose up -d".to_string()];
        assert_eq!(as_snippet(&c), "cd /srv\ndocker compose up -d");
        assert_eq!(snippet_name(&c), "cd /srv");
        let long = vec!["x".repeat(50)];
        assert_eq!(snippet_name(&long).chars().count(), 41);
    }
}
