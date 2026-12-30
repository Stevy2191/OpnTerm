// SPDX-License-Identifier: GPL-3.0-or-later
//! Quick connect: `user@host:port` typed in the host search opens a
//! terminal at once, on a host that is not saved (**Save as host**
//! afterwards keeps it). A plain word stays a search: the text must have a
//! user, a port, a scheme, a dot or IPv6 brackets to count as an address.

use crate::ids::{CredentialId, HostId, WorkspaceId};
use crate::model::{Credential, CredentialChoice, CredentialKind, Host, HostSettings, Protocol};
use crate::order::OrderKey;

/// What was typed: who, where and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickTarget {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub protocol: Protocol,
}

impl QuickTarget {
    /// The target as text, the way it is typed: `root@10.0.0.5:2222`,
    /// `telnet://switch:23`, `root@[fd00::1]:22`. The quick host's name.
    pub fn text(&self) -> String {
        let scheme = match self.protocol {
            Protocol::Telnet => "telnet://",
            _ => "",
        };
        let user = self
            .user
            .as_deref()
            .map(|u| format!("{u}@"))
            .unwrap_or_default();
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let port = self.port.map(|p| format!(":{p}")).unwrap_or_default();
        format!("{scheme}{user}{host}{port}")
    }
}

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Reads `text` as an address, or `None` for a plain search.
pub fn parse(text: &str) -> Option<QuickTarget> {
    parse_inner(text, true)
}

/// Like [`parse`], but a bare host name (`nas`) counts too: the palette
/// offers "Connect to nas" below any saved host that matches.
pub fn parse_loose(text: &str) -> Option<QuickTarget> {
    parse_inner(text, false)
}

fn parse_inner(text: &str, strict: bool) -> Option<QuickTarget> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return None;
    }
    let (protocol, rest, scheme) = if let Some(r) = text.strip_prefix("ssh://") {
        (Protocol::Ssh, r, true)
    } else if let Some(r) = text.strip_prefix("telnet://") {
        (Protocol::Telnet, r, true)
    } else if text.contains("://") {
        return None;
    } else {
        (Protocol::Ssh, text, false)
    };
    let (user, at) = match rest.split_once('@') {
        Some((u, h)) => {
            if !name_ok(u) || h.contains('@') {
                return None;
            }
            (Some(u.to_string()), h)
        }
        None => (None, rest),
    };
    // [v6]:port, or name:port.
    let (host, port, v6) = if let Some(r) = at.strip_prefix('[') {
        let (h, after) = r.split_once(']')?;
        if h.is_empty()
            || !h
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        {
            return None;
        }
        let port = match after {
            "" => None,
            p => Some(p.strip_prefix(':')?),
        };
        (h, port, true)
    } else {
        match at.split_once(':') {
            Some((h, p)) => (h, Some(p), false),
            None => (at, None, false),
        }
    };
    if !v6 && !name_ok(host) {
        return None;
    }
    let port = match port {
        None => None,
        Some(p) => match p.parse::<u16>() {
            Ok(n) if n > 0 => Some(n),
            _ => return None,
        },
    };
    let looks_like_address = scheme || user.is_some() || port.is_some() || v6 || host.contains('.');
    (looks_like_address || !strict).then(|| QuickTarget {
        user,
        host: host.to_string(),
        port,
        protocol,
    })
}

/// What an address field was given beyond an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddressParts {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    /// Only when a scheme said so.
    pub protocol: Option<Protocol>,
}

/// Splits what was put in a host's address field, such as
/// `root@10.0.0.5:2222` or `ssh://nas`. `None` when it is only an address
/// (nothing to split) or not one that can be read.
pub fn parts(text: &str) -> Option<AddressParts> {
    let t = parse_loose(text)?;
    let scheme = text.contains("://");
    (t.user.is_some() || t.port.is_some() || scheme).then_some(AddressParts {
        protocol: scheme.then_some(t.protocol),
        user: t.user,
        host: t.host,
        port: t.port,
    })
}

/// The unsaved host for `t` in workspace `ws`. With a user, it asks for
/// the password (the user filled in); without one, the workspace's
/// default credential applies. The protocol's default port is not stored.
pub fn quick_host(t: &QuickTarget, ws: WorkspaceId) -> Host {
    let credential = match &t.user {
        Some(user) => CredentialChoice::Own(Box::new(Credential {
            notes: String::new(),
            id: CredentialId::new(),
            workspace: ws,
            name: user.clone(),
            username: user.clone(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: "".into(),
            },
        })),
        None => CredentialChoice::Inherit,
    };
    Host {
        id: HostId::new(),
        workspace: ws,
        folder: None,
        name: t.text(),
        protocol: t.protocol,
        address: t.host.clone(),
        port: t.port.filter(|p| Some(*p) != t.protocol.default_port()),
        order_key: OrderKey::first(),
        settings: HostSettings {
            credential,
            ..HostSettings::default()
        },
    }
}

/// The quick host as Save as host offers it: an unsaved password becomes
/// "Ask every time" (with its user), so nothing empty is stored.
pub fn saved_form(h: &Host) -> Host {
    let mut h = h.clone();
    if let CredentialChoice::Own(c) = &mut h.settings.credential
        && c.kind.secret_missing()
    {
        c.kind = CredentialKind::AskEveryTime;
    }
    h
}

/// The most recent quick-connect targets kept.
pub const MAX_RECENT: usize = 10;

/// Recent quick-connect targets, newest first, as typed text. Kept in a
/// small file on this computer only; never synced or backed up with the
/// settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recents(pub Vec<String>);

impl Recents {
    /// File name, next to the database.
    pub const FILE: &'static str = "recent-connections.json";

    /// Reads the file; a missing or broken one is an empty list.
    pub fn load(path: &std::path::Path) -> Recents {
        let list = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
            .unwrap_or_default();
        let mut r = Recents::default();
        for t in list.into_iter().rev() {
            r.add(&t);
        }
        r
    }

    /// Writes the file (best effort).
    pub fn save(&self, path: &std::path::Path) {
        if let Ok(t) = serde_json::to_string(&self.0) {
            let _ = std::fs::write(path, t);
        }
    }

    /// Puts `text` first, once, and keeps [`MAX_RECENT`].
    pub fn add(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.0.retain(|t| t != text);
        self.0.insert(0, text.to_string());
        self.0.truncate(MAX_RECENT);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}
