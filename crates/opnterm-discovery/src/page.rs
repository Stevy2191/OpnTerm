// SPDX-License-Identifier: GPL-3.0-or-later
//! What the desktop page and the web page draw the same way: the type
//! chips, the address squares of the map, and the words of the System,
//! Group, Running for and clock cells.

use std::net::Ipv4Addr;

use crate::device_kind::DeviceKind;
use crate::discovery::{Column, DiscoveredDevice};

// --- Chips and types ------------------------------------------------------

/// A type chip: how many devices of one kind are listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chip {
    pub kind: DeviceKind,
    pub count: usize,
}

/// The chips, most devices first (ties by name), and how many devices are
/// still being identified. While a scan runs, a device of unknown type is
/// "still identifying" and has no chip; afterwards it counts as Unknown.
pub fn chips(devices: &[DiscoveredDevice], scanning: bool) -> (Vec<Chip>, usize) {
    let mut out: Vec<Chip> = Vec::new();
    let mut identifying = 0;
    for d in devices {
        let kind = d.kind();
        if kind == DeviceKind::Unknown && scanning {
            identifying += 1;
            continue;
        }
        match out.iter_mut().find(|c| c.kind == kind) {
            Some(c) => c.count += 1,
            None => out.push(Chip { kind, count: 1 }),
        }
    }
    out.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.kind.label().cmp(b.kind.label()))
    });
    (out, identifying)
}

/// The Type cell: the type, or "Identifying..." while the scan runs and
/// the type is still unknown.
pub fn type_text(d: &DiscoveredDevice, scanning: bool) -> &'static str {
    match d.kind() {
        DeviceKind::Unknown if scanning => "Identifying...",
        k => k.label(),
    }
}

// --- The map --------------------------------------------------------------

/// One /24 of the map: a square for each address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// `10.0.3.x`.
    pub label: String,
    /// Each address, ascending, and whether this scan covers it.
    pub cells: Vec<(Ipv4Addr, bool)>,
}

/// The blocks of the addresses a scan covers: one per /24 touched, with
/// `.1` to `.254` always drawn (the ones not in the scan are marked), and
/// `.0` or `.255` only when targeted.
pub fn blocks(targets: &[Ipv4Addr]) -> Vec<Block> {
    let mut sorted: Vec<u32> = targets.iter().map(|a| u32::from(*a)).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out: Vec<Block> = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let base = sorted[i] & !0xff;
        let mut j = i;
        while j < sorted.len() && sorted[j] & !0xff == base {
            j += 1;
        }
        let in_block = &sorted[i..j];
        let lo = u32::from(in_block[0] != base);
        let hi = if in_block[in_block.len() - 1] == base + 255 {
            255
        } else {
            254
        };
        let [a, b, c, _] = Ipv4Addr::from(base).octets();
        out.push(Block {
            label: format!("{a}.{b}.{c}.x"),
            cells: (lo..=hi)
                .map(|n| {
                    let ip = base + n;
                    (Ipv4Addr::from(ip), in_block.binary_search(&ip).is_ok())
                })
                .collect(),
        });
        i = j;
    }
    out
}

/// What one address square shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Square {
    /// Not in this scan.
    Left,
    /// In the scan, not asked yet.
    Waiting,
    /// Asked; nothing there.
    Nothing,
    /// A device answered.
    Answered,
    /// Known only from the neighbour table.
    Quiet,
}

/// The square of one address. `d` is the device found there, if any.
pub fn square(in_scan: bool, checked: bool, d: Option<&DiscoveredDevice>) -> Square {
    if !in_scan {
        return Square::Left;
    }
    match d {
        Some(d) if d.arp_only => Square::Quiet,
        Some(d) if d.answering => Square::Answered,
        _ if checked => Square::Nothing,
        _ => Square::Waiting,
    }
}

// --- Texts ----------------------------------------------------------------

/// The System cell: what its file sharing says it runs, else the guess.
pub fn system_text(d: &DiscoveredDevice) -> Option<String> {
    d.smb_os
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| d.guess.os_text())
}

/// The Group cell: `OFFICE (domain)`, else its workgroup.
pub fn group_text(d: &DiscoveredDevice) -> Option<String> {
    match (d.domain.as_deref(), d.workgroup.as_deref()) {
        (Some(domain), _) if !domain.is_empty() => Some(format!("{domain} (domain)")),
        (_, Some(w)) if !w.is_empty() => Some(w.to_string()),
        _ => None,
    }
}

/// `41 d 6 h`, `5 h 2 min`, `12 min`.
pub fn uptime_text(s: u64) -> String {
    let (d, h, m) = (s / 86_400, s % 86_400 / 3600, s % 3600 / 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min")
    }
}

/// How far its clock is from ours: `Same as this Mac` under 2 seconds,
/// else `4 min ahead of this Mac` (in s, min, h or d, rounded).
pub fn clock_text(skew_ms: i64, this: &str) -> String {
    let abs = skew_ms.unsigned_abs();
    if abs < 2000 {
        return format!("Same as {this}");
    }
    let s = (abs + 500) / 1000;
    let amount = if s < 60 {
        format!("{s} s")
    } else if (s + 30) / 60 < 60 {
        format!("{} min", (s + 30) / 60)
    } else if (s + 1800) / 3600 < 24 {
        format!("{} h", (s + 1800) / 3600)
    } else {
        format!("{} d", (s + 43_200) / 86_400)
    };
    let way = if skew_ms > 0 { "ahead of" } else { "behind" };
    format!("{amount} {way} {this}")
}

/// Why a scan of a network this computer is not on has no MAC addresses.
/// `this` starts a sentence ("This Mac", "The server").
pub fn away_text(this: &str, missing: usize) -> String {
    match missing {
        0 => format!("{this} is not on this network. It is reached through your router."),
        1 => format!(
            "{this} is not on this network, so 1 device has no MAC address. Your router may know it."
        ),
        n => format!(
            "{this} is not on this network, so {n} devices have no MAC address. Your router may know them."
        ),
    }
}

/// The addresses as ranges the setup reads back: `10.0.0.1-20, 10.0.0.30`.
/// A range inside one /24 is shortened to its last number.
pub fn ranges_text(addrs: &[Ipv4Addr]) -> String {
    let mut sorted: Vec<u32> = addrs.iter().map(|a| u32::from(*a)).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let mut j = i;
        while j + 1 < sorted.len() && sorted[j + 1] == sorted[j] + 1 {
            j += 1;
        }
        let (a, b) = (Ipv4Addr::from(sorted[i]), Ipv4Addr::from(sorted[j]));
        parts.push(if i == j {
            a.to_string()
        } else if sorted[i] & !0xff == sorted[j] & !0xff {
            format!("{a}-{}", b.octets()[3])
        } else {
            format!("{a}-{b}")
        });
        i = j + 1;
    }
    parts.join(", ")
}

/// The columns to draw: "Running for" is left out while no listed device
/// has an uptime.
pub fn shown_columns(columns: &[Column], devices: &[DiscoveredDevice]) -> Vec<Column> {
    let any = devices.iter().any(|d| d.uptime_s.is_some());
    columns
        .iter()
        .copied()
        .filter(|c| any || *c != Column::Uptime)
        .collect()
}
