// SPDX-License-Identifier: GPL-3.0-or-later
//! The ready-made scans.

use super::Scan;

/// A ready-made scan. It has no target: that is typed on the page.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub name: &'static str,
    pub scan: fn() -> Scan,
}

fn of(options: &[(&str, &str)]) -> Scan {
    let mut s = Scan::default();
    for (id, value) in options {
        s.set(id, value);
    }
    s
}

pub static LIBRARY: [Entry; 10] = [
    Entry {
        name: "Check a UDP port",
        scan: || of(&[("udp", ""), ("version", ""), ("ports", "")]),
    },
    Entry {
        name: "Check a TCP port",
        scan: || of(&[("tcp", ""), ("version", ""), ("ports", "")]),
    },
    Entry {
        name: "Top 100 ports",
        scan: || of(&[("tcp", ""), ("top_ports", "100")]),
    },
    Entry {
        name: "All TCP ports",
        scan: || of(&[("tcp", ""), ("ports", "-")]),
    },
    Entry {
        name: "Common UDP services",
        scan: || of(&[("udp", ""), ("ports", "53,67,123,161,514")]),
    },
    Entry {
        name: "Which devices are up",
        scan: || of(&[("find_only", "")]),
    },
    Entry {
        name: "What system is it",
        scan: || of(&[("tcp", ""), ("os", ""), ("version", "")]),
    },
    Entry {
        name: "TLS certificate and ciphers",
        scan: || {
            of(&[
                ("tcp", ""),
                ("ports", "443"),
                ("scripts", "ssl-cert,ssl-enum-ciphers"),
            ])
        },
    },
    Entry {
        name: "Old Windows file sharing (SMBv1)",
        scan: || of(&[("tcp", ""), ("ports", "445"), ("scripts", "smb-protocols")]),
    },
    Entry {
        name: "Path to the device",
        scan: || of(&[("find_only", ""), ("traceroute", "")]),
    },
];
