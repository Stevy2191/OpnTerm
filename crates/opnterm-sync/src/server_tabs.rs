// SPDX-License-Identifier: GPL-3.0-or-later
//! What the apps and the web page do with a session on the server when its
//! tab closes (#116), shared so the three behave the same.
//!
//! Settings > Terminal > "When I close a server tab" ([`CloseServerTab`])
//! says whether closing a tab that runs on the server ends its session
//! there, keeps it running to attach to again, or asks. Quitting the app
//! follows the same setting. A session that runs tmux keeps running even
//! when the setting ends sessions, and the app says so ([`OnClose::KeepTmux`]):
//! tmux is there to outlive the tab. (Sessions never carry port forwards:
//! a host with forwards always connects from the device.)

/// Settings > Terminal > "When I close a server tab".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseServerTab {
    /// End the session on the server (the default).
    #[default]
    End,
    /// Keep it running, to attach to again.
    Keep,
    /// Ask each time (with "Don't ask again").
    Ask,
}

impl CloseServerTab {
    /// In the order Settings lists them.
    pub const ALL: [CloseServerTab; 3] = [
        CloseServerTab::End,
        CloseServerTab::Keep,
        CloseServerTab::Ask,
    ];

    /// The value saved in settings.
    pub fn key(self) -> &'static str {
        match self {
            CloseServerTab::End => "end",
            CloseServerTab::Keep => "keep",
            CloseServerTab::Ask => "ask",
        }
    }

    /// A saved value; an unknown one gives the default.
    pub fn from_key(s: &str) -> CloseServerTab {
        match s {
            "keep" => CloseServerTab::Keep,
            "ask" => CloseServerTab::Ask,
            _ => CloseServerTab::End,
        }
    }

    /// The choice's name in Settings.
    pub fn label(self) -> &'static str {
        match self {
            CloseServerTab::End => "End the session",
            CloseServerTab::Keep => "Keep it running",
            CloseServerTab::Ask => "Ask each time",
        }
    }
}

/// The title of the setting, the same everywhere.
pub const CLOSE_SETTING_TITLE: &str = "When I close a server tab";

/// What to do with a closed tab's session on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnClose {
    End,
    Keep,
    /// Keep it, though the setting ends sessions: it runs tmux. Say so
    /// ([`kept_tmux_text`]), offering to end it.
    KeepTmux,
    /// Ask ([`ask_text`]).
    Ask,
}

/// What closing a tab does with its session. `tmux`: the tab was opened
/// with Start in tmux.
pub fn on_close(setting: CloseServerTab, tmux: bool) -> OnClose {
    match setting {
        CloseServerTab::End if tmux => OnClose::KeepTmux,
        CloseServerTab::End => OnClose::End,
        CloseServerTab::Keep => OnClose::Keep,
        CloseServerTab::Ask => OnClose::Ask,
    }
}

/// The question asked when the setting is Ask: a heading and a line.
pub fn ask_text(host: &str) -> (String, String) {
    (
        format!("End the session of {host} on the server?"),
        "Ending it stops what runs in it. Kept running, it can be attached to again, and \
         it counts toward your sessions on the server."
            .into(),
    )
}

/// Said when a tab whose session runs tmux closed and the session kept
/// running though the setting ends sessions.
pub fn kept_tmux_text(host: &str) -> String {
    format!("{host} keeps running on the server: it runs tmux.")
}

/// The question asked when quitting with Ask each time: `n` open tabs
/// run on the server (not counting those that run tmux, which keep running).
pub fn quit_ask_text(n: usize) -> String {
    if n == 1 {
        "1 open tab runs on the server. End its session, or keep it running to attach to \
         again? (Tabs that run tmux keep running.)"
            .into()
    } else {
        format!(
            "{n} open tabs run on the server. End their sessions, or keep them running to \
             attach to again? (Tabs that run tmux keep running.)"
        )
    }
}

/// The account's detached terminal on the server for `host` (nobody
/// attached), to offer attaching to it instead of starting another one
/// (#116): the newest such session.
pub fn detached_for(
    list: &opnterm_proto::server_sessions::RunningList,
    host: uuid::Uuid,
) -> Option<&opnterm_proto::server_sessions::Running> {
    use opnterm_proto::server_sessions::Kind;
    list.sessions
        .iter()
        .filter(|r| r.host == host && r.kind == Kind::Terminal && r.viewers == 0)
        .max_by_key(|r| (r.started, r.id))
}

/// The offer to attach: a heading and a line. `since`: when it started,
/// as the device shows times ("14:02").
pub fn reattach_text(host: &str, since: &str) -> (String, String) {
    (
        format!("{host} has a session running since {since}"),
        "Nobody is attached to it. Attach to it, or start a new one?".into(),
    )
}

/// The offer's buttons: attach, start a new one.
pub const REATTACH: &str = "Attach";
pub const START_NEW: &str = "Start a new one";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_unknown_is_end() {
        for c in CloseServerTab::ALL {
            assert_eq!(CloseServerTab::from_key(c.key()), c);
        }
        assert_eq!(CloseServerTab::from_key("later"), CloseServerTab::End);
        assert_eq!(CloseServerTab::default(), CloseServerTab::End);
    }

    #[test]
    fn tmux_keeps_running_when_the_setting_ends() {
        assert_eq!(on_close(CloseServerTab::End, false), OnClose::End);
        assert_eq!(on_close(CloseServerTab::End, true), OnClose::KeepTmux);
        assert_eq!(on_close(CloseServerTab::Keep, true), OnClose::Keep);
        assert_eq!(on_close(CloseServerTab::Ask, true), OnClose::Ask);
        assert_eq!(on_close(CloseServerTab::Ask, false), OnClose::Ask);
    }

    #[test]
    fn quit_question() {
        assert!(quit_ask_text(1).starts_with("1 open tab runs"));
        assert!(quit_ask_text(3).starts_with("3 open tabs run"));
    }

    #[test]
    fn the_newest_detached_terminal_of_the_host_is_offered() {
        use opnterm_proto::server_sessions::{Kind, Level, Protocol, Running, RunningList};
        let host = uuid::Uuid::new_v4();
        let r = |host, kind, viewers, started| Running {
            id: uuid::Uuid::new_v4(),
            host,
            level: Level::PerSession,
            kind,
            protocol: Protocol::Ssh,
            address: "h".into(),
            port: 22,
            started,
            active: started,
            viewers,
            title: None,
        };
        let list = RunningList {
            sessions: vec![
                r(host, Kind::Terminal, 0, 10),
                r(host, Kind::Terminal, 0, 20),
                r(host, Kind::Terminal, 1, 30),
                r(host, Kind::Files, 0, 40),
                r(uuid::Uuid::new_v4(), Kind::Terminal, 0, 50),
            ],
            max_per_user: 5,
            idle_secs: 3600,
        };
        assert_eq!(detached_for(&list, host).map(|r| r.started), Some(20));
        assert!(detached_for(&list, uuid::Uuid::new_v4()).is_none());
        let (title, _) = reattach_text("Media Server", "14:02");
        assert_eq!(title, "Media Server has a session running since 14:02");
    }
}
