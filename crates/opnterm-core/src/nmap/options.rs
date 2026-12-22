// SPDX-License-Identifier: GPL-3.0-or-later
//! nmap's options as the page offers them: one table, in the order their
//! flags are written. The descriptions are OpnTerm's own words.

use std::collections::BTreeMap;

/// Where the page lists an option. `Main` always shows; the others are
/// under "More options".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Main,
    Finding,
    ScanType,
    Ports,
    System,
    Speed,
    Scripts,
    Output,
}

impl Group {
    /// The groups under "More options", in order.
    pub const MORE: [Group; 7] = [
        Group::Finding,
        Group::ScanType,
        Group::Ports,
        Group::System,
        Group::Speed,
        Group::Scripts,
        Group::Output,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Main => "Options",
            Group::Finding => "Finding devices",
            Group::ScanType => "Scan types",
            Group::Ports => "Ports",
            Group::System => "Versions and system",
            Group::Speed => "Speed",
            Group::Scripts => "Scripts",
            Group::Output => "Output detail",
        }
    }
}

/// What an option takes after its flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    None,
    Ports,
    Number {
        min: u32,
        max: u32,
    },
    /// One of [`SPEEDS`].
    Speed,
    ScriptList,
    Text,
}

/// The speeds, as nmap's number and in words.
pub const SPEEDS: [(&str, &str); 5] = [
    ("1", "Very slow"),
    ("2", "Slow"),
    ("3", "Normal"),
    ("4", "Fast"),
    ("5", "Fastest"),
];

#[derive(Clone, Copy, Debug)]
pub struct Opt {
    pub id: &'static str,
    pub flag: &'static str,
    pub label: &'static str,
    /// What it does, in one plain sentence.
    pub words: &'static str,
    pub group: Group,
    pub value: ValueKind,
    /// nmap needs admin rights for it.
    pub admin: bool,
    /// Options it cannot be used with (checked in both directions).
    pub excludes: &'static [&'static str],
}

const fn opt(
    id: &'static str,
    flag: &'static str,
    label: &'static str,
    words: &'static str,
    group: Group,
) -> Opt {
    Opt {
        id,
        flag,
        label,
        words,
        group,
        value: ValueKind::None,
        admin: false,
        excludes: &[],
    }
}

impl Opt {
    const fn takes(mut self, value: ValueKind) -> Opt {
        self.value = value;
        self
    }

    const fn admin(mut self) -> Opt {
        self.admin = true;
        self
    }

    const fn not_with(mut self, ids: &'static [&'static str]) -> Opt {
        self.excludes = ids;
        self
    }
}

pub static OPTIONS: &[Opt] = &[
    opt(
        "find_only",
        "-sn",
        "Only find devices",
        "Says which addresses answer, and tries no ports.",
        Group::Finding,
    )
    .not_with(&[
        "tcp",
        "udp",
        "syn",
        "ack",
        "fin",
        "ports",
        "top_ports",
        "fast",
        "version",
        "os",
        "all_checks",
    ]),
    opt(
        "list_only",
        "-sL",
        "Only list addresses",
        "Shows what would be scanned, and sends the devices nothing.",
        Group::Finding,
    )
    .not_with(&[
        "find_only",
        "tcp",
        "udp",
        "syn",
        "ack",
        "fin",
        "ports",
        "top_ports",
        "fast",
        "version",
        "os",
        "all_checks",
    ]),
    opt(
        "skip_ping",
        "-Pn",
        "Skip ping",
        "Scans even when the device does not answer a ping.",
        Group::Main,
    )
    .not_with(&["find_only"]),
    opt(
        "no_dns",
        "-n",
        "Skip name lookups",
        "Does not look up names for the addresses, which is faster.",
        Group::Finding,
    ),
    opt(
        "tcp",
        "-sT",
        "TCP",
        "Tries TCP ports, which most services use.",
        Group::Main,
    )
    .not_with(&["syn"]),
    opt(
        "udp",
        "-sU",
        "UDP",
        "Tries UDP ports, such as DNS, SNMP and NTP. Slower than TCP.",
        Group::Main,
    )
    .admin(),
    opt(
        "syn",
        "-sS",
        "Half-open TCP",
        "Tries TCP ports without finishing the connection. Fast.",
        Group::ScanType,
    )
    .admin(),
    opt(
        "ack",
        "-sA",
        "Firewall check",
        "Shows which ports a firewall blocks, not which are open.",
        Group::ScanType,
    )
    .admin()
    .not_with(&["syn", "tcp"]),
    opt(
        "fin",
        "-sF",
        "FIN scan",
        "Sends only the packet that ends a connection. Some simple firewalls let it by.",
        Group::ScanType,
    )
    .admin()
    .not_with(&["syn", "tcp", "ack"]),
    opt(
        "ports",
        "-p",
        "Ports",
        "Which ports to try, such as 161 or 80,443 or 1-1000. A single - means all.",
        Group::Main,
    )
    .takes(ValueKind::Ports)
    .not_with(&["top_ports", "fast"]),
    opt(
        "top_ports",
        "--top-ports",
        "Top ports",
        "Tries this many of the ports used most.",
        Group::Ports,
    )
    .takes(ValueKind::Number { min: 1, max: 65535 })
    .not_with(&["fast"]),
    opt(
        "fast",
        "-F",
        "Fewer ports",
        "Tries about 100 common ports instead of 1,000.",
        Group::Ports,
    ),
    opt(
        "open_only",
        "--open",
        "Show open ports only",
        "Leaves closed and blocked ports out of the answer.",
        Group::Ports,
    ),
    opt(
        "version",
        "-sV",
        "Identify service version",
        "Asks each open port what runs there and which version.",
        Group::Main,
    ),
    opt(
        "os",
        "-O",
        "Guess the system",
        "Guesses the operating system from how the device answers.",
        Group::System,
    )
    .admin(),
    opt(
        "all_checks",
        "-A",
        "Everything at once",
        "System, versions, default scripts and the path, in one go. Easy to notice.",
        Group::System,
    )
    .admin(),
    opt(
        "traceroute",
        "--traceroute",
        "Trace the path",
        "Lists the routers between here and the device.",
        Group::System,
    )
    .admin(),
    opt(
        "ipv6",
        "-6",
        "IPv6",
        "Uses IPv6. Added by itself for an IPv6 address.",
        Group::Finding,
    ),
    opt(
        "speed",
        "-T",
        "Speed",
        "Slower is gentler and harder to notice; faster can miss ports.",
        Group::Main,
    )
    .takes(ValueKind::Speed),
    opt(
        "max_retries",
        "--max-retries",
        "Tries per port",
        "How often to ask again when a port does not answer.",
        Group::Speed,
    )
    .takes(ValueKind::Number { min: 0, max: 20 }),
    opt(
        "host_timeout",
        "--host-timeout",
        "Give up after",
        "Leaves a device after this long, such as 5m or 90s.",
        Group::Speed,
    )
    .takes(ValueKind::Text),
    opt(
        "scripts",
        "--script",
        "Scripts",
        "Runs nmap's own extra checks by name, with commas between them.",
        Group::Main,
    )
    .takes(ValueKind::ScriptList),
    opt(
        "script_args",
        "--script-args",
        "Script settings",
        "Settings for those scripts, such as name=value.",
        Group::Scripts,
    )
    .takes(ValueKind::Text),
    opt(
        "reason",
        "--reason",
        "Say why",
        "Shows what made nmap call each port open or closed.",
        Group::Output,
    ),
    opt(
        "verbose",
        "-v",
        "More detail",
        "Shows more while it runs.",
        Group::Output,
    ),
    opt(
        "packet_trace",
        "--packet-trace",
        "Show every packet",
        "Lists everything sent and received. Very long.",
        Group::Output,
    ),
];

pub fn option(id: &str) -> Option<&'static Opt> {
    OPTIONS.iter().find(|o| o.id == id)
}

/// What is chosen: option ids with their values ("" for a plain switch),
/// and the extra flags box.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub options: BTreeMap<String, String>,
    pub extra: String,
}

impl Scan {
    pub fn has(&self, id: &str) -> bool {
        self.options.contains_key(id)
    }

    pub fn value(&self, id: &str) -> Option<&str> {
        self.options.get(id).map(String::as_str)
    }

    pub fn set(&mut self, id: &str, value: &str) {
        self.options.insert(id.to_string(), value.to_string());
    }

    pub fn clear(&mut self, id: &str) {
        self.options.remove(id);
    }
}

/// The choices that cannot go together, one sentence per pair.
pub fn clashes(scan: &Scan) -> Vec<String> {
    let on: Vec<&Opt> = OPTIONS.iter().filter(|o| scan.has(o.id)).collect();
    let mut out = Vec::new();
    for (i, a) in on.iter().enumerate() {
        for b in &on[i + 1..] {
            if a.excludes.contains(&b.id) || b.excludes.contains(&a.id) {
                out.push(format!(
                    "Choose either {} or {}, not both.",
                    a.label, b.label
                ));
            }
        }
    }
    out
}
