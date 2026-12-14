// SPDX-License-Identifier: GPL-3.0-or-later
//! What the window shows about a tab's port forwards: the tab mark, the
//! status bar text, the list behind it and the close confirmation.

use opnterm_core::forward::{
    ForwardError, ForwardKind, ForwardState, ForwardStatus, PortForward, validate_forwards,
};

use crate::tabs::ForwardMark;

/// The tab mark for these forwards: a warning when one could not start
/// (until the connection ends), else running while any listens.
pub fn forward_mark(statuses: &[ForwardStatus]) -> ForwardMark {
    let failed = statuses
        .iter()
        .any(|s| matches!(s.state, ForwardState::Failed(_)));
    let running = statuses.iter().any(|s| s.state == ForwardState::Listening);
    // Stopping marks the others Stopped and leaves failures as they were.
    let ended = statuses.iter().any(|s| s.state == ForwardState::Stopped);
    match (failed && !ended, running) {
        (true, true) => ForwardMark::Warning,
        (true, false) => ForwardMark::Failed,
        (false, true) => ForwardMark::Running,
        (false, false) => ForwardMark::None,
    }
}

/// The port forwards part of the status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardsLine {
    /// "2 forwards" (clickable: lists them).
    pub label: String,
    /// Why a forward could not start: "port 8080 is already in use".
    pub warning: Option<String>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The status bar text for a tab running these forwards; `None` when it
/// runs none.
pub fn forwards_line(statuses: &[ForwardStatus]) -> Option<ForwardsLine> {
    if statuses.is_empty() {
        return None;
    }
    let running = statuses
        .iter()
        .filter(|s| s.state == ForwardState::Listening)
        .count();
    let failures: Vec<&str> = statuses
        .iter()
        .filter_map(|s| match &s.state {
            ForwardState::Failed(why) => Some(why.as_str()),
            _ => None,
        })
        .collect();
    let stopped = statuses.iter().all(|s| s.state == ForwardState::Stopped);
    let label = if stopped {
        "forwards stopped".to_string()
    } else {
        plural(running, "forward", "forwards")
    };
    let warning = match failures.as_slice() {
        [] => None,
        [one] => Some(format!("Forward not started: {one}")),
        [first, rest @ ..] => Some(format!(
            "{} not started: {first} (and {} more)",
            plural(failures.len(), "forward", "forwards"),
            rest.len()
        )),
    };
    Some(ForwardsLine { label, warning })
}

/// The status bar text for a second tab to a host whose forwards already
/// run in another tab.
pub fn forwards_elsewhere_line(tab_title: &str) -> ForwardsLine {
    ForwardsLine {
        label: format!("forwards running in \u{201c}{tab_title}\u{201d}"),
        warning: None,
    }
}

/// Where a forward listens: "127.0.0.1:5433", "all addresses, port 8080",
/// "the server, port 8080" or "all server addresses, port 8080".
pub fn listen_text(f: &PortForward) -> String {
    match (f.is_remote(), f.listens_for_others()) {
        (false, true) => format!("all addresses, port {}", f.listen_port),
        (false, false) => format!("127.0.0.1:{}", f.listen_port),
        (true, true) => format!("all server addresses, port {}", f.listen_port),
        (true, false) => format!("the server, port {}", f.listen_port),
    }
}

/// One row of the forwards list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardRow {
    /// "Local 5433 -> db.internal:5432".
    pub title: String,
    /// "Listening on 127.0.0.1:5433 · 2 connections".
    pub detail: String,
    /// Shown as a warning: why it failed, or the last connection problem.
    pub problem: Option<String>,
    pub failed: bool,
}

pub fn forward_row(s: &ForwardStatus) -> ForwardRow {
    let (detail, failed) = match &s.state {
        ForwardState::Starting => ("Starting".to_string(), false),
        ForwardState::Listening => (
            format!(
                "Listening on {} \u{b7} {}",
                listen_text(&s.forward),
                plural(s.connections as usize, "connection", "connections")
            ),
            false,
        ),
        ForwardState::Failed(_) => ("Not started".to_string(), true),
        ForwardState::Stopped => ("Stopped".to_string(), false),
    };
    let problem = match &s.state {
        ForwardState::Failed(why) => Some(why.clone()),
        _ => s.last_error.as_ref().map(|e| format!("Last problem: {e}")),
    };
    ForwardRow {
        title: s.forward.describe(),
        detail,
        problem,
        failed,
    }
}

/// The question asked before closing a tab whose forwards run.
pub fn close_confirm_text(tab_title: &str, statuses: &[ForwardStatus]) -> (String, String) {
    let running: Vec<String> = statuses
        .iter()
        .filter(|s| s.state == ForwardState::Listening)
        .map(|s| s.forward.describe())
        .collect();
    let title = format!("Close \u{201c}{tab_title}\u{201d}?");
    let body = if running.is_empty() {
        "Its port forwards stop.".to_string()
    } else {
        format!(
            "Its port forwards stop ({}), and programs using them lose their connections.",
            running.join(", ")
        )
    };
    (title, body)
}

/// The forwards a terminal tab to a host starts: none when another open
/// tab to the same host already runs them (their ports are taken).
pub fn forwards_to_start(configured: &[PortForward], running_elsewhere: bool) -> Vec<PortForward> {
    if running_elsewhere {
        Vec::new()
    } else {
        PortForward::active(configured)
    }
}

/// The kind of forward a draft is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DraftKind {
    #[default]
    Local,
    Socks,
    Remote,
}

/// One forward as the host editor holds it: text fields, parsed on save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardDraft {
    pub kind: DraftKind,
    /// The port the forward opens: on this computer, or on the server for a
    /// remote forward.
    pub listen_port: String,
    /// Destination host and port (not for SOCKS).
    pub host: String,
    pub port: String,
    pub allow_others: bool,
    /// Off: kept in the host, never started.
    pub enabled: bool,
}

impl Default for ForwardDraft {
    fn default() -> Self {
        Self {
            kind: DraftKind::default(),
            listen_port: String::new(),
            host: String::new(),
            port: String::new(),
            allow_others: false,
            enabled: true,
        }
    }
}

impl ForwardDraft {
    pub fn from_forward(f: &PortForward) -> Self {
        let listen_port = f.listen_port.to_string();
        match &f.kind {
            ForwardKind::Local { host, port } | ForwardKind::Remote { host, port } => Self {
                kind: if f.is_remote() {
                    DraftKind::Remote
                } else {
                    DraftKind::Local
                },
                listen_port,
                host: host.clone(),
                port: port.to_string(),
                allow_others: f.allow_others,
                enabled: f.enabled,
            },
            ForwardKind::Socks => Self {
                kind: DraftKind::Socks,
                listen_port,
                enabled: f.enabled,
                ..Self::default()
            },
        }
    }

    /// The forward, or the problem to show.
    pub fn to_forward(&self) -> Result<PortForward, ForwardError> {
        let listen_port = parse_port(&self.listen_port).ok_or(match self.kind {
            DraftKind::Remote => ForwardError::RemotePortMissing,
            _ => ForwardError::LocalPortMissing,
        })?;
        let destination = || parse_port(&self.port).ok_or(ForwardError::DestinationPortMissing);
        let f = match self.kind {
            DraftKind::Socks => PortForward {
                enabled: self.enabled,
                ..PortForward::socks(listen_port)
            },
            DraftKind::Local => PortForward {
                allow_others: self.allow_others,
                enabled: self.enabled,
                ..PortForward::local(listen_port, self.host.trim(), destination()?)
            },
            DraftKind::Remote => PortForward {
                allow_others: self.allow_others,
                enabled: self.enabled,
                ..PortForward::remote(listen_port, self.host.trim(), destination()?)
            },
        };
        f.validate()?;
        Ok(f)
    }
}

fn parse_port(text: &str) -> Option<u16> {
    text.trim().parse::<u16>().ok().filter(|p| *p != 0)
}

/// The editor's forwards, or one message per problem ("Forward 2: ...").
pub fn parse_forwards(drafts: &[ForwardDraft]) -> Result<Vec<PortForward>, Vec<String>> {
    let mut out = Vec::new();
    let mut errs = Vec::new();
    for (i, d) in drafts.iter().enumerate() {
        match d.to_forward() {
            Ok(f) => out.push(f),
            Err(e) => errs.push(format!("Forward {}: {e}", i + 1)),
        }
    }
    if errs.is_empty()
        && let Err(e) = validate_forwards(&out)
    {
        errs.push(e.to_string());
    }
    if errs.is_empty() { Ok(out) } else { Err(errs) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(f: PortForward, state: ForwardState) -> ForwardStatus {
        ForwardStatus {
            state,
            ..ForwardStatus::new(f)
        }
    }

    fn failed(why: &str) -> ForwardState {
        ForwardState::Failed(why.into())
    }

    #[test]
    fn marks() {
        let ok = st(PortForward::socks(1080), ForwardState::Listening);
        let bad = st(
            PortForward::socks(8080),
            failed("port 8080 is already in use"),
        );
        let off = st(PortForward::socks(1081), ForwardState::Stopped);
        assert_eq!(forward_mark(&[]), ForwardMark::None);
        assert_eq!(
            forward_mark(std::slice::from_ref(&ok)),
            ForwardMark::Running
        );
        assert_eq!(
            forward_mark(&[ok.clone(), bad.clone()]),
            ForwardMark::Warning
        );
        assert_eq!(
            forward_mark(std::slice::from_ref(&bad)),
            ForwardMark::Failed
        );
        assert_eq!(forward_mark(std::slice::from_ref(&off)), ForwardMark::None);
        // Once everything stopped, an old failure no longer marks the tab.
        assert_eq!(
            forward_mark(&[off, st(PortForward::socks(8080), ForwardState::Stopped)]),
            ForwardMark::None
        );
    }

    #[test]
    fn status_bar_text() {
        assert_eq!(forwards_line(&[]), None);
        let a = st(PortForward::socks(1080), ForwardState::Listening);
        let b = st(
            PortForward::local(5433, "db", 5432),
            ForwardState::Listening,
        );
        assert_eq!(
            forwards_line(&[a.clone(), b.clone()]),
            Some(ForwardsLine {
                label: "2 forwards".into(),
                warning: None
            })
        );
        let bad = st(
            PortForward::socks(8080),
            failed("port 8080 is already in use"),
        );
        assert_eq!(
            forwards_line(&[a.clone(), bad.clone()]),
            Some(ForwardsLine {
                label: "1 forward".into(),
                warning: Some("Forward not started: port 8080 is already in use".into()),
            })
        );
        let bad2 = st(PortForward::socks(80), failed("port 80 is not allowed"));
        assert_eq!(
            forwards_line(&[bad, bad2]).unwrap(),
            ForwardsLine {
                label: "0 forwards".into(),
                warning: Some(
                    "2 forwards not started: port 8080 is already in use (and 1 more)".into()
                ),
            }
        );
        let off = st(PortForward::socks(1080), ForwardState::Stopped);
        assert_eq!(forwards_line(&[off]).unwrap().label, "forwards stopped");
        assert_eq!(
            forwards_elsewhere_line("db01").label,
            "forwards running in \u{201c}db01\u{201d}"
        );
    }

    #[test]
    fn list_rows() {
        let mut s = st(
            PortForward::local(5433, "db.internal", 5432),
            ForwardState::Listening,
        );
        s.connections = 2;
        let r = forward_row(&s);
        assert_eq!(r.title, "Local 5433 -> db.internal:5432");
        assert_eq!(r.detail, "Listening on 127.0.0.1:5433 \u{b7} 2 connections");
        assert_eq!(r.problem, None);
        s.last_error = Some("the server could not connect to db.internal:5432".into());
        s.forward.allow_others = true;
        s.connections = 1;
        let r = forward_row(&s);
        assert_eq!(
            r.detail,
            "Listening on all addresses, port 5433 \u{b7} 1 connection"
        );
        assert_eq!(
            r.problem.as_deref(),
            Some("Last problem: the server could not connect to db.internal:5432")
        );
        let mut remote = st(
            PortForward::remote(8080, "localhost", 3000),
            ForwardState::Listening,
        );
        let r = forward_row(&remote);
        assert_eq!(r.title, "Remote 8080 -> localhost:3000");
        assert_eq!(
            r.detail,
            "Listening on the server, port 8080 \u{b7} 0 connections"
        );
        remote.forward.allow_others = true;
        assert_eq!(
            forward_row(&remote).detail,
            "Listening on all server addresses, port 8080 \u{b7} 0 connections"
        );
        let r = forward_row(&st(
            PortForward::socks(80),
            failed("port 80 is not allowed"),
        ));
        assert!(r.failed);
        assert_eq!(r.detail, "Not started");
        assert_eq!(r.problem.as_deref(), Some("port 80 is not allowed"));
    }

    #[test]
    fn close_text() {
        let list = [
            st(
                PortForward::local(5433, "db", 5432),
                ForwardState::Listening,
            ),
            st(PortForward::socks(8080), failed("in use")),
            st(PortForward::socks(1080), ForwardState::Listening),
        ];
        let (title, body) = close_confirm_text("db01", &list);
        assert_eq!(title, "Close \u{201c}db01\u{201d}?");
        assert_eq!(
            body,
            "Its port forwards stop (Local 5433 -> db:5432, SOCKS 1080), and programs using them lose their connections."
        );
    }

    #[test]
    fn drafts() {
        let local = PortForward {
            allow_others: true,
            ..PortForward::local(5433, "db.internal", 5432)
        };
        let remote = PortForward {
            allow_others: true,
            ..PortForward::remote(8080, "localhost", 3000)
        };
        for f in [local, PortForward::socks(1080), remote] {
            assert_eq!(ForwardDraft::from_forward(&f).to_forward(), Ok(f));
        }
        let d = ForwardDraft {
            listen_port: " 8080 ".into(),
            host: " web ".into(),
            port: "80".into(),
            ..ForwardDraft::default()
        };
        assert_eq!(d.to_forward(), Ok(PortForward::local(8080, "web", 80)));
        // The destination of a SOCKS draft is ignored.
        let s = ForwardDraft {
            kind: DraftKind::Socks,
            listen_port: "1080".into(),
            host: "left over".into(),
            ..ForwardDraft::default()
        };
        assert_eq!(s.to_forward(), Ok(PortForward::socks(1080)));
        let r = ForwardDraft {
            kind: DraftKind::Remote,
            listen_port: "".into(),
            host: "localhost".into(),
            port: "3000".into(),
            ..ForwardDraft::default()
        };
        assert_eq!(r.to_forward(), Err(ForwardError::RemotePortMissing));
        let bad = |lp: &str, h: &str, p: &str| ForwardDraft {
            listen_port: lp.into(),
            host: h.into(),
            port: p.into(),
            ..ForwardDraft::default()
        };
        assert_eq!(
            bad("", "db", "1").to_forward(),
            Err(ForwardError::LocalPortMissing)
        );
        assert_eq!(
            bad("0", "db", "1").to_forward(),
            Err(ForwardError::LocalPortMissing)
        );
        assert_eq!(
            bad("70000", "db", "1").to_forward(),
            Err(ForwardError::LocalPortMissing)
        );
        assert_eq!(
            bad("1", "", "1").to_forward(),
            Err(ForwardError::DestinationHostMissing)
        );
        assert_eq!(
            bad("1", "db", "x").to_forward(),
            Err(ForwardError::DestinationPortMissing)
        );
    }

    #[test]
    fn a_forward_that_is_off_is_not_started() {
        let off = PortForward {
            enabled: false,
            ..PortForward::socks(1081)
        };
        let list = [PortForward::socks(1080), off.clone()];
        assert_eq!(
            forwards_to_start(&list, false),
            vec![PortForward::socks(1080)]
        );
        assert!(forwards_to_start(&[off], false).is_empty());
    }

    #[test]
    fn the_draft_keeps_a_forward_off() {
        for f in [
            PortForward::socks(1080),
            PortForward::local(5433, "db", 5432),
            PortForward::remote(8080, "localhost", 3000),
        ] {
            let off = PortForward {
                enabled: false,
                ..f
            };
            let d = ForwardDraft::from_forward(&off);
            assert!(!d.enabled);
            assert_eq!(d.to_forward(), Ok(off));
        }
        assert!(ForwardDraft::default().enabled);
    }

    #[test]
    fn parse_list() {
        let ok = ForwardDraft {
            kind: DraftKind::Socks,
            listen_port: "1080".into(),
            ..ForwardDraft::default()
        };
        assert_eq!(parse_forwards(&[]), Ok(Vec::new()));
        assert_eq!(
            parse_forwards(std::slice::from_ref(&ok)),
            Ok(vec![PortForward::socks(1080)])
        );
        let empty = ForwardDraft::default();
        assert_eq!(
            parse_forwards(&[ok.clone(), empty]),
            Err(vec![
                "Forward 2: Enter a local port from 1 to 65535.".into()
            ])
        );
        assert_eq!(
            parse_forwards(&[ok.clone(), ok]),
            Err(vec!["Port 1080 is used by more than one forward.".into()])
        );
    }

    #[test]
    fn second_tab_starts_none() {
        let list = [PortForward::socks(1080)];
        assert_eq!(forwards_to_start(&list, false), list.to_vec());
        assert!(forwards_to_start(&list, true).is_empty());
    }
}
