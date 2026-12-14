// SPDX-License-Identifier: GPL-3.0-or-later
//! What a host's terminal tab does on its own (page 3, Terminal section),
//! as pure logic the desktop and the phone share: the reconnect backoff,
//! what a shell exit does, the startup snippet (once per tab) and the
//! command history gate.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::model::OnExit;
use crate::session::CloseReason;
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

/// The tries of "Reconnect on its own" in one run of drops: each call of
/// [`AutoReconnect::next_try`] is one try with its wait, until the tries are
/// used up. A connection that comes back ([`AutoReconnect::connected`])
/// starts the count over; so does a reconnect the user asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoReconnect {
    used: u32,
}

impl AutoReconnect {
    /// The next try as `(its number from 1, the wait before it)`, or `None`
    /// when the tries are used up.
    pub fn next_try(&mut self) -> Option<(u32, Duration)> {
        let wait = reconnect_delay(self.used)?;
        self.used += 1;
        Some((self.used, wait))
    }

    /// Whether a run of tries is under way (the last connection failed).
    pub fn active(&self) -> bool {
        self.used > 0
    }

    /// The host answered: the next drop starts from the first try.
    pub fn connected(&mut self) {
        self.used = 0;
    }
}

/// Whether a session ended because the connection dropped (the network, a
/// keepalive that went unanswered): the case "When the connection drops"
/// applies to. A shell that exited, or a server that closed the session, is
/// not one.
pub fn connection_lost(reason: &CloseReason) -> bool {
    matches!(reason, CloseReason::Timeout | CloseReason::Error(_))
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
    /// The session ended for `reason`. Only a shell that exited cleanly
    /// (status 0) closes a tab set to "Close the tab"; a failure, a signal,
    /// a server that closed the session or a lost connection keeps the tab
    /// and its scrollback, so the cause can be read and Enter reconnects.
    pub fn on_exit(&mut self, setting: OnExit, reason: &CloseReason) -> ExitOutcome {
        if setting == OnExit::KeepTab || !matches!(reason, CloseReason::Exited(Some(0))) {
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
        let clean = CloseReason::Exited(Some(0));
        assert_eq!(t.on_exit(OnExit::KeepTab, &clean), ExitOutcome::Keep);
        assert_eq!(t.message(), Some("Session ended. Press Enter to reconnect"));
        assert!(t.enter());
        assert!(!t.enter());
        assert_eq!(t.on_exit(OnExit::CloseTab, &clean), ExitOutcome::Close);
        assert!(!t.enter());
    }

    #[test]
    fn only_a_clean_exit_closes_the_tab() {
        for (reason, closes) in [
            (CloseReason::Exited(Some(0)), true),
            (CloseReason::Exited(Some(1)), false),
            (CloseReason::Exited(Some(130)), false),
            // Killed by a signal: no exit status.
            (CloseReason::Exited(None), false),
            // The server closed the session without an exit status.
            (CloseReason::RemoteClosed, false),
            (CloseReason::Timeout, false),
            (CloseReason::Error("reset".into()), false),
        ] {
            let mut t = KeepTab::default();
            let want = if closes {
                ExitOutcome::Close
            } else {
                ExitOutcome::Keep
            };
            assert_eq!(t.on_exit(OnExit::CloseTab, &reason), want, "{reason:?}");
            // Keep the tab: nothing closes, whatever happened.
            assert_eq!(
                t.on_exit(OnExit::KeepTab, &reason),
                ExitOutcome::Keep,
                "{reason:?}"
            );
            assert!(t.message().is_some());
        }
    }

    #[test]
    fn only_timeouts_and_errors_are_lost_connections() {
        assert!(connection_lost(&CloseReason::Timeout));
        assert!(connection_lost(&CloseReason::Error("reset".into())));
        assert!(!connection_lost(&CloseReason::RemoteClosed));
        assert!(!connection_lost(&CloseReason::Exited(None)));
        assert!(!connection_lost(&CloseReason::Exited(Some(0))));
    }

    #[test]
    fn auto_reconnect_counts_tries_and_starts_over() {
        let mut a = AutoReconnect::default();
        assert!(!a.active());
        let mut waits = Vec::new();
        while let Some((n, w)) = a.next_try() {
            assert_eq!(n as usize, waits.len() + 1);
            waits.push(w.as_secs());
        }
        assert_eq!(waits, [2, 4, 8, 16, 32, 60, 60, 60, 60, 60]);
        assert!(a.active());
        assert_eq!(a.next_try(), None);
        a.connected();
        assert!(!a.active());
        assert_eq!(a.next_try(), Some((1, Duration::from_secs(2))));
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
