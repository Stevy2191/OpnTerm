// SPDX-License-Identifier: GPL-3.0-or-later
//! The ready-made scans, and the user's own.

use serde_json::{Map, Value, json};

use super::command::{MAX_TYPED, ShellKind, parse_targets};
use super::{Scan, option};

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

/// What a saved scan holds. Never the target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedBody {
    Options(Scan),
    /// A command edited by hand, with `{target}` where the target was.
    Typed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedScan {
    pub name: String,
    pub body: SavedBody,
}

/// The Nmap page's saved scans, kept in `settings.json` on this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NmapPrefs {
    pub saved: Vec<SavedScan>,
}

const MAX_SAVED: usize = 100;
const MAX_NAME: usize = 60;

fn good_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name.".into());
    }
    if name.chars().count() > MAX_NAME || name.contains(char::is_control) {
        return Err(format!(
            "Use a shorter name (at most {MAX_NAME} characters)."
        ));
    }
    Ok(name)
}

impl NmapPrefs {
    /// Adds a scan, or replaces the one with the same name.
    pub fn save(&mut self, name: &str, body: SavedBody) -> Result<(), String> {
        let name = good_name(name)?.to_string();
        let long = match &body {
            SavedBody::Options(s) => s
                .options
                .values()
                .chain([&s.extra])
                .any(|v| v.len() > MAX_TYPED),
            SavedBody::Typed(t) => t.len() > MAX_TYPED,
        };
        if long {
            return Err("The command is too long to save.".into());
        }
        if let Some(s) = self.saved.iter_mut().find(|s| s.name == name) {
            s.body = body;
            return Ok(());
        }
        if self.saved.len() >= MAX_SAVED {
            return Err(format!(
                "There are {MAX_SAVED} saved scans already. Delete one first."
            ));
        }
        self.saved.push(SavedScan { name, body });
        Ok(())
    }

    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        let to = good_name(to)?;
        if from != to && self.saved.iter().any(|s| s.name == to) {
            return Err("Another saved scan has this name.".into());
        }
        if let Some(s) = self.saved.iter_mut().find(|s| s.name == from) {
            s.name = to.to_string();
        }
        Ok(())
    }

    pub fn remove(&mut self, name: &str) {
        self.saved.retain(|s| s.name != name);
    }

    /// Reads the settings' `nmap` object, leaving out what it cannot use.
    pub fn from_json(v: Option<&Value>) -> Self {
        let mut out = NmapPrefs::default();
        let saved = v.and_then(|v| v.get("saved")).and_then(Value::as_array);
        for s in saved.into_iter().flatten() {
            let text = |k: &str| s.get(k).and_then(Value::as_str);
            let body = if let Some(typed) = text("typed") {
                SavedBody::Typed(typed.to_string())
            } else if let Some(options) = s.get("options").and_then(Value::as_object) {
                let mut scan = Scan {
                    extra: text("extra").unwrap_or_default().to_string(),
                    ..Scan::default()
                };
                for (id, value) in options {
                    if let (Some(o), Some(value)) = (option(id), value.as_str()) {
                        scan.set(o.id, value);
                    }
                }
                SavedBody::Options(scan)
            } else {
                continue;
            };
            if let Some(name) = text("name") {
                let _ = out.save(name, body);
            }
        }
        out
    }

    pub fn to_json(&self) -> Value {
        let saved: Vec<Value> = self
            .saved
            .iter()
            .map(|s| match &s.body {
                SavedBody::Typed(t) => json!({"name": s.name, "typed": t}),
                SavedBody::Options(scan) => {
                    let options: Map<String, Value> = scan
                        .options
                        .iter()
                        .map(|(k, v)| (k.clone(), v.as_str().into()))
                        .collect();
                    json!({"name": s.name, "options": options, "extra": scan.extra})
                }
            })
            .collect();
        json!({ "saved": saved })
    }
}

const TARGET: &str = "{target}";

/// `typed` with `{target}` where the page's targets stand as whole words.
pub fn strip_target(typed: &str, targets: &str) -> String {
    let targets: Vec<&str> = targets.split_whitespace().collect();
    let mut out: Vec<&str> = Vec::new();
    for word in typed.split(' ') {
        let word = if targets.contains(&word.trim_matches(['\'', '"'])) {
            TARGET
        } else {
            word
        };
        // Several targets in a row become one mark.
        if !(word == TARGET && out.last() == Some(&TARGET)) {
            out.push(word);
        }
    }
    out.join(" ")
}

/// Puts the targets where `{target}` stands.
pub fn fill_target(typed: &str, targets: &str, shell: ShellKind) -> Result<String, String> {
    if !typed.contains(TARGET) {
        return Ok(typed.to_string());
    }
    let targets: Vec<String> = parse_targets(targets)?
        .iter()
        .map(|t| shell.quote(t))
        .collect();
    Ok(typed.replace(TARGET, &targets.join(" ")))
}
