// SPDX-License-Identifier: GPL-3.0-or-later
//! The one list of useful ports, and what each is called in plain words.
//!
//! The scanner keeps the same list (`opnterm_scan::USEFUL_PORTS`, which a
//! test keeps equal), so the app and the web page can say what a device
//! offers without the scanner.

/// The useful ports, ascending, each with its plain words.
pub const USEFUL: &[(u16, &str)] = &[
    (21, "File transfer"),
    (22, "SSH"),
    (23, "Telnet"),
    (25, "Mail"),
    (53, "DNS"),
    (80, "Web page"),
    (88, "Domain sign-in"),
    (135, "Windows services"),
    (139, "File sharing"),
    (389, "Directory"),
    (443, "Web page (secure)"),
    (445, "File sharing"),
    (515, "Printing"),
    (548, "File sharing"),
    (554, "Video stream"),
    (631, "Printing"),
    (1433, "Database"),
    (1521, "Database"),
    (1883, "Smart-home messages"),
    (2049, "File sharing"),
    (3306, "Database"),
    (3389, "Remote Desktop"),
    (5000, "AirPlay or web page"),
    (5001, "Web page (secure)"),
    (5060, "Phone calls"),
    (5432, "Database"),
    (5900, "Screen sharing"),
    (5985, "Windows management"),
    (6379, "Database"),
    (7000, "AirPlay"),
    (8000, "Web page"),
    (8006, "Management page"),
    (8008, "Casting"),
    (8009, "Casting"),
    (8080, "Web page"),
    (8123, "Home Assistant"),
    (8443, "Web page (secure)"),
    (8883, "Smart-home messages"),
    (9000, "Web page"),
    (9090, "Web page"),
    (9100, "Printing"),
    (10000, "Management page"),
    (32400, "Plex"),
    (62078, "iPhone or iPad"),
];

/// What `port` is called, when it is one of the useful ports.
pub fn port_words(port: u16) -> Option<&'static str> {
    USEFUL
        .binary_search_by_key(&port, |(p, _)| *p)
        .ok()
        .map(|i| USEFUL[i].1)
}

/// "What it offers": the plain words of the open ports, each once, in the
/// order of the ports (`SSH, Web page`). A port without words reads
/// `port 8081`. "(secure)" is dropped so a secure and a plain web page
/// are one word.
pub fn offers_text(ports: &[u16]) -> String {
    let mut seen: Vec<String> = Vec::new();
    for &p in ports {
        let words = match port_words(p) {
            Some(w) => w.strip_suffix(" (secure)").unwrap_or(w).to_string(),
            None => format!("port {p}"),
        };
        if !seen.contains(&words) {
            seen.push(words);
        }
    }
    seen.join(", ")
}
