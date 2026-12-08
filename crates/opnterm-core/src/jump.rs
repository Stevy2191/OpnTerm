// SPDX-License-Identifier: GPL-3.0-or-later
//! Jump hosts ("Connect through", like OpenSSH's ProxyJump): the saved SSH
//! hosts a connection goes through to reach its host, first hop first. A
//! jump host can itself go through another, up to [`MAX_JUMPS`] hops.

use crate::ids::HostId;
use crate::inherit::EffectiveSettings;
use crate::model::{Host, Protocol};

/// The most hosts a connection goes through.
pub const MAX_JUMPS: usize = 3;

/// One host on the way, with its own settings (credential, algorithms).
#[derive(Clone, Debug, PartialEq)]
pub struct JumpHop {
    pub host: Host,
    pub settings: EffectiveSettings,
}

/// Why the hosts to go through cannot be worked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JumpError {
    /// The jump host was deleted.
    Missing,
    /// The jump host is not an SSH host (named).
    NotSsh(String),
    /// The hosts go through each other in a circle (named, in order).
    Loop(Vec<String>),
    /// More than [`MAX_JUMPS`] hosts on the way.
    TooMany,
}

impl std::fmt::Display for JumpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str("the host to connect through was deleted"),
            Self::NotSsh(name) => {
                write!(
                    f,
                    "{name} is not an SSH host, so it cannot be connected through"
                )
            }
            Self::Loop(names) => write!(
                f,
                "the hosts connect through each other in a circle ({})",
                names.join(" -> ")
            ),
            Self::TooMany => write!(
                f,
                "it goes through more than {MAX_JUMPS} hosts; OpnTerm allows {MAX_JUMPS}"
            ),
        }
    }
}

impl std::error::Error for JumpError {}

/// The hosts to go through to reach `target`, first hop first (empty for a
/// direct connection). `jump_of` gives a host's effective "Connect through"
/// setting; the target's further jump hosts follow its first
/// ([`crate::about::HostAbout::then_through`]). A host set to go through itself (for example a bastion in the
/// folder whose hosts go through it) connects directly.
pub fn jump_chain<'a>(
    target: &Host,
    hosts: &'a [Host],
    jump_of: impl Fn(&Host) -> Option<HostId>,
) -> Result<Vec<&'a Host>, JumpError> {
    let mut chain: Vec<&'a Host> = Vec::new();
    // The target's own list (#103): its first jump host, then the ones
    // after it, in order; each of those is used as is, and only the first
    // goes on through its own jump host.
    let mut fixed: Vec<HostId> = match jump_of(target).filter(|id| *id != target.id) {
        Some(first) => std::iter::once(first)
            .chain(target.settings.about.then_through.iter().copied())
            .collect(),
        None => Vec::new(),
    };
    let mut current = target;
    loop {
        let next = match fixed.pop() {
            Some(id) => id,
            None if chain.is_empty() => break,
            None => match jump_of(current).filter(|id| *id != current.id) {
                Some(id) => id,
                None => break,
            },
        };
        let seen = next == target.id || chain.iter().any(|h| h.id == next);
        if seen {
            let mut names: Vec<String> = std::iter::once(target)
                .chain(chain.iter().copied())
                .map(|h| h.name.clone())
                .collect();
            let again = hosts
                .iter()
                .find(|h| h.id == next)
                .map_or_else(|| target.name.clone(), |h| h.name.clone());
            names.push(again);
            return Err(JumpError::Loop(names));
        }
        let hop = hosts
            .iter()
            .find(|h| h.id == next)
            .ok_or(JumpError::Missing)?;
        if hop.protocol != Protocol::Ssh {
            return Err(JumpError::NotSsh(hop.name.clone()));
        }
        chain.push(hop);
        if chain.len() > MAX_JUMPS {
            return Err(JumpError::TooMany);
        }
        current = hop;
    }
    chain.reverse();
    Ok(chain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::WorkspaceId;
    use crate::model::HostSettings;
    use crate::order::OrderKey;
    use std::collections::HashMap;

    fn host(name: &str, protocol: Protocol) -> Host {
        Host {
            id: HostId::new(),
            workspace: WorkspaceId::new(),
            folder: None,
            name: name.into(),
            protocol,
            address: format!("{name}.example"),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        }
    }

    /// Hosts and who goes through whom.
    fn net(hosts: &[Host], via: &[(usize, usize)]) -> HashMap<HostId, HostId> {
        via.iter()
            .map(|(a, b)| (hosts[*a].id, hosts[*b].id))
            .collect()
    }

    fn names(chain: &[&Host]) -> Vec<String> {
        chain.iter().map(|h| h.name.clone()).collect()
    }

    #[test]
    fn direct_and_chains() {
        let hosts = vec![
            host("switch", Protocol::Telnet),
            host("bastion", Protocol::Ssh),
            host("edge", Protocol::Ssh),
        ];
        let none: HashMap<HostId, HostId> = HashMap::new();
        let chain = jump_chain(&hosts[0], &hosts, |h| none.get(&h.id).copied()).unwrap();
        assert!(chain.is_empty());

        let via = net(&hosts, &[(0, 1)]);
        let chain = jump_chain(&hosts[0], &hosts, |h| via.get(&h.id).copied()).unwrap();
        assert_eq!(names(&chain), ["bastion"]);

        // switch -> bastion -> edge: connect to edge first.
        let via = net(&hosts, &[(0, 1), (1, 2)]);
        let chain = jump_chain(&hosts[0], &hosts, |h| via.get(&h.id).copied()).unwrap();
        assert_eq!(names(&chain), ["edge", "bastion"]);
    }

    #[test]
    fn a_host_going_through_itself_connects_directly() {
        // The bastion sits in the folder whose hosts go through it.
        let hosts = vec![
            host("switch", Protocol::Ssh),
            host("bastion", Protocol::Ssh),
        ];
        let b = hosts[1].id;
        let chain = jump_chain(&hosts[0], &hosts, |_| Some(b)).unwrap();
        assert_eq!(names(&chain), ["bastion"]);
        let chain = jump_chain(&hosts[1], &hosts, |_| Some(b)).unwrap();
        assert!(chain.is_empty());
    }

    #[test]
    fn loops_are_named() {
        let hosts = vec![
            host("a", Protocol::Ssh),
            host("b", Protocol::Ssh),
            host("c", Protocol::Ssh),
        ];
        let via = net(&hosts, &[(0, 1), (1, 2), (2, 0)]);
        let e = jump_chain(&hosts[0], &hosts, |h| via.get(&h.id).copied()).unwrap_err();
        assert_eq!(
            e,
            JumpError::Loop(vec!["a".into(), "b".into(), "c".into(), "a".into()])
        );
        assert_eq!(
            e.to_string(),
            "the hosts connect through each other in a circle (a -> b -> c -> a)"
        );
        // A loop further along.
        let via = net(&hosts, &[(0, 1), (1, 2), (2, 1)]);
        let e = jump_chain(&hosts[0], &hosts, |h| via.get(&h.id).copied()).unwrap_err();
        assert_eq!(
            e,
            JumpError::Loop(vec!["a".into(), "b".into(), "c".into(), "b".into()])
        );
    }

    #[test]
    fn limits() {
        let hosts: Vec<Host> = (0..5)
            .map(|i| host(&format!("h{i}"), Protocol::Ssh))
            .collect();
        let via = net(&hosts, &[(0, 1), (1, 2), (2, 3)]);
        assert_eq!(
            jump_chain(&hosts[0], &hosts, |h| via.get(&h.id).copied())
                .unwrap()
                .len(),
            3
        );
        let via = net(&hosts, &[(0, 1), (1, 2), (2, 3), (3, 4)]);
        assert_eq!(
            jump_chain(&hosts[0], &hosts, |h| via.get(&h.id).copied()),
            Err(JumpError::TooMany)
        );
        let gone = HostId::new();
        assert_eq!(
            jump_chain(&hosts[0], &hosts, |_| Some(gone)),
            Err(JumpError::Missing)
        );
        let mut t = hosts.clone();
        t[1].protocol = Protocol::Telnet;
        let via = net(&t, &[(0, 1)]);
        assert_eq!(
            jump_chain(&t[0], &t, |h| via.get(&h.id).copied()),
            Err(JumpError::NotSsh("h1".into()))
        );
    }

    #[test]
    fn further_jump_hosts_follow_the_first_in_order() {
        let a = host("a", Protocol::Ssh);
        let b = host("b", Protocol::Ssh);
        let c = host("c", Protocol::Ssh);
        let mut bastion = host("bastion", Protocol::Ssh);
        let mut t = host("t", Protocol::Ssh);
        // a goes through bastion on its own; t lists a, b.
        let to_bastion: HashMap<HostId, HostId> = [(a.id, bastion.id), (t.id, a.id)].into();
        t.settings.about.then_through = vec![b.id];
        bastion.settings.about.then_through = vec![c.id]; // not t's: ignored
        let hosts = vec![a.clone(), b.clone(), c.clone(), bastion.clone(), t.clone()];
        let chain = jump_chain(&t, &hosts, |h| to_bastion.get(&h.id).copied()).unwrap();
        let names: Vec<&str> = chain.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["bastion", "a", "b"]);
        // More than MAX_JUMPS on the way.
        let mut long = t.clone();
        long.settings.about.then_through = vec![b.id, c.id];
        assert_eq!(
            jump_chain(&long, &hosts, |h| to_bastion.get(&h.id).copied()),
            Err(JumpError::TooMany)
        );
        // Without a first jump host, the rest means nothing.
        let alone = jump_chain(&t, &hosts, |_| None).unwrap();
        assert!(alone.is_empty());
        // Listing the target itself is a circle.
        t.settings.about.then_through = vec![t.id];
        let hosts = vec![a, b, c, bastion, t.clone()];
        assert!(matches!(
            jump_chain(&t, &hosts, |h| to_bastion.get(&h.id).copied()),
            Err(JumpError::Loop(_))
        ));
    }
}
