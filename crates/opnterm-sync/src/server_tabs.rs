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

/// The limit banner (#116): a tab for a host that runs on the server, which
/// refused a new session because the account (or the server) runs as many
/// as allowed. Its heading, from the account's running sessions.
pub fn limit_title(list: &opnterm_proto::server_sessions::RunningList) -> String {
    let n = list.sessions.len();
    if n >= list.max_per_user as usize {
        format!(
            "You have {n} of {} sessions running on the server",
            list.max_per_user
        )
    } else {
        "The server runs as many sessions as it allows".into()
    }
}

/// The banner's line under the heading.
pub fn limit_body(host: &str) -> String {
    format!("End one to open {host} there, or connect from this device instead.")
}

/// The banner's line when the list can't be had.
pub const LIMIT_NO_LIST: &str =
    "You have as many sessions running on the server as it allows. End one on the Server page.";

/// The banner's button to connect without the server.
pub const CONNECT_HERE: &str = "Connect from this device";

/// A session's state in a list: "Detached", "1 device attached".
pub fn viewers_text(viewers: u32) -> String {
    match viewers {
        0 => "Detached".into(),
        1 => "1 device attached".into(),
        n => format!("{n} devices attached"),
    }
}

/// "End all detached (3)".
pub fn end_all_detached_label(n: usize) -> String {
    format!("End all detached ({n})")
}

/// The account's sessions nobody is attached to.
pub fn detached(
    list: &opnterm_proto::server_sessions::RunningList,
) -> Vec<&opnterm_proto::server_sessions::Running> {
    list.sessions.iter().filter(|r| r.viewers == 0).collect()
}

/// The line under "Running sessions": "4 of 20 running. A terminal nobody
/// attaches to for 8 h ends by itself (24 h with tmux)."
pub fn running_line(list: &opnterm_proto::server_sessions::RunningList) -> String {
    let h = |s: u64| s / 3600;
    let tmux = if list.idle_tmux_secs > 0 && list.idle_tmux_secs != list.idle_secs {
        format!(" ({} h with tmux)", h(list.idle_tmux_secs))
    } else {
        String::new()
    };
    format!(
        "{} of {} running. A terminal nobody attaches to for {} h ends by itself{tmux}.",
        list.sessions.len(),
        list.max_per_user,
        h(list.idle_secs)
    )
}

/// "4 of 20 running" (the Server button's count).
pub fn running_count(list: &opnterm_proto::server_sessions::RunningList) -> String {
    format!("{} of {} running", list.sessions.len(), list.max_per_user)
}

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
            idle_tmux_secs: 0,
        };
        assert_eq!(detached_for(&list, host).map(|r| r.started), Some(20));
        assert!(detached_for(&list, uuid::Uuid::new_v4()).is_none());
        let (title, _) = reattach_text("Media Server", "14:02");
        assert_eq!(title, "Media Server has a session running since 14:02");
    }

    #[test]
    fn the_limit_banner_says_whose_limit() {
        use opnterm_proto::server_sessions::RunningList;
        let mut list = RunningList {
            sessions: vec![],
            max_per_user: 0,
            idle_secs: 0,
            idle_tmux_secs: 0,
        };
        assert_eq!(
            limit_title(&list),
            "You have 0 of 0 sessions running on the server"
        );
        list.max_per_user = 20;
        assert_eq!(
            limit_title(&list),
            "The server runs as many sessions as it allows"
        );
        assert_eq!(viewers_text(0), "Detached");
        assert_eq!(viewers_text(2), "2 devices attached");
        assert_eq!(end_all_detached_label(3), "End all detached (3)");
        list.idle_secs = 8 * 3600;
        list.idle_tmux_secs = 24 * 3600;
        assert_eq!(
            running_line(&list),
            "0 of 20 running. A terminal nobody attaches to for 8 h ends by itself \
             (24 h with tmux)."
        );
        assert_eq!(running_count(&list), "0 of 20 running");
    }
}
