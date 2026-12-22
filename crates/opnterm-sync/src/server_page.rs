// SPDX-License-Identifier: GPL-3.0-or-later
//! The Server page (#117), as the desktop, the web page and the phone show
//! it: three summary cards (Running sessions, Kept hosts, Scheduled
//! snippets), one list under the chosen card, and the words they use.

use opnterm_proto::level2::{StoredList, TunnelList};
use opnterm_proto::server_sessions::{Kind, Running, RunningList};
use uuid::Uuid;

/// Which list shows under the cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ListChoice {
    #[default]
    Running,
    Kept,
    Scheduled,
}

impl ListChoice {
    pub const ALL: [ListChoice; 3] = [Self::Running, Self::Kept, Self::Scheduled];

    /// Kept between visits.
    pub fn key(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Kept => "kept",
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
            Self::Kept => "Kept hosts",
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

/// A row of the Kept hosts table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptRow {
    pub host: Uuid,
    /// The host's name in the vault, or its address.
    pub name: String,
    /// "10.0.0.5:22".
    pub address: String,
    pub ssh: bool,
    pub monitored: bool,
    /// No workspace here sets it to Kept any more: Forget deletes it.
    pub orphan: bool,
    pub tunnels: usize,
}

/// The Kept hosts rows: hosts no longer set to Kept here first, then by
/// name. `name_of` gives a host's name in the vault, `kept_here` whether a
/// workspace still sets it to Kept.
pub fn kept_rows(
    stored: &StoredList,
    tunnels: &TunnelList,
    name_of: impl Fn(Uuid) -> Option<String>,
    kept_here: impl Fn(Uuid) -> bool,
) -> Vec<KeptRow> {
    let mut rows: Vec<KeptRow> = stored
        .credentials
        .iter()
        .map(|c| {
            let address = format!("{}:{}", c.address, c.port);
            KeptRow {
                host: c.host,
                name: name_of(c.host).unwrap_or_else(|| address.clone()),
                address,
                ssh: c.protocol == opnterm_proto::server_sessions::Protocol::Ssh,
                monitored: c.metrics,
                orphan: !kept_here(c.host),
                tunnels: tunnels.tunnels.iter().filter(|t| t.host == c.host).count(),
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        (!a.orphan, a.name.to_lowercase()).cmp(&(!b.orphan, b.name.to_lowercase()))
    });
    rows
}

/// The rows whose name or address contains `q` (case ignored).
pub fn filter_kept(rows: &[KeptRow], q: &str) -> Vec<KeptRow> {
    let q = q.trim().to_lowercase();
    rows.iter()
        .filter(|r| q.is_empty() || r.name.to_lowercase().contains(&q) || r.address.contains(&q))
        .cloned()
        .collect()
}

/// The Kept card's lines: "7 monitored", and "2 no longer in a workspace"
/// (amber) when some are.
pub fn kept_card(rows: &[KeptRow]) -> (String, Option<String>) {
    let monitored = rows.iter().filter(|r| r.monitored).count();
    let orphans = rows.iter().filter(|r| r.orphan).count();
    (
        format!("{monitored} monitored"),
        (orphans > 0).then(|| format!("{orphans} no longer in a workspace")),
    )
}

/// A row's Status labels: "Monitored", "Not in a workspace" (amber).
pub fn kept_labels(r: &KeptRow) -> Vec<(&'static str, bool)> {
    let mut l = Vec::new();
    if r.orphan {
        l.push(("Not in a workspace", true));
    }
    if r.monitored {
        l.push(("Monitored", false));
    }
    if l.is_empty() {
        l.push(("Kept", false));
    }
    l
}

/// The Tunnels column: "None", "1", "3".
pub fn tunnels_text(n: usize) -> String {
    if n == 0 { "None".into() } else { n.to_string() }
}

pub const KEPT_EMPTY: &str = "No host is kept on the server. Set a host\u{2019}s Server sessions \
     to Kept (its editor, Advanced) to have its tunnels and scheduled snippets run with no \
     device on.";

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
    use opnterm_proto::level2::Stored;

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
    fn orphans_come_first_and_the_filter_matches_names_and_addresses() {
        let cred = |name: &str, metrics: bool| {
            let host = Uuid::new_v4();
            (
                host,
                name.to_string(),
                Stored {
                    host,
                    protocol: opnterm_proto::server_sessions::Protocol::Ssh,
                    address: format!("{name}.lan"),
                    port: 22,
                    metrics,
                    created: 0,
                    updated: 0,
                },
            )
        };
        let (a, an, ac) = cred("alpha", true);
        let (b, bn, bc) = cred("beta", false);
        let (c, cn, cc) = cred("gamma", true);
        let stored = StoredList {
            credentials: vec![ac, bc, cc],
        };
        let names = [(a, an), (b, bn), (c, cn)];
        let rows = kept_rows(
            &stored,
            &TunnelList {
                tunnels: vec![],
                published_ports: None,
            },
            |h| names.iter().find(|(i, _)| *i == h).map(|(_, n)| n.clone()),
            |h| h != c,
        );
        let order: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(order, ["gamma", "alpha", "beta"]);
        assert_eq!(
            kept_card(&rows),
            (
                "2 monitored".into(),
                Some("1 no longer in a workspace".into())
            )
        );
        assert_eq!(filter_kept(&rows, "ALP").len(), 1);
        assert_eq!(filter_kept(&rows, "beta.lan").len(), 1);
        assert_eq!(
            kept_labels(&rows[0]),
            [("Not in a workspace", true), ("Monitored", false)]
        );
        assert_eq!(tunnels_text(0), "None");
    }
}
