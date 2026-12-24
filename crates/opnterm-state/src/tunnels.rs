// SPDX-License-Identifier: GPL-3.0-or-later
//! What the window shows about tunnels (a host's port forwards running on a
//! connection of their own, with no terminal tab): the sidebar mark, the
//! status bar text, the tunnels list and the quit confirmation.

use opnterm_core::forward::{ForwardState, TunnelPhase, TunnelReport};

use crate::forwards::{ForwardRow, ForwardsLine, forward_mark, forward_row, forwards_line};
use crate::tabs::ForwardMark;

/// The sidebar mark for a host's tunnel.
pub fn tunnel_mark(r: &TunnelReport) -> ForwardMark {
    match &r.phase {
        TunnelPhase::Running => match forward_mark(&r.forwards) {
            ForwardMark::None => ForwardMark::Running,
            m => m,
        },
        TunnelPhase::Connecting => ForwardMark::Running,
        TunnelPhase::Retrying { .. } | TunnelPhase::WaitingForUnlock => ForwardMark::Warning,
        TunnelPhase::Stopped { reason: Some(_) } => ForwardMark::Failed,
        TunnelPhase::Stopped { reason: None } => ForwardMark::None,
    }
}

/// "Connected", "Not connected: ... Trying again in 5 s.", ...
pub fn phase_text(phase: &TunnelPhase) -> String {
    match phase {
        TunnelPhase::Connecting => "Connecting".into(),
        TunnelPhase::Running => "Connected".into(),
        TunnelPhase::Retrying { reason, delay_secs } => {
            format!("Not connected: {reason}. Trying again in {delay_secs} s.")
        }
        TunnelPhase::WaitingForUnlock => "Waiting for the vault to unlock to sign in again".into(),
        TunnelPhase::Stopped { reason: None } => "Stopped".into(),
        TunnelPhase::Stopped { reason: Some(r) } => format!("Stopped: {r}"),
    }
}

/// What is wrong with a tunnel, for the status bar, if anything.
fn problem(name: &str, r: &TunnelReport) -> Option<String> {
    match &r.phase {
        TunnelPhase::Stopped { reason: Some(why) } => {
            Some(format!("Tunnel to {name} stopped: {why}"))
        }
        TunnelPhase::Retrying { reason, .. } => {
            Some(format!("Tunnel to {name} is not connected: {reason}"))
        }
        TunnelPhase::WaitingForUnlock => Some(format!(
            "Tunnel to {name} is waiting for the vault to unlock"
        )),
        TunnelPhase::Running => forwards_line(&r.forwards)
            .and_then(|l| l.warning)
            .map(|w| format!("Tunnel to {name}: {w}")),
        TunnelPhase::Connecting | TunnelPhase::Stopped { reason: None } => None,
    }
}

/// The status bar text for the tunnels (by host name); `None` when there
/// are none. Shown whichever tab is active, and with no tab open.
pub fn tunnels_line(tunnels: &[(&str, &TunnelReport)]) -> Option<ForwardsLine> {
    if tunnels.is_empty() {
        return None;
    }
    let active = tunnels.iter().filter(|(_, r)| r.phase.active()).count();
    let label = match active {
        0 => "tunnels stopped".to_string(),
        1 => "1 tunnel".to_string(),
        n => format!("{n} tunnels"),
    };
    let problems: Vec<String> = tunnels
        .iter()
        .filter_map(|(name, r)| problem(name, r))
        .collect();
    let warning = match problems.as_slice() {
        [] => None,
        [one] => Some(one.clone()),
        [first, rest @ ..] => Some(format!("{first} (and {} more)", rest.len())),
    };
    Some(ForwardsLine { label, warning })
}

/// The status bar text for a terminal tab whose host's forwards run as a
/// tunnel.
pub fn forwards_in_tunnel_line() -> ForwardsLine {
    ForwardsLine {
        label: "forwards running as a tunnel".into(),
        warning: None,
    }
}

/// One tunnel in the tunnels list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TunnelEntry {
    pub host_name: String,
    /// "Connected", "Stopped: the server rejected the sign-in", ...
    pub state: String,
    /// The state is a problem (shown as a warning).
    pub problem: bool,
    /// Still running or trying to: offer Stop; otherwise Start again.
    pub active: bool,
    pub forwards: Vec<ForwardRow>,
}

pub fn tunnel_entry(host_name: &str, r: &TunnelReport) -> TunnelEntry {
    TunnelEntry {
        host_name: host_name.to_string(),
        state: phase_text(&r.phase),
        problem: matches!(
            r.phase,
            TunnelPhase::Retrying { .. }
                | TunnelPhase::WaitingForUnlock
                | TunnelPhase::Stopped { reason: Some(_) }
        ),
        active: r.phase.active(),
        // While it is down, its forwards' own states say nothing new.
        forwards: if r.phase == TunnelPhase::Running {
            r.forwards.iter().map(forward_row).collect()
        } else {
            r.forwards
                .iter()
                .map(|s| ForwardRow {
                    title: s.forward.describe(),
                    detail: String::new(),
                    problem: None,
                    failed: false,
                })
                .collect()
        },
    }
}

/// The question asked before quitting while forwards run: `tunnels` names
/// the hosts with running tunnels, `tabs` counts the tabs running forwards.
/// `None` when nothing would stop.
pub fn quit_confirm_text(tunnels: &[&str], tabs: usize) -> Option<(String, String)> {
    let mut parts = Vec::new();
    match tunnels {
        [] => {}
        [one] => parts.push(format!("the tunnel to {one}")),
        many => parts.push(format!("the tunnels to {}", join_and(many))),
    }
    match tabs {
        0 => {}
        1 => parts.push("the port forwards of 1 tab".into()),
        n => parts.push(format!("the port forwards of {n} tabs")),
    }
    if parts.is_empty() {
        return None;
    }
    Some((
        "Quit OpnTerm?".into(),
        format!(
            "Quitting stops {}, and programs using them lose their connections.",
            parts.join(" and ")
        ),
    ))
}

/// The question asked before quitting or restarting (`what`) with files
/// open that are not saved; `None` when there are none.
pub fn unsaved_confirm_text(files: &[String], what: &str) -> Option<(String, String)> {
    let names: Vec<String> = files
        .iter()
        .map(|f| format!("\u{201c}{f}\u{201d}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let has = match names.len() {
        0 => return None,
        1 => "has changes that are not saved. They are lost.",
        _ => "have changes that are not saved. They are lost.",
    };
    Some((
        format!("{what} without saving?"),
        format!("{} {has}", join_and(&names)),
    ))
}

/// "a, b and c".
fn join_and(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Why "Start tunnels" cannot start a host's forwards: they already run in
/// a terminal tab.
pub fn tunnel_blocked_text(host_name: &str, tab_title: &str) -> String {
    format!(
        "The forwards of {host_name} already run in the tab \u{201c}{tab_title}\u{201d}. \
         Close that tab to run them as a tunnel."
    )
}

/// A tunnel is running for the host (`forwards` are listening or being
/// tried), so a terminal tab to it starts none.
pub fn tunnel_holds_ports(r: &TunnelReport) -> bool {
    r.phase.active()
        || r.forwards
            .iter()
            .any(|f| f.state == ForwardState::Listening)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::forward::{ForwardStatus, PortForward};

    fn report(phase: TunnelPhase, states: &[ForwardState]) -> TunnelReport {
        let forwards = states
            .iter()
            .enumerate()
            .map(|(i, s)| ForwardStatus {
                state: s.clone(),
                ..ForwardStatus::new(PortForward::socks(1080 + i as u16))
            })
            .collect();
        TunnelReport { phase, forwards }
    }

    fn retrying() -> TunnelPhase {
        TunnelPhase::Retrying {
            reason: "could not connect: refused".into(),
            delay_secs: 5,
        }
    }

    #[test]
    fn unsaved_files_are_named() {
        assert_eq!(unsaved_confirm_text(&[], "Quit"), None);
        let (title, body) = unsaved_confirm_text(&["a.conf".into()], "Quit").unwrap();
        assert_eq!(title, "Quit without saving?");
        assert_eq!(
            body,
            "\u{201c}a.conf\u{201d} has changes that are not saved. They are lost."
        );
        let (_, body) = unsaved_confirm_text(&["a".into(), "b".into()], "Restart").unwrap();
        assert!(body.starts_with("\u{201c}a\u{201d} and \u{201c}b\u{201d} have"));
    }

    #[test]
    fn marks() {
        let ok = report(TunnelPhase::Running, &[ForwardState::Listening]);
        assert_eq!(tunnel_mark(&ok), ForwardMark::Running);
        let half = report(
            TunnelPhase::Running,
            &[
                ForwardState::Listening,
                ForwardState::Failed("in use".into()),
            ],
        );
        assert_eq!(tunnel_mark(&half), ForwardMark::Warning);
        assert_eq!(
            tunnel_mark(&report(retrying(), &[ForwardState::Stopped])),
            ForwardMark::Warning
        );
        assert_eq!(
            tunnel_mark(&report(TunnelPhase::WaitingForUnlock, &[])),
            ForwardMark::Warning
        );
        let gave_up = TunnelPhase::Stopped {
            reason: Some("the server rejected the sign-in".into()),
        };
        assert_eq!(tunnel_mark(&report(gave_up, &[])), ForwardMark::Failed);
        assert_eq!(
            tunnel_mark(&report(TunnelPhase::Stopped { reason: None }, &[])),
            ForwardMark::None
        );
    }

    #[test]
    fn status_bar() {
        assert_eq!(tunnels_line(&[]), None);
        let ok = report(TunnelPhase::Running, &[ForwardState::Listening]);
        let down = report(retrying(), &[ForwardState::Stopped]);
        assert_eq!(
            tunnels_line(&[("db", &ok)]),
            Some(ForwardsLine {
                label: "1 tunnel".into(),
                warning: None
            })
        );
        let line = tunnels_line(&[("db", &ok), ("web", &down)]).unwrap();
        assert_eq!(line.label, "2 tunnels");
        assert_eq!(
            line.warning.as_deref(),
            Some("Tunnel to web is not connected: could not connect: refused")
        );
        let locked = report(TunnelPhase::WaitingForUnlock, &[]);
        let line = tunnels_line(&[("web", &down), ("db", &locked)]).unwrap();
        assert!(line.warning.unwrap().ends_with("(and 1 more)"));
        let stopped = report(
            TunnelPhase::Stopped {
                reason: Some("the host key changed".into()),
            },
            &[],
        );
        let line = tunnels_line(&[("db", &stopped)]).unwrap();
        assert_eq!(line.label, "tunnels stopped");
        assert_eq!(
            line.warning.as_deref(),
            Some("Tunnel to db stopped: the host key changed")
        );
        let half = report(
            TunnelPhase::Running,
            &[ForwardState::Failed("port 1080 is already in use".into())],
        );
        assert_eq!(
            tunnels_line(&[("db", &half)]).unwrap().warning.as_deref(),
            Some("Tunnel to db: Forward not started: port 1080 is already in use")
        );
    }

    #[test]
    fn list_entries() {
        let e = tunnel_entry(
            "db",
            &report(TunnelPhase::Running, &[ForwardState::Listening]),
        );
        assert_eq!(e.state, "Connected");
        assert!(e.active && !e.problem);
        assert!(
            e.forwards[0]
                .detail
                .starts_with("Listening on 127.0.0.1:1080")
        );
        let e = tunnel_entry("db", &report(retrying(), &[ForwardState::Stopped]));
        assert_eq!(
            e.state,
            "Not connected: could not connect: refused. Trying again in 5 s."
        );
        assert!(e.active && e.problem);
        assert_eq!(e.forwards[0].title, "SOCKS 1080");
        assert_eq!(e.forwards[0].detail, "");
        let e = tunnel_entry(
            "db",
            &report(
                TunnelPhase::Stopped {
                    reason: Some("cancelled".into()),
                },
                &[],
            ),
        );
        assert_eq!(e.state, "Stopped: cancelled");
        assert!(!e.active && e.problem);
    }

    #[test]
    fn quitting_asks_only_when_something_stops() {
        assert_eq!(quit_confirm_text(&[], 0), None);
        let (title, body) = quit_confirm_text(&["db"], 0).unwrap();
        assert_eq!(title, "Quit OpnTerm?");
        assert_eq!(
            body,
            "Quitting stops the tunnel to db, and programs using them lose their connections."
        );
        let (_, body) = quit_confirm_text(&["db", "web", "gw"], 2).unwrap();
        assert_eq!(
            body,
            "Quitting stops the tunnels to db, web and gw and the port forwards of 2 tabs, \
             and programs using them lose their connections."
        );
        let (_, body) = quit_confirm_text(&[], 1).unwrap();
        assert!(body.contains("the port forwards of 1 tab,"));
    }

    #[test]
    fn a_stopped_tunnel_frees_the_ports() {
        assert!(tunnel_holds_ports(&report(retrying(), &[])));
        assert!(!tunnel_holds_ports(&report(
            TunnelPhase::Stopped { reason: None },
            &[ForwardState::Stopped]
        )));
    }
}
