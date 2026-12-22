// SPDX-License-Identifier: GPL-3.0-or-later
//! What the web page shows of the server's sessions beside each host
//! (#76): the host menu's Attach.

use opnterm_core::ids::HostId;
use opnterm_proto::server_sessions::{Kind, RunningList};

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
