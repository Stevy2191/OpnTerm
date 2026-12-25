// SPDX-License-Identifier: GPL-3.0-or-later
//! The Server page (#117), as the desktop, the web page and the phone show
//! it: three summary cards (Running sessions, Tunnels, Scheduled
//! snippets), one list under the chosen card, and the words they use.

use opnterm_core::server_work::Place;
use opnterm_proto::level2::{Tunnel, TunnelList, TunnelState};
use opnterm_proto::server_sessions::{Kind, Running, RunningList};
use uuid::Uuid;

/// Which list shows under the cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListChoice {
    #[default]
    Running,
    Tunnels,
    Scheduled,
}

impl ListChoice {
    pub const ALL: [ListChoice; 3] = [Self::Running, Self::Tunnels, Self::Scheduled];

    /// Kept between visits.
    pub fn key(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Tunnels => "tunnels",
            Self::Scheduled => "scheduled",
        }
    }

    pub fn from_key(k: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|c| c.key() == k)
            .unwrap_or_default()
    }

    /// The card's title.
    pub fn title(self) -> &'static str {
        match self {
            Self::Running => "Running sessions",
            Self::Tunnels => "Tunnels",
            Self::Scheduled => "Scheduled snippets",
        }
    }
}

/// How full the account's sessions are: the bar's colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// Green.
    Room,
    /// Amber: one below the limit.
    Nearly,
    /// Red: at the limit.
    Full,
}

/// The fill of `n` sessions of `max` allowed.
pub fn fill(n: usize, max: u32) -> Fill {
    let max = max as usize;
    if n >= max {
        Fill::Full
    } else if max > 1 && n + 1 == max {
        Fill::Nearly
    } else {
        Fill::Room
    }
}

/// The bar's share, 0 to 1.
pub fn fill_share(n: usize, max: u32) -> f32 {
    if max == 0 {
        1.0
    } else {
        (n as f32 / max as f32).min(1.0)
    }
}

/// "4 of 5 allowed".
pub fn allowed_text(list: &RunningList) -> String {
    format!("{} of {} allowed", list.sessions.len(), list.max_per_user)
}

/// The Running list's header line: "A session nobody attaches to ends by
/// itself after 8 h (24 h with tmux)."
pub fn idle_line(list: &RunningList) -> String {
    let h = |s: u64| s / 3600;
    let tmux = if list.idle_tmux_secs > 0 && list.idle_tmux_secs != list.idle_secs {
        format!(" ({} h with tmux)", h(list.idle_tmux_secs))
    } else {
        String::new()
    };
    format!(
        "A session nobody attaches to ends by itself after {} h{tmux}.",
        h(list.idle_secs)
    )
}

pub const RUNNING_EMPTY: &str =
    "No sessions running. Terminals you open on server hosts show up here.";

/// The Where column: the terminal's title as the host set it (often
/// "user@host: ~/path"), else what it is.
pub fn where_text(r: &Running) -> String {
    match (r.kind, &r.title) {
        (Kind::Files, _) => "Files".into(),
        (_, Some(t)) if !t.trim().is_empty() => t.trim().to_string(),
        _ => "Terminal".into(),
    }
}

/// The sessions nobody is attached to.
pub fn detached_ids(list: &RunningList) -> Vec<Uuid> {
    list.sessions
        .iter()
        .filter(|r| r.viewers == 0)
        .map(|r| r.id)
        .collect()
}

/// "Ended 3 detached sessions".
pub fn ended_detached_text(n: usize) -> String {
    match n {
        1 => "Ended 1 detached session".into(),
        n => format!("Ended {n} detached sessions"),
    }
}

/// A row of the Tunnels table: a host the server can run tunnels to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelRow {
    pub host: Uuid,
    pub name: String,
    /// "10.0.0.5:22".
    pub address: String,
    pub tunnels: usize,
    /// How many of them failed.
    pub failed: usize,
    /// The host is gone, or the server can't sign in to it by itself any
    /// more: its tunnels can only be removed.
    pub orphan: bool,
    /// Whether the person may change them.
    pub can_edit: bool,
}

/// The Tunnels rows: the hosts that have some first, then every other SSH
/// host the server can sign in to (`places`) and the person may add one to,
/// each by name. `name_of` gives
/// the name of a host the server can't sign in to.
pub fn tunnel_rows(
    places: &[Place],
    tunnels: &TunnelList,
    name_of: impl Fn(Uuid) -> Option<String>,
) -> Vec<TunnelRow> {
    let count = |h: Uuid| {
        let of = || tunnels.tunnels.iter().filter(move |t| t.host == h);
        let failed = |t: &&Tunnel| t.state == TunnelState::Failed;
        (of().count(), of().filter(failed).count())
    };
    let mut rows: Vec<TunnelRow> = places
        .iter()
        .map(|p| {
            let (n, failed) = count(p.host.0);
            TunnelRow {
                host: p.host.0,
                name: p.name.clone(),
                address: p.address.clone(),
                tunnels: n,
                failed,
                orphan: false,
                can_edit: p.can_edit,
            }
        })
        .filter(|r| r.can_edit || r.tunnels > 0)
        .collect();
    for t in &tunnels.tunnels {
        if rows.iter().all(|r| r.host != t.host) {
            let (n, failed) = count(t.host);
            rows.push(TunnelRow {
                host: t.host,
                name: name_of(t.host).unwrap_or_else(|| NO_HOST.into()),
                address: String::new(),
                tunnels: n,
                failed,
                orphan: true,
                can_edit: true,
            });
        }
    }
    rows.sort_by_key(|r| (r.tunnels == 0, r.name.to_lowercase()));
    rows
}

/// The rows whose name or address contains `q` (case ignored).
pub fn filter_tunnels(rows: &[TunnelRow], q: &str) -> Vec<TunnelRow> {
    let q = q.trim().to_lowercase();
    rows.iter()
        .filter(|r| {
            q.is_empty()
                || r.name.to_lowercase().contains(&q)
                || r.address.to_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

/// The Tunnels card's lines: "on 2 hosts", and "1 failed" (amber) when some
/// did.
pub fn tunnels_card(tunnels: &TunnelList) -> (String, Option<String>) {
    let hosts: std::collections::HashSet<Uuid> = tunnels.tunnels.iter().map(|t| t.host).collect();
    let failed = tunnels
        .tunnels
        .iter()
        .filter(|t| t.state == TunnelState::Failed)
        .count();
    (
        match hosts.len() {
            0 => "None yet".into(),
            1 => "on 1 host".into(),
            n => format!("on {n} hosts"),
        },
        (failed > 0).then(|| format!("{failed} failed")),
    )
}

/// A row's Status label, amber or not; `None` with nothing to say.
pub fn tunnel_label(r: &TunnelRow) -> Option<(&'static str, bool)> {
    if r.orphan {
        Some(("Can\u{2019}t run", true))
    } else if r.failed > 0 {
        Some(("Failed", true))
    } else {
        (r.tunnels > 0).then_some(("On", false))
    }
}

/// The Tunnels column: "None", "1", "3".
pub fn tunnels_text(n: usize) -> String {
    if n == 0 { "None".into() } else { n.to_string() }
}

/// Above the Tunnels table.
pub const TUNNELS_NOTE: &str = "The server listens on a port of its own and passes each connection \
     on to host:port as the SSH host sees it, with no device on.";
pub const TUNNELS_EMPTY: &str = "Add an SSH host with its login: then the server can run tunnels \
     through it.";

pub const SCHEDULED_EMPTY_TITLE: &str = "No scheduled snippets";
pub const SCHEDULED_EMPTY_BODY: &str =
    "Run a snippet on an SSH host on a schedule, even with every device off.";
/// In place of New scheduled snippet, with nothing to choose.
pub const SCHEDULED_NEEDS: &str = "Add a snippet, and an SSH host with its login: then the server \
     can run the snippet on it.";
/// A scheduled snippet's host that is not here any more.
pub const NO_HOST: &str = "a deleted host";

/// The Scheduled card's line: "2 on".
pub fn scheduled_card(enabled: usize, total: usize) -> String {
    if total == 0 {
        "None yet".into()
    } else {
        format!("{enabled} on")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::HostId;

    #[test]
    fn the_bar_turns_amber_then_red() {
        assert_eq!(fill(3, 5), Fill::Room);
        assert_eq!(fill(4, 5), Fill::Nearly);
        assert_eq!(fill(5, 5), Fill::Full);
        assert_eq!(fill(0, 1), Fill::Room);
        assert_eq!(fill(1, 1), Fill::Full);
        assert_eq!(fill_share(2, 4), 0.5);
        assert_eq!(fill_share(9, 4), 1.0);
    }

    #[test]
    fn the_chosen_list_is_kept_by_key() {
        for c in ListChoice::ALL {
            assert_eq!(ListChoice::from_key(c.key()), c);
        }
        assert_eq!(ListChoice::from_key("?"), ListChoice::Running);
    }

    #[test]
    fn hosts_with_tunnels_come_first_and_gone_ones_stay_removable() {
        let place = |name: &str| Place {
            host: HostId::new(),
            name: name.into(),
            address: format!("{name}.lan:22"),
            can_edit: true,
            snippets: vec![],
        };
        let (alpha, beta, gamma) = (place("alpha"), place("Beta"), place("gamma"));
        // As a User of a shared workspace: only what runs there shows.
        let read_only = Place {
            can_edit: false,
            ..place("theirs")
        };
        let (gone, no_login) = (Uuid::new_v4(), Uuid::new_v4());
        let tunnel = |host: Uuid, state: TunnelState| Tunnel {
            id: Uuid::new_v4(),
            host,
            to_host: "localhost".into(),
            to_port: 80,
            port: 20001,
            published: false,
            state,
            error: None,
            connections: 0,
            email: None,
        };
        let list = TunnelList {
            tunnels: vec![
                tunnel(gamma.host.0, TunnelState::Listening),
                tunnel(gamma.host.0, TunnelState::Failed),
                tunnel(gone, TunnelState::Failed),
                tunnel(no_login, TunnelState::Listening),
            ],
            published_ports: None,
        };
        let rows = tunnel_rows(&[beta, alpha, gamma, read_only], &list, |h| {
            (h == no_login).then(|| "nas".to_string())
        });
        let seen: Vec<_> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.tunnels, tunnel_label(r)))
            .collect();
        let gone = Some(("Can\u{2019}t run", true));
        assert_eq!(
            seen,
            [
                (NO_HOST, 1, gone),
                ("gamma", 2, Some(("Failed", true))),
                ("nas", 1, gone),
                ("alpha", 0, None),
                ("Beta", 0, None),
            ]
        );
        assert_eq!(
            tunnels_card(&list),
            ("on 3 hosts".into(), Some("2 failed".into()))
        );
        assert_eq!(filter_tunnels(&rows, "ALP").len(), 1);
        assert_eq!(filter_tunnels(&rows, "beta.lan").len(), 1);
        assert_eq!(filter_tunnels(&rows, " ").len(), 5);
        assert_eq!(tunnels_text(0), "None");
        let none = TunnelList {
            tunnels: vec![],
            published_ports: None,
        };
        assert_eq!(tunnels_card(&none), ("None yet".into(), None));
    }
}
