// SPDX-License-Identifier: GPL-3.0-or-later
//! Host editor glue: credential mode, inheritable text fields, the
//! inherited-credential card, and what a connection needs.

use std::fmt::Display;
use std::str::FromStr;

use opnterm_core::ids::{FolderId, WorkspaceId};
use opnterm_core::inherit::{
    EffectiveSettings, ResolvedCredential, Source, folder_chain, resolve, source_label,
};
use opnterm_core::jump::{JumpError, JumpHop, jump_chain};
use opnterm_core::model::{CredentialChoice, Host, Inheritable, Protocol, Workspace};
use opnterm_core::network::{Network, NetworkRoute, UseNetwork, network_route};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{KnownHostEntry, WorkspaceSnapshot};

use crate::credentials::{signs_in_with, username_hint};
use crate::forms::HostForm;

/// The host editor's credential choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialMode {
    Inherit,
    Saved,
    JustThisHost,
}

impl CredentialMode {
    pub const ALL: [CredentialMode; 3] = [
        CredentialMode::Inherit,
        CredentialMode::Saved,
        CredentialMode::JustThisHost,
    ];

    pub fn of(c: &CredentialChoice) -> Self {
        match c {
            CredentialChoice::Inherit => Self::Inherit,
            CredentialChoice::Saved(_) => Self::Saved,
            CredentialChoice::Own(_) => Self::JustThisHost,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Inherit => "Inherit from folder",
            Self::Saved => "Saved credential",
            Self::JustThisHost => "Just this host",
        }
    }
}

/// A number field holds something that is not an accepted number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidNumber;

/// Parses an inheritable field: empty text inherits.
pub fn parse_inheritable<T: FromStr>(text: &str) -> Result<Inheritable<T>, InvalidNumber> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(Inheritable::Inherit);
    }
    t.parse().map(Inheritable::Value).map_err(|_| InvalidNumber)
}

/// Text for an inheritable field: empty when inherited.
pub fn inheritable_text<T: Display>(v: &Inheritable<T>) -> String {
    match v {
        Inheritable::Inherit => String::new(),
        Inheritable::Value(v) => v.to_string(),
    }
}

/// Scrollback lines accepted by the editor.
pub const SCROLLBACK_RANGE: std::ops::RangeInclusive<u32> = 0..=1_000_000;
/// Terminal font sizes accepted by the editor (points).
pub const FONT_SIZE_RANGE: std::ops::RangeInclusive<f32> = 6.0..=72.0;

pub fn parse_scrollback(text: &str) -> Result<Inheritable<u32>, InvalidNumber> {
    match parse_inheritable::<u32>(text)? {
        Inheritable::Value(v) if !SCROLLBACK_RANGE.contains(&v) => Err(InvalidNumber),
        v => Ok(v),
    }
}

pub fn parse_font_size(text: &str) -> Result<Inheritable<f32>, InvalidNumber> {
    match parse_inheritable::<f32>(text)? {
        Inheritable::Value(v) if !FONT_SIZE_RANGE.contains(&v) => Err(InvalidNumber),
        v => Ok(v),
    }
}

/// The host as the form currently describes it, without validation, for
/// inheritance hints and "Test connection". An unparseable port falls back
/// to the protocol default.
pub fn preview_host(form: &HostForm, base: Option<&Host>, workspace: WorkspaceId) -> Host {
    Host {
        id: base.map_or_else(Default::default, |b| b.id),
        workspace,
        folder: form.folder,
        name: form.name.trim().to_string(),
        protocol: form.protocol,
        address: form.address.trim().to_string(),
        port: form.port.trim().parse::<u16>().ok().filter(|p| *p >= 1),
        order_key: base.map_or_else(OrderKey::first, |b| b.order_key.clone()),
        settings: form.settings.clone(),
    }
}

pub fn effective(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> EffectiveSettings {
    let chain = folder_chain(&snap.folders, host.folder);
    resolve(host, &chain, ws, &snap.credentials)
}

/// The card shown under "Inherit from folder".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialCard {
    pub title: String,
    pub detail: String,
    /// The folder it comes from, for "Edit folder".
    pub folder: Option<FolderId>,
}

/// What `host` would get if it inherited its credential.
pub fn inherited_credential_card(
    host: &Host,
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
) -> CredentialCard {
    let mut h = host.clone();
    h.settings.credential = CredentialChoice::Inherit;
    let e = effective(&h, snap, ws);
    let from = source_label(&e.credential.source, &snap.folders);
    let folder = match e.credential.source {
        Source::Folder(f) => Some(f),
        _ => None,
    };
    let (title, detail) = match &e.credential.value {
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => {
            let mut detail = from;
            if !c.username.is_empty() {
                detail.push_str(&format!(" \u{b7} user {}", c.username));
            }
            detail.push_str(&format!(" \u{b7} {}", signs_in_with(c)));
            (c.name.clone(), detail)
        }
        ResolvedCredential::AskEveryTime => {
            let title = match username_hint(&h, snap, ws) {
                Some(u) => format!("Ask every time (user {u})"),
                None => "Ask every time".into(),
            };
            (title, from)
        }
        ResolvedCredential::MissingSaved(_) => (
            "Missing credential".into(),
            format!("{from} \u{b7} the saved credential was deleted"),
        ),
    };
    CredentialCard {
        title,
        detail,
        folder,
    }
}

/// The WireGuard network a host's setting points at.
#[derive(Clone, Debug, PartialEq)]
pub enum NetworkPlan {
    /// No network: the host is reached directly.
    Direct,
    /// The setting names a network that was deleted: the host is reached
    /// directly, and the app says why ([`NetworkRoute::DELETED_NOTICE`]).
    Deleted,
    Through(Network),
}

/// Everything needed to open (or test) a connection to a host.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectPlan {
    pub host: Host,
    pub settings: EffectiveSettings,
    pub known_hosts: Vec<KnownHostEntry>,
    /// Prefill for the credentials prompt.
    pub username_hint: Option<String>,
    pub scrollback: u32,
    /// `None`: use the skin's terminal font size.
    pub font_size: Option<f32>,
    pub log_session: bool,
    /// SSH sessions start inside tmux.
    pub tmux: bool,
    /// Offer the SSH password at sudo prompts.
    pub sudo_autofill: bool,
    /// Collect Dashboard status and metrics.
    pub metrics: bool,
    /// The hosts to connect through, first hop first, or why not.
    pub jumps: Result<Vec<JumpHop>, JumpError>,
    /// The WireGuard network the first connection is set to go through.
    /// This device's key for it is not here: it is read when connecting.
    pub network: NetworkPlan,
}

impl ConnectPlan {
    /// How the first connection is made, then the jump hosts' names, first
    /// hop first ("SSH via Home (WireGuard), bastion"): "proxy command" when
    /// it runs through one, else the network's name when it goes through one
    /// ("Home (WireGuard) when away" when it may connect directly).
    pub fn via(&self) -> Vec<String> {
        let network = self.network().map(|n| match self.may_go_direct() {
            true => format!("{} (WireGuard) when away", n.name),
            false => format!("{} (WireGuard)", n.name),
        });
        self.via_with(network)
    }

    /// The first entry of [`via_used`](Self::via_used) when a network set
    /// to "Only when away" was not needed.
    pub const DIRECT: &str = "direct";

    /// [`via`](Self::via) once connected: the network when the first
    /// connection went through it (`through_network`, from
    /// `Opened::network`), [`DIRECT`](Self::DIRECT) when it was set but not
    /// needed.
    pub fn via_used(&self, through_network: bool) -> Vec<String> {
        let network = self.network().map(|n| match through_network {
            true => format!("{} (WireGuard)", n.name),
            false => Self::DIRECT.to_string(),
        });
        self.via_with(network)
    }

    /// Whether the first connection may be made directly although a network
    /// is set: "Only when away", and SSH (whose host key tells the right
    /// machine apart). Telnet always goes through the network.
    fn may_go_direct(&self) -> bool {
        let ssh = match self.jumps.as_ref().ok().and_then(|j| j.first()) {
            Some(_) => true,
            None => self.host.protocol == Protocol::Ssh,
        };
        ssh && self
            .network()
            .is_some_and(|n| n.use_when == UseNetwork::OnlyWhenAway)
    }

    fn via_with(&self, network: Option<String>) -> Vec<String> {
        let hops: Vec<&JumpHop> = self
            .jumps
            .as_ref()
            .map(|j| j.iter().collect())
            .unwrap_or_default();
        let first = match self.first_hop_command() {
            true => Some("proxy command".to_string()),
            false => network,
        };
        first
            .into_iter()
            .chain(hops.iter().map(|h| h.host.name.clone()))
            .collect()
    }

    /// Whether the first connection (to the host, or to its first jump
    /// host) runs a proxy command.
    fn first_hop_command(&self) -> bool {
        match self.jumps.as_ref().ok().and_then(|j| j.first()) {
            Some(h) => h.settings.proxy_command.value.is_some(),
            None => self.settings.proxy_command.value.is_some(),
        }
    }

    /// The network the first connection goes through: the host's network,
    /// unless a proxy command makes that connection (the command wins).
    /// With jump hosts, it carries the connection to the first one.
    pub fn network(&self) -> Option<&Network> {
        match &self.network {
            NetworkPlan::Through(n) if !self.first_hop_command() => Some(n),
            _ => None,
        }
    }
}

/// The jump hosts `host` would go through if saved as it is (its settings
/// may be unsaved edits), by name, first hop first.
pub fn jump_preview(
    host: &Host,
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
) -> Result<Vec<String>, JumpError> {
    let mut with = snap.clone();
    match with.hosts.iter_mut().find(|h| h.id == host.id) {
        Some(h) => *h = host.clone(),
        None => with.hosts.push(host.clone()),
    }
    let chain = jump_chain(host, &with.hosts, |h| {
        effective(h, &with, ws).jump_host.value
    })?;
    Ok(chain.into_iter().map(|h| h.name.clone()).collect())
}

/// The hosts to go through to reach `host`, each with its own settings.
pub fn jump_hops(
    host: &Host,
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
) -> Result<Vec<JumpHop>, JumpError> {
    let chain = jump_chain(host, &snap.hosts, |h| {
        effective(h, snap, ws).jump_host.value
    })?;
    Ok(chain
        .into_iter()
        .map(|h| JumpHop {
            host: h.clone(),
            settings: effective(h, snap, ws),
        })
        .collect())
}

pub fn connect_plan(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> ConnectPlan {
    let settings = effective(host, snap, ws);
    ConnectPlan {
        host: host.clone(),
        known_hosts: snap.known_hosts.clone(),
        username_hint: username_hint(host, snap, ws),
        scrollback: settings.scrollback.value,
        font_size: (settings.font_size.source != Source::App).then_some(settings.font_size.value),
        log_session: settings.log_session.value,
        tmux: settings.tmux.value,
        sudo_autofill: settings.sudo_autofill.value,
        metrics: settings.metrics.value,
        jumps: jump_hops(host, snap, ws),
        network: match network_route(settings.network.value, &snap.networks) {
            NetworkRoute::None => NetworkPlan::Direct,
            NetworkRoute::Deleted(_) => NetworkPlan::Deleted,
            NetworkRoute::Through(n) => NetworkPlan::Through(n.clone()),
        },
        settings,
    }
}

/// The host to save from a valid form. A new host, or one moved to another
/// folder, is placed after the last host of its (new) folder.
pub fn finalize_host(
    form: &HostForm,
    base: Option<&Host>,
    workspace: WorkspaceId,
    snap: &WorkspaceSnapshot,
) -> Result<Host, Vec<crate::forms::FieldError>> {
    let mut host = form.to_host(base, workspace)?;
    if base.is_none_or(|b| b.folder != host.folder) {
        host.order_key = crate::library::next_order_key(snap, host.folder, false);
    }
    Ok(host)
}

/// The proxy command choice in the host and folder editors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyMode {
    Inherit,
    /// No command: connect over the network.
    Off,
    Command,
}

impl ProxyMode {
    pub fn of(v: &Inheritable<Option<String>>) -> Self {
        match v {
            Inheritable::Inherit => Self::Inherit,
            Inheritable::Value(None) => Self::Off,
            Inheritable::Value(Some(_)) => Self::Command,
        }
    }
}

/// The proxy command setting from the editor's choice and text, or the
/// problem to show.
pub fn parse_proxy_command(
    mode: ProxyMode,
    text: &str,
) -> Result<Inheritable<Option<String>>, String> {
    match mode {
        ProxyMode::Inherit => Ok(Inheritable::Inherit),
        ProxyMode::Off => Ok(Inheritable::Value(None)),
        ProxyMode::Command => {
            opnterm_core::proxy::validate_proxy_command(text)
                .map_err(|e| format!("Proxy command: {e}."))?;
            Ok(Inheritable::Value(Some(text.trim().to_string())))
        }
    }
}

#[cfg(test)]
mod proxy_tests {
    use super::*;

    #[test]
    fn proxy_command_choices() {
        assert_eq!(
            parse_proxy_command(ProxyMode::Inherit, "x"),
            Ok(Inheritable::Inherit)
        );
        assert_eq!(
            parse_proxy_command(ProxyMode::Off, "x"),
            Ok(Inheritable::Value(None))
        );
        assert_eq!(
            parse_proxy_command(ProxyMode::Command, "  nc %h %p "),
            Ok(Inheritable::Value(Some("nc %h %p".into())))
        );
        assert_eq!(
            parse_proxy_command(ProxyMode::Command, " "),
            Err("Proxy command: enter the command.".into())
        );
        assert_eq!(
            ProxyMode::of(&Inheritable::Value(Some("nc".into()))),
            ProxyMode::Command
        );
    }
}
