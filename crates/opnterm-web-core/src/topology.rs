// SPDX-License-Identifier: GPL-3.0-or-later
//! The Discovery tab's map of the network (the server's topology,
//! [`opnterm_proto::discovery::Topology`]): where each box and line goes,
//! worked out here and drawn by the page as SVG in the skin's colours.
//!
//! The switches stand in a row; links between them arc above, labelled
//! with their ports. Under each switch hang its ports that have something
//! on them other than another switch: neighbours that told it about
//! themselves (access points, phones, routers it does not poll) and the
//! inventory's devices plugged in there.

use opnterm_proto::discovery::{
    SnmpVersion, Switch, SwitchRequest, Topology, TopologyNeighbour, TopologyPort,
};

const MARGIN: f64 = 20.0;
/// Room above the switches for the links' arcs.
const TOP: f64 = 96.0;
const SWITCH_W: f64 = 188.0;
const SWITCH_H: f64 = 52.0;
const COLUMN_W: f64 = 176.0;
const PORT_Y: f64 = TOP + SWITCH_H + 36.0;
const PORT_H: f64 = 26.0;
const ITEM_H: f64 = 40.0;
const ITEM_GAP: f64 = 6.0;
const SWITCH_GAP: f64 = 56.0;
/// Devices listed under one port; the rest are counted.
pub const MAX_DEVICES: usize = 10;
/// Characters of a box's line.
const CLIP: usize = 24;

/// A box on the map.
#[derive(Debug, Clone, PartialEq)]
pub struct MapBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Its CSS classes: `map-switch`, `map-port`, `map-neighbour
    /// map-access_point`, `map-device`, `map-more`.
    pub class: String,
    pub title: String,
    pub sub: Option<String>,
    /// Everything about it, for the tooltip.
    pub hint: String,
    /// A device's MAC address (the page picks it in the table).
    pub mac: Option<String>,
}

/// A line from a switch to one of its ports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wire {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

/// A label at a point.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub x: f64,
    pub y: f64,
    pub text: String,
}

/// A link between two switches: an arc (an SVG path) and its ports.
#[derive(Debug, Clone, PartialEq)]
pub struct MapLink {
    pub path: String,
    pub a: Label,
    pub b: Option<Label>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Map {
    pub width: f64,
    pub height: f64,
    pub boxes: Vec<MapBox>,
    pub wires: Vec<Wire>,
    pub links: Vec<MapLink>,
}

fn clip(s: &str) -> String {
    if s.chars().count() <= CLIP {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(CLIP - 1).collect();
        t.push('\u{2026}');
        t
    }
}

/// The words for a neighbour's kind.
pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "switch" => "Switch",
        "router" => "Router",
        "access_point" => "Access point",
        "phone" => "Phone",
        "host" => "Computer",
        _ => "Device",
    }
}

/// A port is drawn when it has something on it besides a polled switch.
fn shown(p: &TopologyPort) -> bool {
    p.neighbours.iter().any(|n| n.switch.is_none()) || !p.devices.is_empty() || p.hidden > 0
}

fn neighbour_box(n: &TopologyNeighbour, x: f64, y: f64) -> MapBox {
    let name = n
        .name
        .clone()
        .unwrap_or_else(|| kind_label(&n.kind).to_string());
    let sub = match &n.address {
        Some(a) => format!("{} \u{b7} {a}", kind_label(&n.kind)),
        None => kind_label(&n.kind).to_string(),
    };
    let mut hint = format!("{name} ({}, {})", kind_label(&n.kind), n.protocol);
    if let Some(p) = &n.port {
        hint.push_str(&format!("\nIts port: {p}"));
    }
    if let Some(d) = &n.description {
        hint.push_str(&format!("\n{d}"));
    }
    MapBox {
        x,
        y,
        w: COLUMN_W - 16.0,
        h: ITEM_H,
        class: format!("map-neighbour map-{}", n.kind),
        title: clip(&name),
        sub: Some(clip(&sub)),
        hint,
        mac: None,
    }
}

/// Where everything goes.
pub fn layout(t: &Topology) -> Map {
    let mut map = Map::default();
    let mut centre: Vec<(uuid::Uuid, f64)> = Vec::new();
    let mut x0 = MARGIN;
    let mut bottom = TOP + SWITCH_H;
    for s in &t.switches {
        let cols: Vec<&TopologyPort> = s.ports.iter().filter(|p| shown(p)).collect();
        let block = SWITCH_W.max(cols.len() as f64 * COLUMN_W);
        let sx = x0 + (block - SWITCH_W) / 2.0;
        let cx = sx + SWITCH_W / 2.0;
        centre.push((s.id, cx));
        let mut hint = format!("{}\n{}", s.name, s.address);
        if let Some(e) = &s.error {
            hint.push_str(&format!("\nLast poll: {e}"));
        }
        map.boxes.push(MapBox {
            x: sx,
            y: TOP,
            w: SWITCH_W,
            h: SWITCH_H,
            class: if s.error.is_some() {
                "map-switch map-error".into()
            } else {
                "map-switch".into()
            },
            title: clip(&s.name),
            sub: Some(s.address.clone()),
            hint,
            mac: None,
        });
        for (j, p) in cols.iter().enumerate() {
            let px = x0 + j as f64 * COLUMN_W + 8.0;
            let w = COLUMN_W - 16.0;
            map.wires.push(Wire {
                x1: cx,
                y1: TOP + SWITCH_H,
                x2: px + w / 2.0,
                y2: PORT_Y,
            });
            map.boxes.push(MapBox {
                x: px,
                y: PORT_Y,
                w,
                h: PORT_H,
                class: "map-port".into(),
                title: clip(&p.name),
                sub: None,
                hint: format!("{}, port {}", s.name, p.name),
                mac: None,
            });
            let mut y = PORT_Y + PORT_H + 12.0;
            for n in p.neighbours.iter().filter(|n| n.switch.is_none()) {
                map.boxes.push(neighbour_box(n, px, y));
                y += ITEM_H + ITEM_GAP;
            }
            for d in p.devices.iter().take(MAX_DEVICES) {
                let title = d.name.clone().unwrap_or_else(|| d.mac.clone());
                let sub = match (&d.ip, &d.name) {
                    (Some(ip), _) => ip.clone(),
                    (None, Some(_)) => d.mac.clone(),
                    (None, None) => "Not in the inventory".into(),
                };
                map.boxes.push(MapBox {
                    x: px,
                    y,
                    w,
                    h: ITEM_H,
                    class: "map-device".into(),
                    title: clip(&title),
                    sub: Some(clip(&sub)),
                    hint: format!(
                        "{title}\n{}{}",
                        d.mac,
                        d.ip.as_ref().map(|i| format!("\n{i}")).unwrap_or_default()
                    ),
                    mac: Some(d.mac.clone()),
                });
                y += ITEM_H + ITEM_GAP;
            }
            let more = p.devices.len().saturating_sub(MAX_DEVICES);
            let extra = [
                (
                    more,
                    if more == 1 {
                        "1 more device".to_string()
                    } else {
                        format!("{more} more devices")
                    },
                ),
                (
                    p.hidden as usize,
                    if p.hidden == 1 {
                        "1 device you do not see".to_string()
                    } else {
                        format!("{} devices you do not see", p.hidden)
                    },
                ),
            ];
            for (n, text) in extra {
                if n > 0 {
                    map.boxes.push(MapBox {
                        x: px,
                        y,
                        w,
                        h: PORT_H,
                        class: "map-more".into(),
                        title: text.clone(),
                        sub: None,
                        hint: text,
                        mac: None,
                    });
                    y += PORT_H + ITEM_GAP;
                }
            }
            bottom = bottom.max(y);
        }
        x0 += block + SWITCH_GAP;
    }
    let at = |id: uuid::Uuid| centre.iter().position(|(i, _)| *i == id);
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for l in &t.links {
        let (Some(ia), Some(ib)) = (at(l.a), at(l.b)) else {
            continue;
        };
        let (ax, bx) = (centre[ia].1, centre[ib].1);
        // Further apart, higher; a second link between the same two, higher
        // again.
        let again = pairs
            .iter()
            .filter(|p| **p == (ia.min(ib), ia.max(ib)))
            .count() as f64;
        pairs.push((ia.min(ib), ia.max(ib)));
        let span = (ia as f64 - ib as f64).abs();
        let cy = (TOP - 40.0 - 14.0 * (span - 1.0) - 16.0 * again).max(6.0);
        let mid = (ax + bx) / 2.0;
        // The arc's points a little way from each end, for the labels.
        let point = |t: f64| {
            let x = (1.0 - t).powi(2) * ax + 2.0 * (1.0 - t) * t * mid + t * t * bx;
            let y = (1.0 - t).powi(2) * TOP + 2.0 * (1.0 - t) * t * cy + t * t * TOP;
            (x, y)
        };
        let (lax, lay) = point(0.18);
        let (lbx, lby) = point(0.82);
        map.links.push(MapLink {
            path: format!("M {ax:.1} {TOP:.1} Q {mid:.1} {cy:.1} {bx:.1} {TOP:.1}"),
            a: Label {
                x: lax,
                y: lay - 6.0,
                text: clip(&l.a_port),
            },
            b: l.b_port.as_ref().map(|p| Label {
                x: lbx,
                y: lby - 6.0,
                text: clip(p),
            }),
        });
    }
    map.width = (x0 - SWITCH_GAP + MARGIN).max(SWITCH_W + 2.0 * MARGIN);
    map.height = bottom + MARGIN;
    map
}

/// Where the device with MAC address `mac` is plugged in: "sw-core, port
/// ge-0/0/1".
pub fn plugged_into(t: &Topology, mac: &str) -> Option<String> {
    let mac = mac.to_ascii_lowercase();
    t.switches.iter().find_map(|s| {
        s.ports
            .iter()
            .find(|p| p.devices.iter().any(|d| d.mac == mac))
            .map(|p| format!("{}, port {}", s.name, p.name))
    })
}

/// The switch form's fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwitchForm {
    pub name: String,
    pub address: String,
    pub port: String,
    pub v3: bool,
    pub community: String,
    pub user: String,
    /// `""`, `sha` or `sha256`.
    pub auth: String,
    pub auth_password: String,
    /// `""` or `aes`.
    pub privacy: String,
    pub privacy_password: String,
}

impl SwitchForm {
    /// A saved switch, to change (its secrets are not sent back: left
    /// empty, they stay as saved).
    pub fn of(s: &Switch) -> SwitchForm {
        SwitchForm {
            name: s.name.clone(),
            address: s.address.clone(),
            port: s.port.to_string(),
            v3: s.version == SnmpVersion::V3,
            user: s.v3_user.clone().unwrap_or_default(),
            auth: s.auth.clone().unwrap_or_default(),
            privacy: s.privacy.clone().unwrap_or_default(),
            ..SwitchForm::default()
        }
    }

    /// What is sent; the port must be a number.
    pub fn request(&self) -> Result<SwitchRequest, String> {
        let port = match self.port.trim() {
            "" => None,
            p => Some(
                p.parse::<u16>()
                    .ok()
                    .filter(|p| *p > 0)
                    .ok_or("The SNMP port is a number from 1 to 65535.")?,
            ),
        };
        let some = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
        Ok(if self.v3 {
            SwitchRequest {
                name: self.name.trim().into(),
                address: self.address.trim().into(),
                port,
                version: SnmpVersion::V3,
                v3_user: some(self.user.trim()),
                auth: some(&self.auth),
                auth_password: some(&self.auth_password),
                privacy: some(&self.privacy).filter(|_| !self.auth.is_empty()),
                privacy_password: some(&self.privacy_password),
                ..SwitchRequest::default()
            }
        } else {
            SwitchRequest {
                name: self.name.trim().into(),
                address: self.address.trim().into(),
                port,
                version: SnmpVersion::V2c,
                community: some(&self.community),
                ..SwitchRequest::default()
            }
        })
    }
}

/// How the last poll went, for the switch list.
pub fn poll_text(s: &Switch, now_ms: i64) -> String {
    match (&s.error, s.last_poll_ms) {
        (Some(e), _) => format!("Not polled: {e}"),
        (None, None) => "Not polled yet".into(),
        (None, Some(t)) => {
            let mins = (now_ms - t).max(0) / 60_000;
            match mins {
                0 => "Polled just now".into(),
                1 => "Polled a minute ago".into(),
                m if m < 120 => format!("Polled {m} minutes ago"),
                m => format!("Polled {} hours ago", m / 60),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::discovery::{Link, PortDevice, TopologySwitch};
    use uuid::Uuid;

    fn topo() -> Topology {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let port = |name: &str, uplink: bool| TopologyPort {
            index: 1,
            name: name.into(),
            uplink,
            neighbours: Vec::new(),
            devices: Vec::new(),
            hidden: 0,
        };
        let mut up = port("ge-0/0/48", true);
        up.neighbours.push(TopologyNeighbour {
            protocol: "LLDP".into(),
            name: Some("sw-access".into()),
            port: Some("Gi0/1".into()),
            address: None,
            description: None,
            kind: "switch".into(),
            switch: Some(b),
        });
        let mut ap = port("ge-0/0/2", false);
        ap.neighbours.push(TopologyNeighbour {
            protocol: "LLDP".into(),
            name: Some("ap-lobby".into()),
            port: None,
            address: Some("10.0.0.40".into()),
            description: None,
            kind: "access_point".into(),
            switch: None,
        });
        ap.hidden = 2;
        let mut desk = port("ge-0/0/1", false);
        desk.devices = (0..12)
            .map(|i| PortDevice {
                mac: format!("52:54:00:00:00:{i:02x}"),
                name: (i == 0).then(|| "Ana's PC".into()),
                ip: (i == 0).then(|| "10.0.0.12".into()),
                kind: None,
            })
            .collect();
        let mut gi7 = port("Gi0/7", false);
        gi7.devices.push(PortDevice {
            mac: "52:54:00:00:00:44".into(),
            name: None,
            ip: None,
            kind: None,
        });
        Topology {
            switches: vec![
                TopologySwitch {
                    id: a,
                    name: "sw-core".into(),
                    address: "10.0.0.2".into(),
                    last_poll_ms: Some(1),
                    error: None,
                    ports: vec![desk, ap, up],
                },
                TopologySwitch {
                    id: b,
                    name: "sw-access".into(),
                    address: "10.0.0.3".into(),
                    last_poll_ms: Some(1),
                    error: Some("the switch did not answer".into()),
                    ports: vec![gi7],
                },
            ],
            links: vec![Link {
                a,
                a_port: "ge-0/0/48".into(),
                b,
                b_port: Some("Gi0/1".into()),
            }],
        }
    }

    #[test]
    fn the_map_has_every_switch_port_and_device() {
        let m = layout(&topo());
        let titles = |class: &str| -> Vec<String> {
            m.boxes
                .iter()
                .filter(|b| b.class.split(' ').any(|c| c == class))
                .map(|b| b.title.clone())
                .collect()
        };
        assert_eq!(titles("map-switch"), ["sw-core", "sw-access"]);
        // The uplink to a polled switch is a link, not a column.
        assert_eq!(titles("map-port"), ["ge-0/0/1", "ge-0/0/2", "Gi0/7"]);
        assert_eq!(titles("map-access_point"), ["ap-lobby"]);
        let devices = titles("map-device");
        assert_eq!(devices.len(), MAX_DEVICES + 1);
        assert_eq!(devices[0], "Ana's PC");
        assert!(devices.contains(&"52:54:00:00:00:44".to_string()));
        assert_eq!(
            titles("map-more"),
            ["2 more devices", "2 devices you do not see"]
        );
        assert!(m.boxes.iter().any(|b| b.class == "map-switch map-error"));
        assert_eq!(m.wires.len(), 3);
        assert_eq!(m.links.len(), 1);
        let l = &m.links[0];
        assert!(l.path.starts_with("M "), "{}", l.path);
        assert_eq!(l.a.text, "ge-0/0/48");
        assert_eq!(l.b.as_ref().unwrap().text, "Gi0/1");
        // Everything inside the drawing, the arc's top too.
        for b in &m.boxes {
            assert!(b.x >= 0.0 && b.x + b.w <= m.width, "{b:?}");
            assert!(b.y >= 0.0 && b.y + b.h <= m.height, "{b:?}");
        }
        assert!(l.a.y > 0.0);
    }

    #[test]
    fn where_a_device_is_plugged_in() {
        let t = topo();
        assert_eq!(
            plugged_into(&t, "52:54:00:00:00:44").as_deref(),
            Some("sw-access, port Gi0/7")
        );
        assert_eq!(
            plugged_into(&t, "52:54:00:00:00:00").as_deref(),
            Some("sw-core, port ge-0/0/1")
        );
        assert_eq!(plugged_into(&t, "ff:ff:ff:ff:ff:ff"), None);
        assert_eq!(layout(&Topology::default()).boxes.len(), 0);
    }

    #[test]
    fn the_switch_form() {
        let mut f = SwitchForm {
            name: " core ".into(),
            address: "10.0.0.2".into(),
            community: "lab-ro".into(),
            ..SwitchForm::default()
        };
        let r = f.request().unwrap();
        assert_eq!(
            (r.name.as_str(), r.port, r.version),
            ("core", None, SnmpVersion::V2c)
        );
        assert_eq!(r.community.as_deref(), Some("lab-ro"));
        f.port = "0".into();
        assert!(f.request().is_err());
        f.port = "1161".into();
        f.v3 = true;
        f.user = "ops".into();
        f.privacy = "aes".into();
        f.privacy_password = "secret12".into();
        // No privacy without authentication.
        let r = f.request().unwrap();
        assert_eq!(
            (r.port, r.v3_user.as_deref(), r.privacy),
            (Some(1161), Some("ops"), None)
        );
        assert_eq!(r.community, None);
        // A saved switch's secrets are not in the form.
        let s = Switch {
            id: Uuid::nil(),
            name: "core".into(),
            address: "10.0.0.2".into(),
            port: 161,
            version: SnmpVersion::V3,
            v3_user: Some("ops".into()),
            auth: Some("sha256".into()),
            privacy: Some("aes".into()),
            last_poll_ms: Some(0),
            error: None,
            sys_name: None,
            sys_descr: None,
        };
        let f = SwitchForm::of(&s);
        assert!(f.v3 && f.auth_password.is_empty() && f.privacy == "aes");
        assert_eq!(poll_text(&s, 3 * 60_000), "Polled 3 minutes ago");
    }
}
