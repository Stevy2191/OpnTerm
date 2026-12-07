// SPDX-License-Identifier: GPL-3.0-or-later
//! The status bar under the terminal (mockup `Main.dc.html`): protocol,
//! where the sign-in comes from, the grid size and the encoding.

use opnterm_core::inherit::ResolvedCredential;
use opnterm_core::model::{CredentialKind, Protocol};

use crate::credentials::agent_name;

/// Terminals always speak UTF-8.
pub const ENCODING: &str = "UTF-8";

pub fn protocol_label(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "SSH",
        Protocol::Telnet => "Telnet",
        Protocol::Serial => "Serial",
        Protocol::Rdp => "RDP",
        Protocol::Vnc => "VNC",
    }
}

/// Where the sign-in comes from: "key from Bitwarden", "password",
/// "agent", …
pub fn auth_source_label(cred: &ResolvedCredential) -> String {
    let kind = match cred {
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => &c.kind,
        ResolvedCredential::AskEveryTime => return "password".into(),
        ResolvedCredential::MissingSaved(_) => return "missing credential".into(),
    };
    match kind {
        CredentialKind::Agent { socket, .. } => match socket.as_deref().and_then(agent_name) {
            Some(name) => format!("key from {name}"),
            None => "agent".into(),
        },
        CredentialKind::VaultKey { .. } => "key".into(),
        CredentialKind::VaultPassword { .. } | CredentialKind::AskEveryTime => "password".into(),
    }
}

/// What the status bar shows for the active tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusLine {
    /// "SSH · key from Bitwarden", "Telnet", "Local shell".
    pub connection: String,
    /// "120×38".
    pub size: String,
    pub encoding: &'static str,
    /// The highlighting profile: "Cisco IOS · auto-detected", "Cisco IOS".
    pub device: Option<String>,
    /// The tab's port forwards, set by the window.
    pub forwards: Option<crate::forwards::ForwardsLine>,
    /// The tunnels (forwards running without a tab), whichever tab is
    /// active. Set by the window.
    pub tunnels: Option<crate::forwards::ForwardsLine>,
    /// The WireGuard networks that are up ("Home (WG) ↓ 2.5 MB ↑ 900
    /// bytes"), whichever tab is active. Set by the window.
    pub networks: Option<String>,
    /// The host's CPU, memory and `/` ("CPU 12%  MEM 41%  Disk / 62%"),
    /// for an SSH tab to a host with a Unix shell. Set by the window.
    pub host_stats: Option<String>,
}

impl StatusLine {
    /// The bar with no tab open: only the tunnels and networks.
    pub fn tunnels_only(
        tunnels: Option<crate::forwards::ForwardsLine>,
        networks: Option<String>,
    ) -> Self {
        StatusLine {
            connection: String::new(),
            size: String::new(),
            encoding: "",
            device: None,
            forwards: None,
            tunnels,
            networks,
            host_stats: None,
        }
    }
}

/// What the active tab is connected through.
#[derive(Clone, Copy, Debug)]
pub enum StatusSource<'a> {
    Local,
    Remote {
        protocol: Protocol,
        credential: &'a ResolvedCredential,
        /// The jump hosts it goes through, first hop first.
        via: &'a [String],
    },
}

pub fn status_line(source: StatusSource<'_>, cols: u16, rows: u16) -> StatusLine {
    let via = |protocol: Protocol, through: &[String]| match through {
        [] => protocol_label(protocol).to_string(),
        // A network used "Only when away" that was not needed.
        [first] if first == crate::host_draft::ConnectPlan::DIRECT => {
            format!("{} direct", protocol_label(protocol))
        }
        [first, hops @ ..] if first == crate::host_draft::ConnectPlan::DIRECT => {
            format!(
                "{} direct via {}",
                protocol_label(protocol),
                hops.join(", ")
            )
        }
        hops => format!("{} via {}", protocol_label(protocol), hops.join(", ")),
    };
    let connection = match source {
        StatusSource::Local => "Local shell".to_string(),
        // Telnet signs in inside the session; there is no credential.
        StatusSource::Remote {
            protocol: Protocol::Telnet,
            via: through,
            ..
        } => via(Protocol::Telnet, through),
        StatusSource::Remote {
            protocol,
            credential,
            via: through,
        } => format!(
            "{} \u{b7} {}",
            via(protocol, through),
            auth_source_label(credential)
        ),
    };
    StatusLine {
        connection,
        size: format!("{cols}\u{d7}{rows}"),
        encoding: ENCODING,
        device: None,
        forwards: None,
        tunnels: None,
        networks: None,
        host_stats: None,
    }
}

/// The status bar's host figures: "CPU 12%  MEM 41%  Disk / 62%". The CPU
/// share needs two runs, so a Linux host shows "CPU –" until the second;
/// a host without `/proc` (macOS) shows only the disk. `None` when there
/// is nothing to show.
pub fn host_stats_label(s: &opnterm_metrics::BarStats) -> Option<String> {
    let pct = |p: f32| p.clamp(0.0, 100.0) as u32;
    let mut parts = Vec::new();
    match s.cpu_percent {
        Some(p) => parts.push(format!("CPU {}%", pct(p.round()))),
        None if s.has_cpu => parts.push("CPU \u{2013}".to_string()),
        None => {}
    }
    if let Some(p) = s.mem_percent {
        parts.push(format!("MEM {}%", pct(p.round())));
    }
    if let Some(p) = s.root_percent {
        // Rounded up, as `df` does: a nearly full disk never reads lower.
        parts.push(format!("Disk / {}%", pct(p.ceil())));
    }
    (!parts.is_empty()).then(|| parts.join("  "))
}
