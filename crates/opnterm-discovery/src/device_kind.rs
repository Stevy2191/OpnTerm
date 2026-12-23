// SPDX-License-Identifier: GPL-3.0-or-later
//! What a discovered device is: its type ([`DeviceKind`]) and OS, guessed
//! from what the scan learned about it ([`Signals`]) with a rule table, and
//! the user's own name and type for it ([`DeviceOverrides`]).
//!
//! - **Rules** are data: `data/device-rules.toml`, built into the app. Each
//!   rule has matchers (manufacturer, open ports, Bonjour service types,
//!   UPnP device type, SSH / HTTP / SNMP banners, names, ping TTL), all of
//!   which must hold, and adds its weight to a type and/or an OS. Weights
//!   can be negative.
//! - **The guess** ([`identify`]): the type with the highest score wins;
//!   the confidence comes from the score and its margin over the runner-up;
//!   below the thresholds it is [`DeviceKind::Unknown`]. The rules that
//!   decided it are kept as the "why".
//! - **Overrides**: the user's name and type for a device, keyed by MAC
//!   (or IP when there is none). They win over the guess everywhere. For
//!   now they live for the session; the shape is what the remembered
//!   device inventory (part 5 of the discovery plan) will store.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::OnceLock;

use regex::{Regex, RegexBuilder};
use serde::Deserialize;

/// The rule table built into the app.
pub const RULES_TOML: &str = include_str!("../data/device-rules.toml");
/// The most memory one rule's compiled regex may use.
const REGEX_SIZE_LIMIT: usize = 256 * 1024;
/// The longest regex source accepted.
const MAX_PATTERN: usize = 512;
/// The most rules a table may have.
const MAX_RULES: usize = 2000;
/// The longest text matched against a rule (longer signals are cut).
const MAX_SIGNAL: usize = 512;

// --- Types --------------------------------------------------------------

/// What kind of device it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DeviceKind {
    Router,
    Switch,
    AccessPoint,
    Firewall,
    Printer,
    Nas,
    Camera,
    Phone,
    Tablet,
    Mac,
    WindowsPc,
    LinuxServer,
    VirtualMachine,
    MediaPlayer,
    SmartHome,
    GameConsole,
    /// Runs virtual machines (Proxmox, ESXi); one of those is a
    /// [`DeviceKind::VirtualMachine`], whatever it runs.
    Hypervisor,
    Ups,
    #[default]
    Unknown,
}

impl DeviceKind {
    /// Every type, in menu order (Unknown last).
    pub const ALL: [DeviceKind; 19] = [
        DeviceKind::Router,
        DeviceKind::Switch,
        DeviceKind::AccessPoint,
        DeviceKind::Firewall,
        DeviceKind::Printer,
        DeviceKind::Nas,
        DeviceKind::Camera,
        DeviceKind::Phone,
        DeviceKind::Tablet,
        DeviceKind::Mac,
        DeviceKind::WindowsPc,
        DeviceKind::LinuxServer,
        DeviceKind::VirtualMachine,
        DeviceKind::MediaPlayer,
        DeviceKind::SmartHome,
        DeviceKind::GameConsole,
        DeviceKind::Hypervisor,
        DeviceKind::Ups,
        DeviceKind::Unknown,
    ];

    /// The key in the rule file and in stored data.
    pub fn key(self) -> &'static str {
        match self {
            DeviceKind::Router => "router",
            DeviceKind::Switch => "switch",
            DeviceKind::AccessPoint => "access_point",
            DeviceKind::Firewall => "firewall",
            DeviceKind::Printer => "printer",
            DeviceKind::Nas => "nas",
            DeviceKind::Camera => "camera",
            DeviceKind::Phone => "phone",
            DeviceKind::Tablet => "tablet",
            DeviceKind::Mac => "mac",
            DeviceKind::WindowsPc => "windows_pc",
            DeviceKind::LinuxServer => "linux_server",
            DeviceKind::VirtualMachine => "virtual_machine",
            DeviceKind::MediaPlayer => "media_player",
            DeviceKind::SmartHome => "smart_home",
            DeviceKind::GameConsole => "game_console",
            DeviceKind::Hypervisor => "hypervisor",
            DeviceKind::Ups => "ups",
            DeviceKind::Unknown => "unknown",
        }
    }

    pub fn from_key(k: &str) -> Option<DeviceKind> {
        DeviceKind::ALL.into_iter().find(|t| t.key() == k)
    }

    /// For the table and menus: "Access point", "Unknown device".
    pub fn label(self) -> &'static str {
        match self {
            DeviceKind::Router => "Router",
            DeviceKind::Switch => "Switch",
            DeviceKind::AccessPoint => "Access point",
            DeviceKind::Firewall => "Firewall",
            DeviceKind::Printer => "Printer",
            DeviceKind::Nas => "NAS",
            DeviceKind::Camera => "Camera",
            DeviceKind::Phone => "Phone",
            DeviceKind::Tablet => "Tablet",
            DeviceKind::Mac => "Mac",
            DeviceKind::WindowsPc => "Windows PC",
            DeviceKind::LinuxServer => "Linux server",
            DeviceKind::VirtualMachine => "Virtual machine",
            DeviceKind::MediaPlayer => "TV / media player",
            DeviceKind::SmartHome => "Smart-home device",
            DeviceKind::GameConsole => "Game console",
            DeviceKind::Hypervisor => "Hypervisor",
            DeviceKind::Ups => "UPS",
            DeviceKind::Unknown => "Unknown device",
        }
    }

    /// Routers, switches, access points and firewalls.
    pub fn is_network_gear(self) -> bool {
        matches!(
            self,
            DeviceKind::Router
                | DeviceKind::Switch
                | DeviceKind::AccessPoint
                | DeviceKind::Firewall
        )
    }
}

// --- Signals ------------------------------------------------------------

/// What the scan learned about a device that tells what it is. All text
/// comes from the device or the network and is untrusted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Signals<'a> {
    /// The manufacturer from the MAC address (IEEE registry).
    pub vendor: Option<&'a str>,
    /// The MAC address is a randomised (private) one.
    pub private_mac: bool,
    /// The manufacturer its UPnP description gives.
    pub upnp_manufacturer: Option<&'a str>,
    /// Its UPnP model.
    pub upnp_model: Option<&'a str>,
    /// Its UPnP device type (`urn:schemas-upnp-org:device:MediaRenderer:1`).
    pub upnp_type: Option<&'a str>,
    /// The model it announces over Bonjour (`MacBookPro18,3`).
    pub device_model: Option<&'a str>,
    /// The OS version it announces over Bonjour (`15.1`), shown with an
    /// Apple OS (#55).
    pub os_version: Option<&'a str>,
    /// Open TCP ports.
    pub open_ports: &'a [u16],
    /// Bonjour service types (`_airplay._tcp`).
    pub services: &'a [String],
    /// Every name: Bonjour, UPnP, NetBIOS, SNMP, DNS and host names.
    pub names: Vec<&'a str>,
    /// The SSH version line.
    pub ssh: Option<&'a str>,
    /// `Server` headers of its web servers.
    pub http_server: Vec<&'a str>,
    /// Page titles and login realms of its web servers.
    pub http_title: Vec<&'a str>,
    /// The OS its SMB server names (not read yet).
    pub smb_os: Option<&'a str>,
    /// Its SNMP `sysDescr`.
    pub sys_descr: Option<&'a str>,
    /// The TTL of its ping reply.
    pub ttl: Option<u8>,
    /// It is one of this computer's default gateways.
    pub gateway: bool,
    /// Its SNMP says it forwards traffic (`ipForwarding` is 1).
    pub forwards: bool,
}

// --- Rules --------------------------------------------------------------

/// The rule file as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRules {
    settings: RawSettings,
    #[serde(default)]
    rule: Vec<RawRule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSettings {
    /// A type needs at least this score.
    min_score: i32,
    /// ... and at least this confidence (percent).
    min_confidence: u8,
    /// An OS needs at least this score.
    min_os_score: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    #[serde(rename = "type")]
    kind: Option<String>,
    os: Option<String>,
    os_detail: Option<String>,
    weight: i32,
    os_weight: Option<i32>,
    why: Option<String>,
    // Matchers: all given must hold.
    vendor: Option<String>,
    private_mac: Option<bool>,
    port: Option<u16>,
    ports: Option<Vec<u16>>,
    any_port: Option<Vec<u16>>,
    only_ports: Option<Vec<u16>>,
    service: Option<String>,
    upnp: Option<String>,
    model: Option<String>,
    device_model: Option<String>,
    no_service: Option<String>,
    no_ports: Option<Vec<u16>>,
    name: Option<String>,
    ssh: Option<String>,
    http_server: Option<String>,
    http_title: Option<String>,
    smb: Option<String>,
    sys_descr: Option<String>,
    ttl: Option<[u8; 2]>,
    gateway: Option<bool>,
    forwards: Option<bool>,
}

/// Where a text matcher looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Vendor,
    Service,
    Upnp,
    Model,
    DeviceModel,
    Name,
    Ssh,
    HttpServer,
    HttpTitle,
    Smb,
    SysDescr,
}

impl Field {
    /// The first of this field's values for which `f` gives something.
    fn find_map<'a, R>(self, s: &Signals<'a>, f: impl FnMut(&'a str) -> Option<R>) -> Option<R> {
        match self {
            Field::Vendor => s.vendor.into_iter().chain(s.upnp_manufacturer).find_map(f),
            Field::Service => s.services.iter().map(String::as_str).find_map(f),
            Field::Upnp => s.upnp_type.into_iter().find_map(f),
            Field::Model => s.upnp_model.into_iter().find_map(f),
            Field::DeviceModel => s.device_model.into_iter().find_map(f),
            Field::Name => s.names.iter().copied().find_map(f),
            Field::Ssh => s.ssh.into_iter().find_map(f),
            Field::HttpServer => s.http_server.iter().copied().find_map(f),
            Field::HttpTitle => s.http_title.iter().copied().find_map(f),
            Field::Smb => s.smb_os.into_iter().find_map(f),
            Field::SysDescr => s.sys_descr.into_iter().find_map(f),
        }
    }

    /// How the matched text is shown in the "why".
    fn describe(self, matched: &str) -> String {
        match self {
            Field::Vendor => format!("{matched} (manufacturer)"),
            Field::Service => matched
                .trim_end_matches("._tcp")
                .trim_end_matches("._udp")
                .to_string(),
            Field::Upnp => format!("UPnP {matched}"),
            Field::Model | Field::DeviceModel => format!("model \u{201c}{matched}\u{201d}"),
            Field::Name => format!("name \u{201c}{matched}\u{201d}"),
            Field::Ssh => format!("SSH \u{201c}{matched}\u{201d}"),
            Field::HttpServer => format!("web server \u{201c}{matched}\u{201d}"),
            Field::HttpTitle => format!("web page \u{201c}{matched}\u{201d}"),
            Field::Smb => format!("SMB \u{201c}{matched}\u{201d}"),
            Field::SysDescr => format!("SNMP \u{201c}{matched}\u{201d}"),
        }
    }
}

#[derive(Clone, Debug)]
enum Matcher {
    Text(Field, Regex),
    /// None of the field's values matches.
    NotText(Field, Regex),
    PrivateMac(bool),
    /// Every one of these ports is open.
    Ports(Vec<u16>),
    /// At least one of these ports is open.
    AnyPort(Vec<u16>),
    /// Some ports are open, and all of them are among these.
    OnlyPorts(Vec<u16>),
    /// None of these ports is open.
    NoPorts(Vec<u16>),
    Ttl(u8, u8),
    Gateway(bool),
    Forwards(bool),
}

impl Matcher {
    /// What made it match, for the "why"; `None` when it does not match.
    fn check(&self, s: &Signals) -> Option<String> {
        match self {
            Matcher::Text(field, re) => field.find_map(s, |v| {
                let v = cut(v, MAX_SIGNAL);
                re.find(v).map(|m| {
                    // A model is shown whole (`MacBookPro18,3`), not just
                    // the prefix that matched.
                    let text = if *field == Field::DeviceModel || m.as_str().trim().is_empty() {
                        v
                    } else {
                        m.as_str()
                    };
                    field.describe(cut(text.trim(), 40))
                })
            }),
            Matcher::NotText(field, re) => field
                .find_map(s, |v| re.find(cut(v, MAX_SIGNAL)).map(|_| ()))
                .is_none()
                .then(|| format!("no {}", field.describe(re.as_str()))),
            Matcher::PrivateMac(want) => {
                (s.private_mac == *want).then(|| "private MAC address".to_string())
            }
            Matcher::Ports(ports) => ports
                .iter()
                .all(|p| s.open_ports.contains(p))
                .then(|| port_list(ports)),
            Matcher::AnyPort(ports) => ports
                .iter()
                .find(|p| s.open_ports.contains(p))
                .map(|p| format!("port {p}")),
            Matcher::OnlyPorts(ports) => (!s.open_ports.is_empty()
                && s.open_ports.iter().all(|p| ports.contains(p)))
            .then(|| format!("only {}", port_list(s.open_ports))),
            Matcher::NoPorts(ports) => (!ports.iter().any(|p| s.open_ports.contains(p)))
                .then(|| format!("no {}", port_list(ports))),
            Matcher::Ttl(lo, hi) => s
                .ttl
                .filter(|t| (*lo..=*hi).contains(t))
                .map(|t| format!("TTL {t}")),
            Matcher::Gateway(want) => (s.gateway == *want).then(|| "default gateway".to_string()),
            Matcher::Forwards(want) => {
                (s.forwards == *want).then(|| "forwards traffic".to_string())
            }
        }
    }
}

/// "port 22", "ports 139 + 445".
fn port_list(ports: &[u16]) -> String {
    let list = ports
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(" + ");
    if ports.len() == 1 {
        format!("port {list}")
    } else {
        format!("ports {list}")
    }
}

/// `s` cut to at most `max` bytes, on a character boundary.
fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}

/// One rule, checked.
#[derive(Clone, Debug)]
struct Rule {
    kind: Option<DeviceKind>,
    os: Option<String>,
    os_detail: Option<String>,
    weight: i32,
    os_weight: i32,
    why: Option<String>,
    matchers: Vec<Matcher>,
}

/// A checked rule table.
#[derive(Clone, Debug)]
pub struct RuleSet {
    min_score: i32,
    min_confidence: u8,
    min_os_score: i32,
    rules: Vec<Rule>,
}

impl RuleSet {
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

fn compile(pattern: &str, rule: usize) -> Result<Regex, String> {
    if pattern.is_empty() || pattern.len() > MAX_PATTERN {
        return Err(format!(
            "rule {rule}: a pattern is empty or longer than {MAX_PATTERN}"
        ));
    }
    RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| format!("rule {rule}: {e}"))
}

/// Reads and checks a rule table: unknown keys, unknown types, empty
/// rules, bad weights and patterns that do not compile (within the size
/// limit) are errors.
pub fn parse_rules(text: &str) -> Result<RuleSet, String> {
    let raw: RawRules = toml::from_str(text).map_err(|e| e.to_string())?;
    if raw.rule.len() > MAX_RULES {
        return Err(format!("more than {MAX_RULES} rules"));
    }
    let mut rules = Vec::with_capacity(raw.rule.len());
    for (i, r) in raw.rule.into_iter().enumerate() {
        let n = i + 1;
        let kind = match &r.kind {
            Some(k) => match DeviceKind::from_key(k) {
                Some(DeviceKind::Unknown) | None => {
                    return Err(format!("rule {n}: unknown type \u{201c}{k}\u{201d}"));
                }
                Some(t) => Some(t),
            },
            None => None,
        };
        if kind.is_none() && r.os.is_none() {
            return Err(format!("rule {n}: gives neither a type nor an OS"));
        }
        if r.os_detail.is_some() && r.os.is_none() {
            return Err(format!("rule {n}: os_detail without os"));
        }
        if r.os_weight.is_some() && r.os.is_none() {
            return Err(format!("rule {n}: os_weight without os"));
        }
        for (what, text, max) in [
            ("os", &r.os, 64),
            ("os_detail", &r.os_detail, 128),
            ("why", &r.why, 200),
        ] {
            if let Some(t) = text
                && (t.trim().is_empty() || t.chars().count() > max)
            {
                return Err(format!("rule {n}: {what} is empty or longer than {max}"));
            }
        }
        let os_weight = r.os_weight.unwrap_or(r.weight);
        if !(-100..=100).contains(&r.weight) || !(-100..=100).contains(&os_weight) {
            return Err(format!("rule {n}: weights go from -100 to 100"));
        }
        let mut m = Vec::new();
        let text = [
            (Field::Vendor, &r.vendor),
            (Field::Service, &r.service),
            (Field::Upnp, &r.upnp),
            (Field::Model, &r.model),
            (Field::DeviceModel, &r.device_model),
            (Field::Name, &r.name),
            (Field::Ssh, &r.ssh),
            (Field::HttpServer, &r.http_server),
            (Field::HttpTitle, &r.http_title),
            (Field::Smb, &r.smb),
            (Field::SysDescr, &r.sys_descr),
        ];
        for (field, pattern) in text {
            if let Some(p) = pattern {
                m.push(Matcher::Text(field, compile(p, n)?));
            }
        }
        if let Some(p) = &r.no_service {
            m.push(Matcher::NotText(Field::Service, compile(p, n)?));
        }
        if let Some(b) = r.private_mac {
            m.push(Matcher::PrivateMac(b));
        }
        let mut ports: Vec<u16> = r.port.into_iter().collect();
        ports.extend(r.ports.unwrap_or_default());
        for list in [&ports, r.any_port.as_ref().unwrap_or(&Vec::new())] {
            if list.contains(&0) {
                return Err(format!("rule {n}: port 0"));
            }
        }
        if !ports.is_empty() {
            m.push(Matcher::Ports(ports));
        }
        if let Some(p) = r.any_port {
            if p.is_empty() {
                return Err(format!("rule {n}: any_port is empty"));
            }
            m.push(Matcher::AnyPort(p));
        }
        if let Some(p) = r.only_ports {
            if p.is_empty() || p.contains(&0) {
                return Err(format!("rule {n}: only_ports is empty or has port 0"));
            }
            m.push(Matcher::OnlyPorts(p));
        }
        if let Some(p) = r.no_ports {
            if p.is_empty() || p.contains(&0) {
                return Err(format!("rule {n}: no_ports is empty or has port 0"));
            }
            m.push(Matcher::NoPorts(p));
        }
        if let Some([lo, hi]) = r.ttl {
            if lo > hi || lo == 0 {
                return Err(format!("rule {n}: ttl range {lo}..{hi}"));
            }
            m.push(Matcher::Ttl(lo, hi));
        }
        if let Some(b) = r.gateway {
            m.push(Matcher::Gateway(b));
        }
        if let Some(b) = r.forwards {
            m.push(Matcher::Forwards(b));
        }
        if m.is_empty() {
            return Err(format!("rule {n}: has no matcher"));
        }
        rules.push(Rule {
            kind,
            os: r.os,
            os_detail: r.os_detail,
            weight: r.weight,
            os_weight,
            why: r.why,
            matchers: m,
        });
    }
    let s = raw.settings;
    if s.min_score <= 0 || s.min_os_score <= 0 || s.min_confidence > 100 {
        return Err("settings: thresholds out of range".into());
    }
    Ok(RuleSet {
        min_score: s.min_score,
        min_confidence: s.min_confidence,
        min_os_score: s.min_os_score,
        rules,
    })
}

/// The built-in rule table. Tests check it parses, so this cannot fail in
/// a release.
pub fn builtin_rules() -> &'static RuleSet {
    static RULES: OnceLock<RuleSet> = OnceLock::new();
    RULES.get_or_init(|| parse_rules(RULES_TOML).expect("built-in device rules are valid"))
}

// --- The guess ----------------------------------------------------------

/// What a device is thought to be.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Guess {
    pub kind: DeviceKind,
    /// 0–100; 0 for an unknown device.
    pub confidence: u8,
    /// "Linux", "Windows", "Cisco IOS".
    pub os: Option<String>,
    /// "Ubuntu", for an OS that has one.
    pub os_detail: Option<String>,
    /// "15.1": the version the device announces, for an Apple OS.
    pub os_version: Option<String>,
    /// What decided the type, strongest first: "Synology (manufacturer)",
    /// "port 5000", "_smb".
    pub why: Vec<String>,
    /// What decided the OS.
    pub os_why: Vec<String>,
}

impl Guess {
    /// "Linux (Ubuntu)", "macOS 15".
    pub fn os_text(&self) -> Option<String> {
        let mut os = self.os.clone()?;
        if let Some(v) = &self.os_version {
            os = format!("{os} {v}");
        }
        Some(match &self.os_detail {
            Some(d) => format!("{os} ({d})"),
            None => os,
        })
    }

    /// "Synology (manufacturer) + port 5000 + _smb".
    pub fn why_text(&self) -> String {
        self.why.join(" + ")
    }
}

/// "High", "Medium" or "Low".
pub fn confidence_label(c: u8) -> &'static str {
    match c {
        75.. => "High",
        50.. => "Medium",
        _ => "Low",
    }
}

/// Guesses with the built-in rules.
pub fn identify(s: &Signals) -> Guess {
    identify_with(builtin_rules(), s)
}

/// Adds `reason` (with its weight) to a list, once.
fn note(list: &mut Vec<(i32, String)>, weight: i32, reason: String) {
    match list.iter_mut().find(|(_, r)| *r == reason) {
        Some(e) => e.0 = e.0.max(weight),
        None => list.push((weight, reason)),
    }
}

/// Guesses with `rules`.
pub fn identify_with(rules: &RuleSet, s: &Signals) -> Guess {
    let mut kinds: HashMap<DeviceKind, (i32, Vec<(i32, String)>)> = HashMap::new();
    // OS → score, reasons, and detail → score.
    type OsScore = (i32, Vec<(i32, String)>, HashMap<String, i32>);
    let mut oses: HashMap<String, OsScore> = HashMap::new();
    for r in &rules.rules {
        let mut parts = Vec::new();
        let mut ok = true;
        for m in &r.matchers {
            match m.check(s) {
                Some(p) => parts.push(p),
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        // Each signal is named once in the "why", however many rules use it.
        let reasons = match &r.why {
            Some(w) => vec![w.clone()],
            None => parts,
        };
        if let Some(k) = r.kind {
            let e = kinds.entry(k).or_default();
            e.0 += r.weight;
            if r.weight > 0 {
                for p in &reasons {
                    note(&mut e.1, r.weight, p.clone());
                }
            }
        }
        if let Some(os) = &r.os {
            let e = oses.entry(os.clone()).or_default();
            e.0 += r.os_weight;
            if r.os_weight > 0 {
                for p in &reasons {
                    note(&mut e.1, r.os_weight, p.clone());
                }
            }
            if let Some(d) = &r.os_detail {
                *e.2.entry(d.clone()).or_default() += r.os_weight;
            }
        }
    }
    let sorted = |mut why: Vec<(i32, String)>| -> Vec<String> {
        why.sort_by_key(|w| std::cmp::Reverse(w.0));
        why.into_iter().map(|(_, r)| r).take(6).collect()
    };

    // The type: highest score, ties broken by the type order (stable).
    let mut ranked: Vec<(DeviceKind, i32)> = kinds.iter().map(|(k, v)| (*k, v.0)).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut guess = Guess::default();
    if let Some(&(top, score)) = ranked.first() {
        let second = ranked.get(1).map_or(0, |r| r.1.max(0));
        let confidence = confidence_of(score, second);
        if score >= rules.min_score && confidence >= rules.min_confidence {
            guess.kind = top;
            guess.confidence = confidence;
            guess.why = sorted(kinds.remove(&top).map(|v| v.1).unwrap_or_default());
        }
    }

    // This computer's default gateway is the network's router, whatever
    // its maker's other rules lean to; the OS guess below stays.
    if s.gateway {
        const WHY: &str = "This network's router";
        let was_router = guess.kind == DeviceKind::Router;
        guess.kind = DeviceKind::Router;
        guess.confidence = if was_router {
            guess.confidence.max(GATEWAY_CONFIDENCE)
        } else {
            GATEWAY_CONFIDENCE
        };
        guess.why.retain(|w| w != WHY);
        guess.why.insert(0, WHY.to_string());
        guess.why.truncate(6);
    }

    // The OS: highest score above its threshold, ties by name.
    let mut os_ranked: Vec<(&String, i32)> = oses.iter().map(|(o, v)| (o, v.0)).collect();
    os_ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    if let Some(&(os, score)) = os_ranked.first()
        && score >= rules.min_os_score
    {
        let os = os.clone();
        if let Some((_, why, details)) = oses.remove(&os) {
            let mut d: Vec<(String, i32)> = details.into_iter().filter(|(_, v)| *v > 0).collect();
            d.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            guess.os_detail = d.into_iter().next().map(|(d, _)| d);
            guess.os_why = sorted(why);
        }
        // Only Apple devices announce a version this way, so it is shown
        // only with an Apple OS.
        if APPLE_OSES.contains(&os.as_str()) {
            guess.os_version = s.os_version.map(str::to_string);
        }
        guess.os = Some(os);
    }
    guess
}

/// The confidence in "Router" for a default gateway.
const GATEWAY_CONFIDENCE: u8 = 95;

/// The OS names the rules give Apple's devices.
const APPLE_OSES: &[&str] = &["macOS", "iOS/iPadOS", "tvOS", "watchOS"];

/// The confidence in a type with `score` when the runner-up has `second`:
/// how strong the score is (100 or more is full) times how clear the lead
/// is.
pub fn confidence_of(score: i32, second: i32) -> u8 {
    if score <= 0 {
        return 0;
    }
    let strength = (score.min(100) as f32) / 100.0;
    let margin = ((score - second.clamp(0, score)) as f32) / score as f32;
    (100.0 * strength * (0.4 + 0.6 * margin)).round() as u8
}

// --- Overrides ----------------------------------------------------------

/// A device as overrides see it: its MAC (if known), its address, and
/// whether that MAC belongs to no other device in the list (range
/// extenders, proxy ARP and hosts with several addresses show one MAC on
/// several addresses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceId<'a> {
    pub mac: Option<&'a str>,
    pub ip: Ipv4Addr,
    pub mac_unique: bool,
}

/// Which device an override is for. Part 5 stores this shape.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DeviceKey {
    /// A MAC no other device shows: lower-case `a4:83:e7:01:02:03`.
    Mac(String),
    /// A MAC several addresses show, with this device's address.
    MacIp(String, Ipv4Addr),
    /// No MAC known (a routed network, or not learned yet).
    Ip(Ipv4Addr),
}

impl DeviceKey {
    /// The key for a device.
    pub fn of(id: DeviceId) -> DeviceKey {
        match id.mac.map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) if id.mac_unique => DeviceKey::Mac(m.to_ascii_lowercase()),
            Some(m) => DeviceKey::MacIp(m.to_ascii_lowercase(), id.ip),
            None => DeviceKey::Ip(id.ip),
        }
    }

    /// How it is written in the Discovery store: `mac/a4:83:e7:01:02:03`,
    /// `macip/a4:83:e7:01:02:03/192.168.1.20` or `ip/192.168.1.20`.
    pub fn to_store(&self) -> String {
        match self {
            DeviceKey::Mac(m) => format!("mac/{m}"),
            DeviceKey::MacIp(m, ip) => format!("macip/{m}/{ip}"),
            DeviceKey::Ip(ip) => format!("ip/{ip}"),
        }
    }

    /// Reads [`DeviceKey::to_store`]'s form back; `None` for anything else.
    pub fn from_store(s: &str) -> Option<DeviceKey> {
        let (kind, rest) = s.split_once('/')?;
        let mac = |m: &str| {
            let ok = m.len() == 17
                && m.split(':').count() == 6
                && m.split(':')
                    .all(|b| b.len() == 2 && b.bytes().all(|c| c.is_ascii_hexdigit()));
            ok.then(|| m.to_ascii_lowercase())
        };
        match kind {
            "mac" => mac(rest).map(DeviceKey::Mac),
            "macip" => {
                let (m, ip) = rest.rsplit_once('/')?;
                Some(DeviceKey::MacIp(mac(m)?, ip.parse().ok()?))
            }
            "ip" => rest.parse().ok().map(DeviceKey::Ip),
            _ => None,
        }
    }

    /// The keys an override for `id` may be stored under, the one to use
    /// first. A MAC key is not used while the MAC is shared.
    pub(crate) fn candidates(id: DeviceId) -> Vec<DeviceKey> {
        let mut out = vec![DeviceKey::of(id)];
        if let DeviceKey::Mac(m) = &out[0] {
            out.push(DeviceKey::MacIp(m.clone(), id.ip));
        }
        if !matches!(out[0], DeviceKey::Ip(_)) {
            out.push(DeviceKey::Ip(id.ip));
        }
        out
    }
}

/// The user's own name, type and notes for a device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceOverride {
    pub name: Option<String>,
    pub kind: Option<DeviceKind>,
    pub notes: Option<String>,
}

impl DeviceOverride {
    pub fn is_empty(&self) -> bool {
        self.name.is_none() && self.kind.is_none() && self.notes.is_none()
    }
}

/// The longest name the user can give a device, in characters.
pub const MAX_USER_NAME: usize = 100;
/// The longest notes the user can keep for a device, in characters.
pub const MAX_USER_NOTES: usize = 2000;

/// A name the user typed, made safe to keep: hidden characters dropped,
/// runs of spaces made one, cut to [`MAX_USER_NAME`]; `None` when blank.
pub fn clean_user_name(name: &str) -> Option<String> {
    let clean: String = name
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !hidden(*c))
        .collect();
    let joined = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    (!joined.is_empty()).then(|| joined.chars().take(MAX_USER_NAME).collect())
}

/// Notes the user typed, made safe to keep: line breaks and tabs stay,
/// other hidden characters go, trailing spaces of each line and blank
/// lines at either end are dropped, cut to [`MAX_USER_NOTES`]; `None` when
/// blank.
pub fn clean_user_notes(notes: &str) -> Option<String> {
    let text = notes.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<String> = text
        .split('\n')
        .map(|l| {
            let l: String = l.chars().filter(|c| *c == '\t' || !hidden(*c)).collect();
            l.trim_end().to_string()
        })
        .collect();
    let joined = lines.join("\n");
    let trimmed = joined.trim_matches('\n');
    (!trimmed.trim().is_empty()).then(|| trimmed.chars().take(MAX_USER_NOTES).collect())
}

/// Characters never kept in a name the user types: control characters and
/// Unicode format characters (bidi controls, zero-width characters and the
/// like), as the scanner drops from device names (`opnterm_scan::names`).
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
            | '\u{034F}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{3164}'
            | '\u{FFA0}')
}

/// The user's names, types and notes for devices. For a remembered
/// network they come from, and are saved to, its device inventory
/// ([`crate::inventory`]); otherwise they last for the session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceOverrides {
    map: HashMap<DeviceKey, DeviceOverride>,
}

impl DeviceOverrides {
    /// The override for a device: by its MAC (when no other device shows
    /// it), then its MAC and address, then its address.
    pub fn get(&self, id: DeviceId) -> Option<&DeviceOverride> {
        DeviceKey::candidates(id)
            .into_iter()
            .find_map(|k| self.map.get(&k))
    }

    /// Moves an override stored under a weaker key (the address, from
    /// before the MAC was learned) to the device's own key.
    pub fn adopt(&mut self, id: DeviceId) {
        let keys = DeviceKey::candidates(id);
        if keys.len() < 2 || self.map.contains_key(&keys[0]) {
            return;
        }
        if let Some(o) = keys[1..].iter().find_map(|k| self.map.remove(k)) {
            self.map.insert(keys[0].clone(), o);
        }
    }

    /// Sets (or, with `None`, clears) the name of a device. A blank name
    /// clears it; hidden characters are dropped and a long name is cut.
    pub fn set_name(&mut self, id: DeviceId, name: Option<&str>) {
        let name = name.and_then(clean_user_name);
        self.edit(id, |o| o.name = name);
    }

    /// Sets (or, with `None`, clears) the notes for a device. Blank notes
    /// clear them ([`clean_user_notes`]).
    pub fn set_notes(&mut self, id: DeviceId, notes: Option<&str>) {
        let notes = notes.and_then(clean_user_notes);
        self.edit(id, |o| o.notes = notes);
    }

    /// Sets (or, with `None`, clears) the type of a device.
    pub fn set_kind(&mut self, id: DeviceId, kind: Option<DeviceKind>) {
        self.edit(id, |o| o.kind = kind);
    }

    fn edit(&mut self, id: DeviceId, f: impl FnOnce(&mut DeviceOverride)) {
        let keys = DeviceKey::candidates(id);
        // The device's override, wherever it is stored; the weaker keys
        // are dropped so a cleared override cannot come back from them.
        let mut found = None;
        for k in &keys {
            if let Some(o) = self.map.remove(k)
                && found.is_none()
            {
                found = Some(o);
            }
        }
        let mut o = found.unwrap_or_default();
        f(&mut o);
        if !o.is_empty() {
            self.map.insert(keys[0].clone(), o);
        }
    }

    /// Every override, for storing.
    pub fn iter(&self) -> impl Iterator<Item = (&DeviceKey, &DeviceOverride)> {
        self.map.iter()
    }

    /// The override stored under exactly `key`.
    pub fn get_key(&self, key: &DeviceKey) -> Option<&DeviceOverride> {
        self.map.get(key)
    }

    /// Stores `o` under `key` (an empty one removes it), as loaded from an
    /// inventory.
    pub fn insert(&mut self, key: DeviceKey, o: DeviceOverride) {
        if o.is_empty() {
            self.map.remove(&key);
        } else {
            self.map.insert(key, o);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}
