// SPDX-License-Identifier: GPL-3.0-or-later
//! What a host is, beyond how to reach it (#103): tags, notes, a colour and
//! an icon, a parent host it is listed under (VMs under their hypervisor),
//! a sudo password, the features it offers, and the jump hosts after the
//! first. Synced with the host's settings, on the phone, the desktop and the
//! web page alike.
//!
//! Host-only: folders and the workspace don't pass any of it down, except
//! that a folder's own [`Look`] colours its row. Colours and icons are
//! stored by name, so a name another version doesn't know is shown as none
//! instead of making the host unreadable. Every field is always written,
//! empty or not: sync merges key by key and reads a missing key as a
//! version that doesn't know the field, so clearing must still write it.

use serde::{Deserialize, Serialize};

use crate::ids::HostId;
use crate::model::{Host, Protocol};
use crate::secret::Secret;

/// The most tags a host keeps, and the longest tag.
pub const MAX_TAGS: usize = 20;
pub const MAX_TAG_CHARS: usize = 40;

/// A host's or folder's colour (#103: a fixed set that reads well in light
/// and dark themes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Colour {
    Rust,
    Brass,
    Moss,
    Verdigris,
    Steel,
    Indigo,
    Plum,
    Slate,
}

impl Colour {
    pub const ALL: [Colour; 8] = [
        Colour::Rust,
        Colour::Brass,
        Colour::Moss,
        Colour::Verdigris,
        Colour::Steel,
        Colour::Indigo,
        Colour::Plum,
        Colour::Slate,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Colour::Rust => "rust",
            Colour::Brass => "brass",
            Colour::Moss => "moss",
            Colour::Verdigris => "verdigris",
            Colour::Steel => "steel",
            Colour::Indigo => "indigo",
            Colour::Plum => "plum",
            Colour::Slate => "slate",
        }
    }

    pub fn from_key(key: &str) -> Option<Colour> {
        Colour::ALL.into_iter().find(|c| c.key() == key)
    }

    /// The name shown in the chooser.
    pub fn title(self) -> &'static str {
        match self {
            Colour::Rust => "Rust",
            Colour::Brass => "Brass",
            Colour::Moss => "Moss",
            Colour::Verdigris => "Verdigris",
            Colour::Steel => "Steel",
            Colour::Indigo => "Indigo",
            Colour::Plum => "Plum",
            Colour::Slate => "Slate",
        }
    }

    /// The colour as `0xRRGGBB`, the same on every app.
    pub fn rgb(self) -> u32 {
        match self {
            Colour::Rust => 0xC2491D,
            Colour::Brass => 0xC98A2B,
            Colour::Moss => 0x6E8F3A,
            Colour::Verdigris => 0x3F9D8F,
            Colour::Steel => 0x5B7FA6,
            Colour::Indigo => 0x5A5FC8,
            Colour::Plum => 0x8C5A9E,
            Colour::Slate => 0x6B7280,
        }
    }
}

/// A host's or folder's icon: what kind of machine it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Server,
    Vm,
    Router,
    Switch,
    Firewall,
    Nas,
    Desktop,
    Laptop,
    Pi,
    Cloud,
    Container,
    Database,
}

impl Icon {
    pub const ALL: [Icon; 12] = [
        Icon::Server,
        Icon::Vm,
        Icon::Router,
        Icon::Switch,
        Icon::Firewall,
        Icon::Nas,
        Icon::Desktop,
        Icon::Laptop,
        Icon::Pi,
        Icon::Cloud,
        Icon::Container,
        Icon::Database,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Icon::Server => "server",
            Icon::Vm => "vm",
            Icon::Router => "router",
            Icon::Switch => "switch",
            Icon::Firewall => "firewall",
            Icon::Nas => "nas",
            Icon::Desktop => "desktop",
            Icon::Laptop => "laptop",
            Icon::Pi => "pi",
            Icon::Cloud => "cloud",
            Icon::Container => "container",
            Icon::Database => "database",
        }
    }

    pub fn from_key(key: &str) -> Option<Icon> {
        Icon::ALL.into_iter().find(|i| i.key() == key)
    }

    /// The icon as SVG path data on a 16 × 16 grid, drawn as 1.25-wide
    /// strokes with no fill: the same drawing on every app.
    pub fn svg_path(self) -> &'static str {
        match self {
            Icon::Server => {
                "M1.5 2L14.5 2L14.5 7L1.5 7ZM1.5 9L14.5 9L14.5 14L1.5 14ZM3.5 4.5L6 4.5M3.5 11.5L6 11.5M12.6 4.5L12.52 4.8L12.3 5.02L12 5.1L11.7 5.02L11.48 4.8L11.4 4.5L11.48 4.2L11.7 3.98L12 3.9L12.3 3.98L12.52 4.2L12.6 4.5ZM12.6 11.5L12.52 11.8L12.3 12.02L12 12.1L11.7 12.02L11.48 11.8L11.4 11.5L11.48 11.2L11.7 10.98L12 10.9L12.3 10.98L12.52 11.2L12.6 11.5Z"
            }
            Icon::Vm => "M1.5 2L14.5 2L14.5 14L1.5 14ZM4 4.5L12 4.5L12 11.5L4 11.5ZM4 8L12 8",
            Icon::Router => {
                "M14.75 8L14.52 9.75L13.85 11.38L12.77 12.77L11.38 13.85L9.75 14.52L8 14.75L6.25 14.52L4.63 13.85L3.23 12.77L2.15 11.38L1.48 9.75L1.25 8L1.48 6.25L2.15 4.63L3.23 3.23L4.62 2.15L6.25 1.48L8 1.25L9.75 1.48L11.38 2.15L12.77 3.23L13.85 4.62L14.52 6.25ZM2.75 8L6.25 8M4.75 6.5L6.25 8L4.75 9.5M13.25 8L9.75 8M11.25 6.5L9.75 8L11.25 9.5M8 6.25L8 2.75M6.5 4.25L8 2.75L9.5 4.25M8 9.75L8 13.25M6.5 11.75L8 13.25L9.5 11.75"
            }
            Icon::Switch => {
                "M1.25 2.5L14.75 2.5L14.75 13.5L1.25 13.5ZM3.5 6L12.5 6M10.75 4.25L12.5 6L10.75 7.75M12.5 10L3.5 10M5.25 8.25L3.5 10L5.25 11.75"
            }
            Icon::Firewall => {
                "M1.5 3L14.5 3L14.5 13L1.5 13ZM1.5 6.33L14.5 6.33M1.5 9.67L14.5 9.67M8 3L8 6.33M5 6.33L5 9.67M11 6.33L11 9.67M8 9.67L8 13"
            }
            Icon::Nas => {
                "M3.5 1.5L12.5 1.5L12.5 14.5L3.5 14.5ZM5.5 4.5L10.5 4.5M5.5 7L10.5 7M9 11L8.87 11.5L8.5 11.87L8 12L7.5 11.87L7.13 11.5L7 11L7.13 10.5L7.5 10.13L8 10L8.5 10.13L8.87 10.5L9 11Z"
            }
            Icon::Desktop => {
                "M1.5 2L14.5 2L14.5 11L1.5 11ZM8 11L8 14M5 14L11 14M5.5 4L10.5 4L10.5 9L5.5 9ZM8 4L8 9M5.5 6.5L10.5 6.5"
            }
            Icon::Laptop => "M2.5 3L13.5 3L13.5 10L2.5 10ZM2.5 10L0.75 13L15.25 13L13.5 10Z",
            Icon::Pi => {
                "M1.5 3L14.5 3L14.5 13L1.5 13ZM5.5 6L10.5 6L10.5 10.5L5.5 10.5ZM3.5 3L3.5 1.5M6.5 3L6.5 1.5M9.5 3L9.5 1.5M12.5 3L12.5 1.5"
            }
            Icon::Cloud => {
                "M4 12.5L2 11.5L1.5 9.5L2.75 7.75L4.5 7.25L5.5 4.75L8 3.5L10.5 4.25L11.75 6.5L13.75 7.25L14.75 9.25L14 11.5L12 12.5Z"
            }
            Icon::Container => {
                "M8 1.5L14.5 4.75L14.5 11.25L8 14.5L1.5 11.25L1.5 4.75ZM1.5 4.75L8 8L14.5 4.75M8 8L8 14.5"
            }
            Icon::Database => {
                "M14 3.75L13.54 4.61L12.24 5.34L10.3 5.83L8 6L5.7 5.83L3.76 5.34L2.46 4.61L2 3.75L2.46 2.89L3.76 2.16L5.7 1.67L8 1.5L10.3 1.67L12.24 2.16L13.54 2.89L14 3.75M2 3.75L2 12.25M14 3.75L14 12.25M14 12.25L13.88 12.69L13.54 13.11L12.99 13.5L12.24 13.84L11.33 14.12L10.3 14.33L9.17 14.46L8 14.5L6.83 14.46L5.7 14.33L4.67 14.12L3.76 13.84L3.01 13.5L2.46 13.11L2.12 12.69L2 12.25M14 8L13.88 8.44L13.54 8.86L12.99 9.25L12.24 9.59L11.33 9.87L10.3 10.08L9.17 10.21L8 10.25L6.83 10.21L5.7 10.08L4.67 9.87L3.76 9.59L3.01 9.25L2.46 8.86L2.12 8.44L2 8"
            }
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Icon::Server => "Server",
            Icon::Vm => "Virtual machine",
            Icon::Router => "Router",
            Icon::Switch => "Switch",
            Icon::Firewall => "Firewall",
            Icon::Nas => "NAS",
            Icon::Desktop => "Desktop",
            Icon::Laptop => "Laptop",
            Icon::Pi => "Raspberry Pi",
            Icon::Cloud => "Cloud",
            Icon::Container => "Container",
            Icon::Database => "Database",
        }
    }
}

/// A colour and an icon, each stored by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    #[serde(default)]
    colour: Option<String>,
    #[serde(default)]
    icon: Option<String>,
}

impl Look {
    pub fn new(colour: Option<Colour>, icon: Option<Icon>) -> Look {
        Look {
            colour: colour.map(|c| c.key().to_string()),
            icon: icon.map(|i| i.key().to_string()),
        }
    }

    /// `None` when none is set, or this version doesn't know it.
    pub fn colour(&self) -> Option<Colour> {
        self.colour.as_deref().and_then(Colour::from_key)
    }

    pub fn icon(&self) -> Option<Icon> {
        self.icon.as_deref().and_then(Icon::from_key)
    }

    pub fn is_empty(&self) -> bool {
        self.colour.is_none() && self.icon.is_none()
    }
}

/// A feature a host offers: its pill on the host's row, and its action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feature {
    Terminal,
    Files,
    Tmux,
    Tunnels,
    /// The Services tool (#107): systemd services.
    Services,
    /// The Docker tool (#106).
    Docker,
    /// Host Metrics (#109): on for SSH hosts unless turned off.
    Metrics,
}

impl Feature {
    pub const ALL: [Feature; 7] = [
        Feature::Terminal,
        Feature::Files,
        Feature::Tmux,
        Feature::Tunnels,
        Feature::Services,
        Feature::Docker,
        Feature::Metrics,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Feature::Terminal => "terminal",
            Feature::Files => "files",
            Feature::Tmux => "tmux",
            Feature::Tunnels => "tunnels",
            Feature::Services => "services",
            Feature::Docker => "docker",
            Feature::Metrics => "metrics",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Feature::Terminal => "Terminal",
            Feature::Files => "Files",
            Feature::Tmux => "tmux",
            Feature::Tunnels => "Tunnels",
            Feature::Services => "Services",
            Feature::Docker => "Docker",
            Feature::Metrics => "Metrics",
        }
    }

    /// What the switch is for, where that is not plain: Metrics only
    /// decides which hosts the phone's Host Metrics lists (#109); the
    /// desktop and the web page show every host's metrics.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Feature::Metrics => Some("the phone's Host Metrics list"),
            _ => None,
        }
    }

    /// Whether the protocol can offer it at all (Telnet has a terminal only).
    pub fn possible(self, protocol: Protocol) -> bool {
        match self {
            Feature::Terminal => true,
            Feature::Files
            | Feature::Tmux
            | Feature::Tunnels
            | Feature::Services
            | Feature::Docker
            | Feature::Metrics => protocol == Protocol::Ssh,
        }
    }
}

/// The Features switches (#103). `None` follows what the host has (see
/// [`Features::shown`]); a switch the user set is kept. Off only hides the
/// pill and the action: nothing else changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Features {
    #[serde(default)]
    pub terminal: Option<bool>,
    #[serde(default)]
    pub files: Option<bool>,
    #[serde(default)]
    pub tmux: Option<bool>,
    #[serde(default)]
    pub tunnels: Option<bool>,
    /// Off unless turned on (#107).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub services: Option<bool>,
    /// Off unless turned on (#106).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker: Option<bool>,
    /// On for SSH unless turned off (#109).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<bool>,
}

/// What a host has, for [`Features::shown`]'s defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostHas {
    pub protocol: Protocol,
    /// Start in tmux is on.
    pub tmux: bool,
    /// It has port forwards.
    pub forwards: bool,
}

impl Features {
    pub fn get(&self, f: Feature) -> Option<bool> {
        match f {
            Feature::Terminal => self.terminal,
            Feature::Files => self.files,
            Feature::Tmux => self.tmux,
            Feature::Tunnels => self.tunnels,
            Feature::Services => self.services,
            Feature::Docker => self.docker,
            Feature::Metrics => self.metrics,
        }
    }

    pub fn set(&mut self, f: Feature, on: Option<bool>) {
        match f {
            Feature::Terminal => self.terminal = on,
            Feature::Files => self.files = on,
            Feature::Tmux => self.tmux = on,
            Feature::Tunnels => self.tunnels = on,
            Feature::Services => self.services = on,
            Feature::Docker => self.docker = on,
            Feature::Metrics => self.metrics = on,
        }
    }

    /// Whether feature `f` shows, as set or else derived: Terminal on,
    /// Files and Metrics on for SSH, tmux on when Start in tmux is, Tunnels on when the
    /// host has forwards. Never for a protocol that can't offer it.
    pub fn shows(&self, f: Feature, has: HostHas) -> bool {
        if !f.possible(has.protocol) {
            return false;
        }
        self.get(f).unwrap_or(match f {
            Feature::Terminal | Feature::Files | Feature::Metrics => true,
            Feature::Tmux => has.tmux,
            Feature::Tunnels => has.forwards,
            Feature::Services | Feature::Docker => false,
        })
    }

    /// The pills of a host's row, in order.
    pub fn shown(&self, has: HostHas) -> Vec<Feature> {
        Feature::ALL
            .into_iter()
            .filter(|f| self.shows(*f, has))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        *self == Features::default()
    }
}

/// Everything above, as stored in a host's settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostAbout {
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub look: Look,
    /// Listed under this host instead of in a folder (#103 nesting). The
    /// host keeps its folder; lists show it under the parent while the
    /// parent exists in the same workspace.
    #[serde(default)]
    pub parent: Option<HostId>,
    /// Typed into sudo prompts instead of the login password (for hosts
    /// that sign in with a key). Stripped from plain exports.
    #[serde(default)]
    pub sudo_password: Option<Secret>,
    #[serde(default)]
    pub features: Features,
    /// Services pinned to the top of the Services tool (#107), by unit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_services: Vec<String>,
    /// Jump hosts after the first ("Connect through" is the first), in
    /// order: the connection goes through the first, then these, then the
    /// host. An older version sees only the first.
    #[serde(default)]
    pub then_through: Vec<HostId>,
    /// Connect from: Automatic (#103). A device that reaches the host (or
    /// its first jump host) connects by itself, and only one that can't
    /// uses a session on the server. Off: as `HostSettings::route` says.
    /// The web page, which reaches hosts through the server anyway, takes
    /// it as This device (the relay, end to end).
    #[serde(default)]
    pub automatic: bool,
    /// The folder Files opens in on this host (#103); `None`: the home
    /// folder.
    #[serde(default)]
    pub files_path: Option<String>,
    /// The terminal theme this host's terminals use (#112): a built-in
    /// skin or theme key, or `user:<id>`; `None`: the app's.
    #[serde(default)]
    pub terminal_theme: Option<String>,
}

/// `text`'s tags as kept: trimmed, without a leading `#`, at most
/// [`MAX_TAG_CHARS`] each, the first spelling of each (case aside), at most
/// [`MAX_TAGS`].
pub fn clean_tags<'a>(tags: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim().trim_start_matches('#').trim();
        if t.is_empty() {
            continue;
        }
        let t: String = t.chars().take(MAX_TAG_CHARS).collect();
        if out.iter().any(|o| o.eq_ignore_ascii_case(&t)) {
            continue;
        }
        out.push(t);
        if out.len() == MAX_TAGS {
            break;
        }
    }
    out
}

/// Whether a host with `tags` matches tag `wanted` (case aside).
pub fn has_tag(tags: &[String], wanted: &str) -> bool {
    tags.iter().any(|t| t.eq_ignore_ascii_case(wanted.trim()))
}

/// A row's colour, icon and tags (#103).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowLook {
    pub colour: Option<Colour>,
    pub icon: Option<Icon>,
    pub tags: Vec<String>,
}

impl RowLook {
    pub fn of(about: &HostAbout) -> RowLook {
        RowLook {
            colour: about.look.colour(),
            icon: about.look.icon(),
            tags: about.tags.clone(),
        }
    }
}

/// The host `h` is listed under, if it is (#103): its parent, when that
/// is in the same workspace and the parents don't go round in a circle.
pub fn parent_of_host(h: &Host, hosts: &[Host]) -> Option<HostId> {
    let first = h.settings.about.parent.filter(|p| *p != h.id)?;
    let mut cur = Some(first);
    for _ in 0..=hosts.len().min(64) {
        let Some(id) = cur else {
            return Some(first);
        };
        if id == h.id {
            return None;
        }
        cur = hosts
            .iter()
            .find(|x| x.id == id)
            .map(|x| x.settings.about.parent)?;
    }
    None
}

/// Whether host `me` may be listed under `candidate`: not itself, nor a
/// host listed under it (at any depth).
pub fn can_list_under(me: HostId, candidate: &Host, hosts: &[Host]) -> bool {
    let mut cur = Some(candidate.id);
    for _ in 0..=hosts.len().min(64) {
        match cur {
            None => return true,
            Some(id) if id == me => return false,
            Some(id) => {
                cur = hosts
                    .iter()
                    .find(|x| x.id == id)
                    .and_then(|x| x.settings.about.parent)
            }
        }
    }
    false
}

/// Whether host `h` matches a list's filter (lower case): its name, its
/// address or a tag; "#tag" (or "tag:x") matches tags only, from their
/// start. The same on every app.
pub fn host_matches(h: &Host, needle: &str) -> bool {
    let tags = &h.settings.about.tags;
    if let Some(t) = needle
        .strip_prefix('#')
        .or_else(|| needle.strip_prefix("tag:"))
    {
        let t = t.trim();
        return tags.iter().any(|x| x.to_lowercase().starts_with(t));
    }
    h.name.to_lowercase().contains(needle)
        || h.address.to_lowercase().contains(needle)
        || tags.iter().any(|x| x.to_lowercase().contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(name: &str) -> Host {
        Host {
            id: HostId::new(),
            workspace: crate::ids::WorkspaceId::new(),
            folder: None,
            name: name.into(),
            protocol: Protocol::Ssh,
            address: format!("{name}.lan"),
            port: None,
            order_key: crate::order::OrderKey::first(),
            settings: Default::default(),
        }
    }

    #[test]
    fn listing_under_never_makes_a_circle_and_tags_filter() {
        let pve = host("pve");
        let mut vm = host("vm");
        let mut inner = host("inner");
        vm.settings.about.parent = Some(pve.id);
        inner.settings.about.parent = Some(vm.id);
        vm.settings.about.tags = vec!["Prod".into()];
        let hosts = vec![pve.clone(), vm.clone(), inner.clone()];
        assert!(can_list_under(vm.id, &pve, &hosts));
        // pve can't go under vm or inner (both under it), nor under itself.
        assert!(!can_list_under(pve.id, &vm, &hosts));
        assert!(!can_list_under(pve.id, &inner, &hosts));
        assert!(!can_list_under(pve.id, &pve, &hosts));
        assert_eq!(parent_of_host(&inner, &hosts), Some(vm.id));
        assert_eq!(parent_of_host(&pve, &hosts), None);
        assert!(host_matches(&vm, "#pro"));
        assert!(host_matches(&vm, "tag:prod"));
        assert!(!host_matches(&vm, "#rod"));
        assert!(host_matches(&vm, "rod"));
        assert!(host_matches(&vm, "vm.lan"));
        assert!(!host_matches(&pve, "#prod"));
        for i in Icon::ALL {
            assert!(i.svg_path().starts_with('M'), "{}", i.key());
        }
    }

    #[test]
    fn keys_round_trip_and_unknown_names_read_as_none() {
        for c in Colour::ALL {
            assert_eq!(Colour::from_key(c.key()), Some(c));
        }
        for i in Icon::ALL {
            assert_eq!(Icon::from_key(i.key()), Some(i));
        }
        let look: Look = serde_json::from_str(r#"{"colour":"ultraviolet","icon":"nas"}"#).unwrap();
        assert_eq!(look.colour(), None);
        assert_eq!(look.icon(), Some(Icon::Nas));
    }

    #[test]
    fn features_follow_the_host_until_set() {
        let ssh = HostHas {
            protocol: Protocol::Ssh,
            tmux: false,
            forwards: true,
        };
        let mut f = Features::default();
        assert_eq!(
            f.shown(ssh),
            vec![
                Feature::Terminal,
                Feature::Files,
                Feature::Tunnels,
                Feature::Metrics
            ]
        );
        f.set(Feature::Files, Some(false));
        f.set(Feature::Tmux, Some(true));
        // Metrics is on for SSH until turned off (#109).
        f.set(Feature::Metrics, Some(false));
        assert_eq!(
            f.shown(ssh),
            vec![Feature::Terminal, Feature::Tmux, Feature::Tunnels]
        );
        // Only a switch that was set is written, so older versions read the
        // record as before.
        let json = serde_json::to_value(&f).unwrap();
        assert_eq!(json["metrics"], false);
        let plain = serde_json::to_value(Features::default()).unwrap();
        assert!(plain.get("metrics").is_none());
        let telnet = HostHas {
            protocol: Protocol::Telnet,
            ..ssh
        };
        assert_eq!(f.shown(telnet), vec![Feature::Terminal]);
    }

    #[test]
    fn tags_are_cleaned() {
        let t = clean_tags(["  prod ", "#web", "Prod", "", "web"]);
        assert_eq!(t, vec!["prod", "web"]);
        assert!(has_tag(&t, "PROD"));
        let many: Vec<String> = (0..30).map(|i| format!("t{i}")).collect();
        assert_eq!(clean_tags(many.iter().map(String::as_str)).len(), MAX_TAGS);
    }

    #[test]
    fn every_field_is_written_and_an_old_record_reads_as_empty() {
        let json = serde_json::to_value(HostAbout::default()).unwrap();
        for key in [
            "tags",
            "notes",
            "look",
            "parent",
            "sudo_password",
            "features",
            "then_through",
            "automatic",
        ] {
            assert!(json.get(key).is_some(), "{key} not written");
        }
        assert_eq!(
            json["look"],
            serde_json::json!({"colour": null, "icon": null})
        );
        let old: HostAbout = serde_json::from_str("{}").unwrap();
        assert_eq!(old, HostAbout::default());
    }
}
