// SPDX-License-Identifier: GPL-3.0-or-later
//! Watched networks (#30), kept on this computer in `network-watch.json`
//! next to the settings: each remembered network's watch settings and the
//! sweeps' state and timeline ([`opnterm_discovery::watch`]). Never synced,
//! backed up or exported, like the Discovery store whose networks it
//! refers to.
//!
//! An entry names its network by the store's id, and also by its subnet,
//! so an entry left from a network that was forgotten (whose id a new
//! network may get) is dropped instead of applied to the wrong one.

use std::io::Write;
use std::path::{Path, PathBuf};

use opnterm_core::discovery_types::NetworkRow;
use opnterm_discovery::inventory::{NetworkMatch, SeenNetwork, match_network};
use opnterm_discovery::watch::{WatchSettings, WatchState};
use serde_json::{Value, json};

/// The file's name in the data folder.
pub const WATCH_FILE: &str = "network-watch.json";
/// Networks kept, at most.
pub const MAX_NETWORKS: usize = 64;

/// One network's watch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchEntry {
    pub network: i64,
    pub subnet: String,
    pub settings: WatchSettings,
    pub state: WatchState,
}

/// Every watched (or once watched) network.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatchFile {
    pub entries: Vec<WatchEntry>,
}

/// `<data dir>/network-watch.json`.
pub fn watch_path(data_dir: &Path) -> PathBuf {
    data_dir.join(WATCH_FILE)
}

impl WatchFile {
    /// Reads `path`; a missing or unreadable file is empty. The settings
    /// and the state of an entry are read apart, so a timeline a newer
    /// version wrote does not lose the settings.
    pub fn load(path: &Path) -> WatchFile {
        std::fs::read_to_string(path)
            .map(|t| WatchFile::parse(&t))
            .unwrap_or_default()
    }

    pub fn parse(text: &str) -> WatchFile {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return WatchFile::default();
        };
        let entries = v
            .get("networks")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .take(MAX_NETWORKS)
                    .filter_map(|e| {
                        Some(WatchEntry {
                            network: e.get("network")?.as_i64()?,
                            subnet: e.get("subnet")?.as_str()?.to_string(),
                            settings: e
                                .get("settings")
                                .and_then(|s| {
                                    serde_json::from_value::<WatchSettings>(s.clone()).ok()
                                })
                                .unwrap_or_default()
                                .clean(),
                            state: e
                                .get("state")
                                .and_then(|s| serde_json::from_value(s.clone()).ok())
                                .unwrap_or_default(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        WatchFile { entries }
    }

    pub fn to_json(&self) -> String {
        let networks: Vec<Value> = self
            .entries
            .iter()
            .map(|e| {
                json!({
                    "network": e.network,
                    "subnet": e.subnet,
                    "settings": e.settings,
                    "state": e.state,
                })
            })
            .collect();
        serde_json::to_string(&json!({ "version": 1, "networks": networks })).unwrap_or_default()
    }

    /// Writes `path` atomically (temporary file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("json.tmp");
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(self.to_json().as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)
    }

    /// The entry for `row`, if there is one for that network.
    pub fn get(&self, row: &NetworkRow) -> Option<&WatchEntry> {
        self.entries
            .iter()
            .find(|e| e.network == row.id && e.subnet == row.subnet)
    }

    /// The entry for `row`, made (not watched) if missing.
    pub fn entry(&mut self, row: &NetworkRow) -> &mut WatchEntry {
        let i = match self
            .entries
            .iter()
            .position(|e| e.network == row.id && e.subnet == row.subnet)
        {
            Some(i) => i,
            None => {
                self.entries.retain(|e| e.network != row.id);
                if self.entries.len() >= MAX_NETWORKS
                    && let Some(i) = self.entries.iter().position(|e| !e.settings.on)
                {
                    self.entries.remove(i);
                }
                self.entries.push(WatchEntry {
                    network: row.id,
                    subnet: row.subnet.clone(),
                    settings: WatchSettings::default(),
                    state: WatchState::default(),
                });
                self.entries.len() - 1
            }
        };
        &mut self.entries[i]
    }

    /// Drops entries whose network is no longer remembered (or is another
    /// network now). Returns whether any went.
    pub fn prune(&mut self, rows: &[NetworkRow]) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| {
            rows.iter()
                .any(|r| r.id == e.network && r.subnet == e.subnet)
        });
        self.entries.len() != before
    }

    /// Whether any network is watched.
    pub fn any_on(&self) -> bool {
        self.entries.iter().any(|e| e.settings.on)
    }
}

/// A network this computer is on now (from `netinfo::attached`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    /// `192.168.1.0/24`.
    pub subnet: String,
    pub gateway_mac: Option<String>,
    pub wifi: Option<String>,
}

/// The watched network this computer is on, of the networks it is
/// attached to (`attached`, preferred first): recognised among `rows` as
/// a scan of it would be, by subnet and gateway MAC. `None` when it is on
/// none of them, or cannot tell which (then nothing is swept).
pub fn watched_here<'a>(
    rows: &'a [NetworkRow],
    file: &WatchFile,
    attached: &[Attached],
) -> Option<(&'a NetworkRow, Attached)> {
    attached.iter().find_map(|id| {
        let seen = SeenNetwork {
            subnet: &id.subnet,
            gateway_mac: id.gateway_mac.as_deref(),
            wifi: id.wifi.as_deref(),
        };
        let NetworkMatch::Known(n) = match_network(rows, &seen) else {
            return None;
        };
        let row = rows.iter().find(|r| r.id == n)?;
        file.get(row)
            .is_some_and(|e| e.settings.on)
            .then(|| (row, id.clone()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, subnet: &str, mac: Option<&str>) -> NetworkRow {
        NetworkRow {
            id,
            subnet: subnet.into(),
            gateway_mac: mac.map(str::to_string),
            wifi: None,
            name: None,
            first_seen: 0,
            last_seen: 0,
            devices: 0,
        }
    }

    fn ident(subnet: &str, mac: Option<&str>) -> Attached {
        Attached {
            subnet: subnet.into(),
            gateway_mac: mac.map(str::to_string),
            wifi: None,
        }
    }

    #[test]
    fn only_a_watched_network_this_computer_is_on() {
        let rows = vec![
            row(1, "192.168.1.0/24", Some("a4:83:e7:01:02:03")),
            row(2, "192.168.1.0/24", Some("02:00:00:00:00:09")),
        ];
        let mut f = WatchFile::default();
        f.entry(&rows[0]).settings.on = true;
        // Home's router: watched.
        let home = [ident("192.168.1.0/24", Some("a4:83:e7:01:02:03"))];
        assert_eq!(watched_here(&rows, &f, &home).map(|(r, _)| r.id), Some(1));
        // Same addresses, another router (a café): not watched.
        let cafe = [ident("192.168.1.0/24", Some("02:00:00:00:00:09"))];
        assert!(watched_here(&rows, &f, &cafe).is_none());
        // The router's MAC not known: the two cannot be told apart.
        let unsure = [ident("192.168.1.0/24", None)];
        assert!(watched_here(&rows, &f, &unsure).is_none());
        // Not on any network.
        assert!(watched_here(&rows, &f, &[]).is_none());
    }

    #[test]
    fn round_trip_and_a_reused_id_is_dropped() {
        let rows = [row(1, "192.168.1.0/24", None)];
        let mut f = WatchFile::default();
        let e = f.entry(&rows[0]);
        e.settings.on = true;
        e.settings.known.insert("mac:aa".into());
        let back = WatchFile::parse(&f.to_json());
        assert_eq!(back, f);
        // The network was forgotten and its id went to another one.
        let other = [row(1, "10.0.0.0/24", None)];
        let mut g = back.clone();
        assert!(g.get(&other[0]).is_none());
        assert!(g.prune(&other));
        assert!(g.entries.is_empty());
        // A state from a newer version: the settings stay.
        let odd = r#"{"networks":[{"network":1,"subnet":"192.168.1.0/24","settings":{"on":true},"state":{"events":[{"kind":"later"}]}}]}"#;
        let h = WatchFile::parse(odd);
        assert!(h.entries[0].settings.on);
        assert!(h.entries[0].state.events.is_empty());
        assert_eq!(WatchFile::parse("not json"), WatchFile::default());
    }
}
