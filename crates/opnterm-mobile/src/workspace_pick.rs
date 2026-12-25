// SPDX-License-Identifier: GPL-3.0-or-later
//! The workspace switcher on Hosts and Snippets (#99): which workspaces it
//! offers, grouped by where they live, and which one is shown.

use opnterm_state::sidebar::server_host;

use crate::server::{ServerInfo, WorkspaceInfo};

/// A heading in the switcher and the workspaces under it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WorkspaceGroupInfo {
    /// "This phone", or the server's name.
    pub title: String,
    pub workspaces: Vec<WorkspaceInfo>,
}

/// The switcher's list for what `scope` shows ("all", "local" or a linked
/// server's id, as on Home): this phone's own workspaces first, then each
/// server's in the order the servers are listed. A server's group is
/// titled with its host name, and with the account too when two linked
/// servers share a host. Empty groups are left out.
#[uniffi::export]
pub fn workspace_groups(
    workspaces: Vec<WorkspaceInfo>,
    servers: Vec<ServerInfo>,
    scope: String,
) -> Vec<WorkspaceGroupInfo> {
    let owner = |w: &WorkspaceInfo| {
        servers
            .iter()
            .find(|s| s.workspaces.iter().any(|x| x.id == w.id))
    };
    // A server that was removed: everything, as on Home.
    let shown_server = servers.iter().find(|s| s.id == scope);
    let in_scope = |w: &WorkspaceInfo| match scope.as_str() {
        "all" => true,
        "local" => w.server.is_none() && owner(w).is_none(),
        _ => shown_server.is_none_or(|s| owner(w).is_some_and(|o| o.id == s.id)),
    };
    let shown: Vec<&WorkspaceInfo> = workspaces.iter().filter(|w| in_scope(w)).collect();
    let mut groups = Vec::new();
    let mut push = |title: String, list: Vec<WorkspaceInfo>| {
        if !list.is_empty() {
            groups.push(WorkspaceGroupInfo {
                title,
                workspaces: list,
            });
        }
    };
    let local = shown
        .iter()
        .filter(|w| w.server.is_none() && owner(w).is_none())
        .map(|w| (*w).clone())
        .collect();
    push("This phone".into(), local);
    for s in &servers {
        let host = server_host(&s.url);
        let shared = servers
            .iter()
            .filter(|o| server_host(&o.url) == host)
            .count()
            > 1;
        let title = if shared {
            format!("{host} · {}", s.email)
        } else {
            host
        };
        let list = shown
            .iter()
            .filter(|w| owner(w).is_some_and(|o| o.id == s.id))
            .map(|w| (*w).clone())
            .collect();
        push(title, list);
    }
    let other = shown
        .iter()
        .filter(|w| w.server.is_some() && owner(w).is_none())
        .map(|w| (*w).clone())
        .collect();
    push("Other servers".into(), other);
    groups
}

/// The workspace the lists show: `saved` while the switcher still offers
/// it, else `None`, which means all of them.
#[uniffi::export]
pub fn shown_workspace(groups: Vec<WorkspaceGroupInfo>, saved: Option<String>) -> Option<String> {
    saved.filter(|id| {
        groups
            .iter()
            .any(|g| g.workspaces.iter().any(|w| &w.id == id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(id: &str, server: Option<&str>) -> WorkspaceInfo {
        WorkspaceInfo {
            id: id.into(),
            name: id.to_uppercase(),
            server: server.map(Into::into),
            role: None,
            can_edit: true,
            guest: false,
        }
    }

    fn server(id: &str, url: &str, email: &str, ws: Vec<WorkspaceInfo>) -> ServerInfo {
        ServerInfo {
            id: id.into(),
            url: url.into(),
            email: email.into(),
            status: "signed_in".into(),
            workspaces: ws,
            last_sync: None,
            hand_over_note: None,
            can_hand_over: false,
            can_follow: false,
            error: None,
        }
    }

    fn titles(g: &[WorkspaceGroupInfo]) -> Vec<(String, Vec<String>)> {
        g.iter()
            .map(|g| {
                (
                    g.title.clone(),
                    g.workspaces.iter().map(|w| w.id.clone()).collect(),
                )
            })
            .collect()
    }

    fn setup() -> (Vec<WorkspaceInfo>, Vec<ServerInfo>) {
        let a = ws("a", Some("me@a"));
        let b = ws("b", Some("me@b"));
        let all = vec![
            ws("local", None),
            b.clone(),
            a.clone(),
            ws("gone", Some("x@y")),
        ];
        let servers = vec![
            server("sa", "https://a.example/", "me@a", vec![a]),
            server("sb", "https://b.example", "me@b", vec![b]),
        ];
        (all, servers)
    }

    #[test]
    fn grouped_by_where_they_live() {
        let (all, servers) = setup();
        assert_eq!(
            titles(&workspace_groups(all, servers, "all".into())),
            vec![
                ("This phone".into(), vec!["local".into()]),
                ("a.example".into(), vec!["a".into()]),
                ("b.example".into(), vec!["b".into()]),
                ("Other servers".into(), vec!["gone".into()]),
            ]
        );
    }

    #[test]
    fn only_what_the_scope_shows() {
        let (all, servers) = setup();
        let g = workspace_groups(all.clone(), servers.clone(), "local".into());
        assert_eq!(
            titles(&g),
            vec![("This phone".into(), vec!["local".into()])]
        );
        let g = workspace_groups(all.clone(), servers.clone(), "sb".into());
        assert_eq!(titles(&g), vec![("b.example".into(), vec!["b".into()])]);
        // A server since removed: everything.
        let g = workspace_groups(all, servers, "removed".into());
        assert_eq!(g.len(), 4);
    }

    #[test]
    fn two_accounts_on_one_server_are_told_apart() {
        let (a, b) = (ws("a", Some("one@x")), ws("b", Some("two@x")));
        let servers = vec![
            server("s1", "https://x.example", "one@x", vec![a.clone()]),
            server("s2", "https://x.example", "two@x", vec![b.clone()]),
        ];
        let g = workspace_groups(vec![a, b], servers, "all".into());
        assert_eq!(g[0].title, "x.example · one@x");
        assert_eq!(g[1].title, "x.example · two@x");
    }

    #[test]
    fn a_saved_workspace_that_is_gone_shows_all() {
        let (all, servers) = setup();
        let g = workspace_groups(all, servers, "sa".into());
        assert_eq!(
            shown_workspace(g.clone(), Some("a".into())),
            Some("a".into())
        );
        assert_eq!(shown_workspace(g.clone(), Some("b".into())), None);
        assert_eq!(shown_workspace(g, None), None);
    }
}
