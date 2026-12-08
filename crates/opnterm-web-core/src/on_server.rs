// SPDX-License-Identifier: GPL-3.0-or-later
//! What the web page shows of the server's sessions and kept hosts beside
//! each host (#76): the sidebar's markers and the host menu's Attach.

use std::collections::HashMap;

use opnterm_core::ids::HostId;
use opnterm_proto::level2::StoredList;
use opnterm_proto::server_sessions::{Kind, RunningList};

/// A host's marks in the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    /// A terminal or files session runs on the server for it.
    pub running: bool,
    /// The server keeps its credential (level 2).
    pub kept: bool,
}

impl Marks {
    /// The marker's tooltip, or `None` for no marker.
    pub fn title(self) -> Option<&'static str> {
        match (self.running, self.kept) {
            (false, false) => None,
            (true, false) => Some("A session runs on the server: open Server to attach"),
            (false, true) => Some("Kept on the server: the server keeps its credential"),
            (true, true) => {
                Some("A session runs on the server, and the server keeps its credential")
            }
        }
    }
}

/// Every host's marks, from the lists last fetched.
pub fn marks(running: Option<&RunningList>, kept: Option<&StoredList>) -> HashMap<HostId, Marks> {
    let mut out: HashMap<HostId, Marks> = HashMap::new();
    for r in running.map(|r| r.sessions.as_slice()).unwrap_or_default() {
        out.entry(HostId(r.host)).or_default().running = true;
    }
    for c in kept.map(|k| k.credentials.as_slice()).unwrap_or_default() {
        out.entry(HostId(c.host)).or_default().kept = true;
    }
    out
}

/// The newest terminal session running on the server for `host`, to
/// attach to from the host's menu.
pub fn running_terminal(list: Option<&RunningList>, host: HostId) -> Option<uuid::Uuid> {
    list?
        .sessions
        .iter()
        .filter(|r| r.host == host.0 && r.kind == Kind::Terminal)
        .max_by_key(|r| r.started)
        .map(|r| r.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::server_sessions::{Level, Protocol, Running};

    fn run(host: u128, kind: Kind, started: i64) -> Running {
        Running {
            id: uuid::Uuid::from_u128(started as u128),
            host: uuid::Uuid::from_u128(host),
            level: Level::PerSession,
            kind,
            protocol: Protocol::Ssh,
            address: "h".into(),
            port: 22,
            title: None,
            started,
            active: started,
            viewers: 0,
        }
    }

    fn list(sessions: Vec<Running>) -> RunningList {
        RunningList {
            sessions,
            max_per_user: 5,
            idle_secs: 86_400,
            idle_tmux_secs: 0,
        }
    }

    #[test]
    fn a_host_with_a_running_session_is_marked() {
        let l = list(vec![run(1, Kind::Terminal, 10)]);
        let m = marks(Some(&l), None);
        let kept = StoredList {
            credentials: vec![],
        };
        assert!(marks(None, Some(&kept)).is_empty());
        assert_eq!(
            m.get(&HostId(uuid::Uuid::from_u128(1))),
            Some(&Marks {
                running: true,
                kept: false
            })
        );
        assert!(!m.contains_key(&HostId(uuid::Uuid::from_u128(2))));
    }

    #[test]
    fn no_marks_means_no_marker() {
        assert_eq!(Marks::default().title(), None);
        assert!(
            Marks {
                running: true,
                kept: true
            }
            .title()
            .is_some()
        );
    }

    #[test]
    fn attach_picks_the_newest_terminal_of_the_host() {
        let l = list(vec![
            run(1, Kind::Terminal, 10),
            run(1, Kind::Terminal, 30),
            run(1, Kind::Files, 50),
            run(2, Kind::Terminal, 60),
        ]);
        let host = HostId(uuid::Uuid::from_u128(1));
        assert_eq!(
            running_terminal(Some(&l), host),
            Some(uuid::Uuid::from_u128(30))
        );
        assert_eq!(running_terminal(None, host), None);
    }
}
