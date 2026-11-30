// SPDX-License-Identifier: GPL-3.0-or-later
//! SSH port forwards set on a host (like `ssh -L` and `ssh -D`), and the
//! state a running forward reports.

use serde::{Deserialize, Serialize};

/// What a forward connects to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ForwardKind {
    /// `ssh -L`: connections to the local port reach `host:port` as the
    /// server sees it.
    Local { host: String, port: u16 },
    /// `ssh -D`: a SOCKS5 proxy; the server connects wherever each client
    /// asks and resolves the names.
    Socks,
}

/// One forward in a host's settings.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PortForward {
    pub kind: ForwardKind,
    /// The port opened on this computer.
    pub local_port: u16,
    /// Listen for other computers too (all interfaces), not just this one.
    /// Only for local forwards: an open SOCKS port would let anyone who can
    /// reach it use the server's network.
    #[serde(default)]
    pub allow_others: bool,
}

/// Why a forward cannot be saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardError {
    LocalPortMissing,
    DestinationHostMissing,
    DestinationHostInvalid,
    DestinationPortMissing,
    SocksForOthers,
    DuplicatePort(u16),
}

impl std::fmt::Display for ForwardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LocalPortMissing => f.write_str("Enter a local port from 1 to 65535."),
            Self::DestinationHostMissing => f.write_str("Enter the destination host."),
            Self::DestinationHostInvalid => {
                f.write_str("The destination host cannot contain spaces or control characters.")
            }
            Self::DestinationPortMissing => {
                f.write_str("Enter a destination port from 1 to 65535.")
            }
            Self::SocksForOthers => {
                f.write_str("A SOCKS forward can only listen on this computer.")
            }
            Self::DuplicatePort(p) => write!(f, "Port {p} is used by more than one forward."),
        }
    }
}

impl std::error::Error for ForwardError {}

/// Longest destination host name accepted (a DNS name is at most 253).
const MAX_HOST_LEN: usize = 255;

impl PortForward {
    pub fn local(local_port: u16, host: impl Into<String>, port: u16) -> Self {
        Self {
            kind: ForwardKind::Local {
                host: host.into(),
                port,
            },
            local_port,
            allow_others: false,
        }
    }

    pub fn socks(local_port: u16) -> Self {
        Self {
            kind: ForwardKind::Socks,
            local_port,
            allow_others: false,
        }
    }

    /// Checks one forward on its own.
    pub fn validate(&self) -> Result<(), ForwardError> {
        if self.local_port == 0 {
            return Err(ForwardError::LocalPortMissing);
        }
        match &self.kind {
            ForwardKind::Local { host, port } => {
                if host.trim().is_empty() {
                    return Err(ForwardError::DestinationHostMissing);
                }
                if host.len() > MAX_HOST_LEN
                    || host.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    return Err(ForwardError::DestinationHostInvalid);
                }
                if *port == 0 {
                    return Err(ForwardError::DestinationPortMissing);
                }
            }
            ForwardKind::Socks => {
                if self.allow_others {
                    return Err(ForwardError::SocksForOthers);
                }
            }
        }
        Ok(())
    }

    /// The address the listener binds: loopback unless the user allowed
    /// other computers.
    pub fn listens_for_others(&self) -> bool {
        self.allow_others && matches!(self.kind, ForwardKind::Local { .. })
    }

    /// "Local 5433 -> db.internal:5432", "SOCKS 1080".
    pub fn describe(&self) -> String {
        match &self.kind {
            ForwardKind::Local { host, port } => {
                format!(
                    "Local {} -> {}:{port}",
                    self.local_port,
                    host_for_display(host)
                )
            }
            ForwardKind::Socks => format!("SOCKS {}", self.local_port),
        }
    }
}

/// An IPv6 literal gets brackets so the port stays readable.
fn host_for_display(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

/// Checks a host's whole list: each forward, and no local port twice.
pub fn validate_forwards(forwards: &[PortForward]) -> Result<(), ForwardError> {
    let mut seen = std::collections::HashSet::new();
    for f in forwards {
        f.validate()?;
        if !seen.insert(f.local_port) {
            return Err(ForwardError::DuplicatePort(f.local_port));
        }
    }
    Ok(())
}

/// Where a running forward is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForwardState {
    Starting,
    Listening,
    /// Could not start; the text says why ("port 8080 is already in use").
    Failed(String),
    Stopped,
}

/// What one forward of a tab is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardStatus {
    pub forward: PortForward,
    pub state: ForwardState,
    /// Connections open through it now.
    pub connections: u32,
    /// The last connection that could not be forwarded, and why.
    pub last_error: Option<String>,
}

impl ForwardStatus {
    pub fn new(forward: PortForward) -> Self {
        Self {
            forward,
            state: ForwardState::Starting,
            connections: 0,
            last_error: None,
        }
    }
}

/// Where a tunnel (a host's forwards on a connection of their own, with no
/// terminal tab) is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TunnelPhase {
    /// Signing in (the first time, or again after a drop).
    Connecting,
    /// Connected; the forwards report their own states.
    Running,
    /// The connection dropped or could not be made; it is tried again after
    /// `delay_secs` (sooner when the computer wakes or the vault unlocks).
    Retrying { reason: String, delay_secs: u64 },
    /// It needs the vault for its credential; it reconnects after unlocking.
    WaitingForUnlock,
    /// Not running and not retrying. `reason` is `None` when the user stopped
    /// it, else why it gave up ("the server rejected the sign-in").
    Stopped { reason: Option<String> },
}

impl TunnelPhase {
    /// Still trying to run: anything but stopped.
    pub fn active(&self) -> bool {
        !matches!(self, Self::Stopped { .. })
    }
}

/// What a tunnel reports: its phase and its forwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TunnelReport {
    pub phase: TunnelPhase,
    pub forwards: Vec<ForwardStatus>,
}

impl TunnelReport {
    pub fn new(forwards: &[PortForward]) -> Self {
        Self {
            phase: TunnelPhase::Connecting,
            forwards: forwards.iter().cloned().map(ForwardStatus::new).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_forwards() {
        assert_eq!(
            PortForward::local(5433, "db.internal", 5432).validate(),
            Ok(())
        );
        assert_eq!(PortForward::local(8080, "::1", 80).validate(), Ok(()));
        assert_eq!(PortForward::socks(1080).validate(), Ok(()));
        let mut open = PortForward::local(8080, "web", 80);
        open.allow_others = true;
        assert_eq!(open.validate(), Ok(()));
        assert!(open.listens_for_others());
    }

    #[test]
    fn invalid_forwards() {
        assert_eq!(
            PortForward::local(0, "db", 5432).validate(),
            Err(ForwardError::LocalPortMissing)
        );
        assert_eq!(
            PortForward::local(5433, "  ", 5432).validate(),
            Err(ForwardError::DestinationHostMissing)
        );
        assert_eq!(
            PortForward::local(5433, "db internal", 5432).validate(),
            Err(ForwardError::DestinationHostInvalid)
        );
        assert_eq!(
            PortForward::local(5433, "db\n", 5432).validate(),
            Err(ForwardError::DestinationHostInvalid)
        );
        assert_eq!(
            PortForward::local(5433, "x".repeat(256), 5432).validate(),
            Err(ForwardError::DestinationHostInvalid)
        );
        assert_eq!(
            PortForward::local(5433, "db", 0).validate(),
            Err(ForwardError::DestinationPortMissing)
        );
        assert_eq!(
            PortForward::socks(0).validate(),
            Err(ForwardError::LocalPortMissing)
        );
        let mut s = PortForward::socks(1080);
        s.allow_others = true;
        assert_eq!(s.validate(), Err(ForwardError::SocksForOthers));
        assert!(!s.listens_for_others());
    }

    #[test]
    fn duplicate_ports_are_refused() {
        let list = [PortForward::local(8080, "a", 80), PortForward::socks(8080)];
        assert_eq!(
            validate_forwards(&list),
            Err(ForwardError::DuplicatePort(8080))
        );
        let list = [PortForward::local(8080, "a", 80), PortForward::socks(1080)];
        assert_eq!(validate_forwards(&list), Ok(()));
    }

    #[test]
    fn describe() {
        assert_eq!(
            PortForward::local(5433, "db.internal", 5432).describe(),
            "Local 5433 -> db.internal:5432"
        );
        assert_eq!(
            PortForward::local(8080, "fd00::1", 80).describe(),
            "Local 8080 -> [fd00::1]:80"
        );
        assert_eq!(PortForward::socks(1080).describe(), "SOCKS 1080");
    }

    #[test]
    fn allow_others_defaults_off() {
        let json = r#"{"kind":"Socks","local_port":1080}"#;
        let f: PortForward = serde_json::from_str(json).unwrap();
        assert_eq!(f, PortForward::socks(1080));
    }
}
