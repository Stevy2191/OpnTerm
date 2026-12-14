// SPDX-License-Identifier: GPL-3.0-or-later
//! What a host's terminal tab does on its own (page 3, Terminal section),
//! as pure logic the desktop and the phone share: the reconnect backoff,
//! what a shell exit does, the startup snippet (once per tab) and the
//! command history gate.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::model::OnExit;
use crate::snippets;

/// The waits before each automatic reconnect try: 2, 4, 8, 16 and 32
/// seconds, then 60 seconds four more times; the iterator then ends and
/// the tab stops trying (the Reconnect button stays).
pub fn reconnect_delays() -> impl Iterator<Item = Duration> {
    [2u64, 4, 8, 16, 32, 60, 60, 60, 60, 60]
        .into_iter()
        .map(Duration::from_secs)
}

/// The wait before automatic try number `attempt` (0 is the first), or
/// `None` once the tries are used up.
pub fn reconnect_delay(attempt: u32) -> Option<Duration> {
    reconnect_delays().nth(attempt as usize)
}

/// Shown when a shell exited and the tab is kept.
pub const SESSION_ENDED_KEEP: &str = "Session ended. Press Enter to reconnect";

/// What happens to a tab whose shell exited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitOutcome {
    /// The tab goes away.
    Close,
    /// The tab stays with [`SESSION_ENDED_KEEP`]; Enter reconnects.
    Keep,
}

/// The tab's state after its shell exited, for "When the shell exits".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeepTab {
    kept: bool,
}

impl KeepTab {
    /// The shell exited (`error`: with a non-zero code, which always keeps
    /// the tab so the failure can be read).
    pub fn on_exit(&mut self, setting: OnExit, error: bool) -> ExitOutcome {
        if setting == OnExit::KeepTab || error {
            self.kept = true;
            ExitOutcome::Keep
        } else {
            self.kept = false;
            ExitOutcome::Close
        }
    }

    /// The line shown while the tab is kept.
    pub fn message(&self) -> Option<&'static str> {
        self.kept.then_some(SESSION_ENDED_KEEP)
    }

    /// Whether Enter reconnects now. It does once, then the tab is live.
    pub fn enter(&mut self) -> bool {
        std::mem::take(&mut self.kept)
    }
}

/// Sends the startup snippet once per tab: the first connection, not a
/// reconnect, and only after a prompt shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StartupOnce {
    sent: bool,
}

impl StartupOnce {
    /// `cursor_line` is the line the cursor is on. True exactly once: the
    /// first time it looks like a prompt (and a snippet is set).
    pub fn due(&mut self, has_snippet: bool, cursor_line: &str) -> bool {
        if self.sent || !has_snippet || !looks_like_prompt(cursor_line) {
            return false;
        }
        self.sent = true;
        true
    }

    /// Nothing more will be sent (the snippet was missing or unusable).
    pub fn give_up(&mut self) {
        self.sent = true;
    }
}

/// Follows what is typed to name the last command entered (for the `su`
/// prompt), where no history recorder runs (the phone).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineTracker {
    line: String,
    last: Option<String>,
}

impl LineTracker {
    /// Text typed or pasted: Enter ends a line, Backspace drops a letter.
    pub fn text(&mut self, text: &str) {
        for c in text.chars() {
            match c {
                '\r' | '\n' => self.enter(),
                '\u{7f}' | '\u{8}' => {
                    self.line.pop();
                }
                c if !c.is_control() => self.line.push(c),
                _ => {}
            }
        }
    }

    /// Enter was pressed.
    pub fn enter(&mut self) {
        let line = std::mem::take(&mut self.line);
        if !line.trim().is_empty() {
            self.last = Some(line.trim().to_string());
        }
    }

    /// Backspace was pressed.
    pub fn backspace(&mut self) {
        self.line.pop();
    }

    /// The last line entered.
    pub fn last(&self) -> Option<&str> {
        self.last.as_deref()
    }
}

/// Whether `line` (the cursor line) ends in a shell prompt character.
pub fn looks_like_prompt(line: &str) -> bool {
    let l = line.trim_end();
    !l.is_empty()
        && l.ends_with(['$', '#', '%', '>', '\u{276f}', '\u{3bb}'])
        && !l.to_lowercase().ends_with("password:")
}

/// The bytes of a startup snippet: `{HOST}`, `{HOSTNAME}` and
/// `{USER}` filled in, lines ending in Enter. `None` when it asks for
/// any other value (a snippet that needs input is not run on its own).
pub fn startup_bytes(body: &str, host: &str, address: &str, user: &str) -> Option<Vec<u8>> {
    let values = BTreeMap::from([
        ("HOST".to_string(), host.to_string()),
        ("HOSTNAME".to_string(), address.to_string()),
        ("USER".to_string(), user.to_string()),
    ]);
    let text = snippets::render(body, &values).ok()?;
    (!text.trim().is_empty()).then(|| snippets::to_wire(&text))
}

/// The bytes a quick action types: the command, then Enter.
pub fn quick_action_bytes(command: &str) -> Vec<u8> {
    snippets::to_wire(command.trim_end_matches(['\r', '\n']))
}

/// Whether a command typed in a terminal is kept in the host's history:
/// "Command history" (resolved for the host) and the app's own switch.
pub fn history_gate(host_setting: bool, app_keeps: bool) -> bool {
    host_setting && app_keeps
}

/// The lines to record from `lines` when `host_setting` is on, else none.
pub fn history_lines(host_setting: bool, lines: &[String]) -> Vec<&str> {
    if history_gate(host_setting, true) {
        lines.iter().map(String::as_str).collect()
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_backoff_sequence() {
        let secs: Vec<u64> = reconnect_delays().map(|d| d.as_secs()).collect();
        assert_eq!(secs, [2, 4, 8, 16, 32, 60, 60, 60, 60, 60]);
        assert_eq!(reconnect_delay(0), Some(Duration::from_secs(2)));
        assert_eq!(reconnect_delay(10), None);
    }

    #[test]
    fn keep_tab_enter_reconnects() {
        let mut t = KeepTab::default();
        assert_eq!(t.on_exit(OnExit::KeepTab, false), ExitOutcome::Keep);
        assert_eq!(t.message(), Some("Session ended. Press Enter to reconnect"));
        assert!(t.enter());
        assert!(!t.enter());
        assert_eq!(t.on_exit(OnExit::CloseTab, false), ExitOutcome::Close);
        assert!(!t.enter());
        // A failed exit is kept either way.
        assert_eq!(t.on_exit(OnExit::CloseTab, true), ExitOutcome::Keep);
    }

    #[test]
    fn startup_snippet_sent_once_after_prompt() {
        let mut s = StartupOnce::default();
        assert!(!s.due(true, "Last login: Mon"));
        assert!(!s.due(false, "alice@box:~$ "));
        assert!(s.due(true, "alice@box:~$ "));
        // Not again: a reconnect in the same tab shows a prompt too.
        assert!(!s.due(true, "alice@box:~$ "));
        assert_eq!(
            startup_bytes("echo {HOST}", "web1", "10.0.0.1", "alice"),
            Some(b"echo web1\r".to_vec())
        );
        assert_eq!(startup_bytes("echo {other}", "a", "b", "c"), None);
    }

    #[test]
    fn the_last_line_entered_is_tracked() {
        let mut t = LineTracker::default();
        t.text("su -x\u{7f}");
        assert_eq!(t.last(), None);
        t.text("\r");
        assert_eq!(t.last(), Some("su -"));
        t.text("ls");
        assert_eq!(t.last(), Some("su -"));
    }

    #[test]
    fn history_off_records_nothing() {
        let lines = vec!["ls".to_string(), "pwd".to_string()];
        assert!(history_lines(false, &lines).is_empty());
        assert_eq!(history_lines(true, &lines), ["ls", "pwd"]);
        assert!(!history_gate(true, false));
    }

    #[test]
    fn quick_actions_send_command_and_enter() {
        assert_eq!(quick_action_bytes("uptime"), b"uptime\r");
    }
}
