// SPDX-License-Identifier: GPL-3.0-or-later
//! Devices as the server's discovery API sends them
//! (`opnterm_proto::discovery::Device`), to and from the app's
//! [`DiscoveredDevice`], so the server and the web page share the app's
//! type guess, columns and actions.

use std::net::Ipv4Addr;

use opnterm_proto::discovery::{Device, DeviceStatus as WireStatus, WebPage as WirePage};

use crate::device_kind::DeviceKind;
use crate::discovery::{DiscoveredDevice, WebPage};
use crate::inventory::{DeviceStatus, change_text};

/// The wire form of `d` (its key, network and status are the caller's).
pub fn to_wire(d: &DiscoveredDevice) -> Device {
    let kind = d.kind();
    Device {
        key: None,
        network: None,
        addr: d.ip().to_string(),
        name: d.name.clone(),
        names: d.names.clone(),
        host_names: d.host_names.clone(),
        services: d.services.clone(),
        upnp_model: d.upnp_model.clone(),
        upnp_manufacturer: d.upnp_manufacturer.clone(),
        upnp_type: d.upnp_type.clone(),
        workgroup: d.workgroup.clone(),
        sys_descr: d.sys_descr.clone(),
        ping: d.ping,
        rtt_us: d.rtt_us,
        open_ports: d.open_ports.clone(),
        mac: d.mac.clone(),
        vendor: d.vendor.clone(),
        arp_only: d.arp_only,
        first_seen_ms: d.first_seen,
        last_seen_ms: d.last_seen,
        answering: d.answering,
        ssh_banner: d.ssh_banner.clone(),
        ssh_port: d.ssh_port,
        web: d
            .web
            .iter()
            .map(|w| WirePage {
                port: w.port,
                server: w.server.clone(),
                title: w.title.clone(),
                realm: w.realm.clone(),
            })
            .collect(),
        ttl: d.ttl,
        kind: kind.key().to_string(),
        kind_label: kind.label().to_string(),
        os: d.guess.os_text(),
        confidence: d.confidence(),
        why: d.guess.why_text(),
        user_name: d.user_name.clone(),
        user_kind: d.user_kind.map(|k| k.key().to_string()),
        user_notes: d.user_notes.clone(),
        status: WireStatus::Known,
        heard: Vec::new(),
        dhcp_hostname: None,
        dhcp_vendor: None,
    }
}

/// The app's form of a device from the server, its type guessed again
/// here (the server's guess came from the same rules). `None` when its
/// address is not an IPv4 address.
pub fn from_wire(d: &Device) -> Option<DiscoveredDevice> {
    let addr: Ipv4Addr = d.addr.parse().ok()?;
    let mut out = DiscoveredDevice {
        addr: Some(addr),
        name: d.name.clone(),
        names: d.names.clone(),
        host_names: d.host_names.clone(),
        services: d.services.clone(),
        upnp_model: d.upnp_model.clone(),
        upnp_manufacturer: d.upnp_manufacturer.clone(),
        upnp_type: d.upnp_type.clone(),
        workgroup: d.workgroup.clone(),
        sys_descr: d.sys_descr.clone(),
        ping: d.ping,
        rtt_us: d.rtt_us,
        open_ports: d.open_ports.clone(),
        mac: d.mac.clone(),
        vendor: d.vendor.clone(),
        arp_only: d.arp_only,
        first_seen: d.first_seen_ms,
        last_seen: d.last_seen_ms,
        answering: d.answering,
        ssh_banner: d.ssh_banner.clone(),
        ssh_port: d.ssh_port,
        probed: Vec::new(),
        web: d
            .web
            .iter()
            .map(|w| WebPage {
                port: w.port,
                server: w.server.clone(),
                title: w.title.clone(),
                realm: w.realm.clone(),
            })
            .collect(),
        ttl: d.ttl,
        guess: Default::default(),
        user_name: d.user_name.clone(),
        user_kind: d.user_kind.as_deref().and_then(DeviceKind::from_key),
        user_notes: d.user_notes.clone(),
        guessed_from: 0,
    };
    out.refresh_guess();
    Some(out)
}

/// An inventory status on the wire, its changes as sentences.
pub fn status_to_wire(s: &DeviceStatus) -> WireStatus {
    match s {
        DeviceStatus::New => WireStatus::New,
        DeviceStatus::Known => WireStatus::Known,
        DeviceStatus::Changed(c) => WireStatus::Changed(c.iter().map(change_text).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::Change;

    fn printer() -> DiscoveredDevice {
        let mut d = DiscoveredDevice {
            addr: Some(Ipv4Addr::new(192, 168, 1, 20)),
            name: Some("Office printer".into()),
            names: vec![("Bonjour".into(), "Office printer".into())],
            services: vec!["_ipp._tcp".into()],
            open_ports: vec![80, 631],
            mac: Some("a4:83:e7:01:02:03".into()),
            ping: true,
            answering: true,
            first_seen: 1,
            last_seen: 2,
            web: vec![WebPage {
                port: 80,
                title: Some("Printer".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        d.refresh_guess();
        d
    }

    #[test]
    fn a_device_survives_the_wire() {
        let d = printer();
        let w = to_wire(&d);
        assert_eq!(w.addr, "192.168.1.20");
        assert_eq!(w.kind, d.kind().key());
        let back = from_wire(&w).unwrap();
        assert_eq!(back.ip(), d.ip());
        assert_eq!(back.open_ports, d.open_ports);
        assert_eq!(back.web, d.web);
        assert_eq!(back.kind(), d.kind());
        // And through JSON.
        let json = serde_json::to_string(&w).unwrap();
        let again: Device = serde_json::from_str(&json).unwrap();
        assert_eq!(again, w);
    }

    #[test]
    fn the_users_type_wins() {
        let mut d = printer();
        d.user_kind = Some(DeviceKind::Nas);
        let w = to_wire(&d);
        assert_eq!(w.kind, "nas");
        assert_eq!(w.user_kind.as_deref(), Some("nas"));
        assert_eq!(w.confidence, None);
        assert_eq!(from_wire(&w).unwrap().kind(), DeviceKind::Nas);
    }

    #[test]
    fn a_bad_address_is_none() {
        let w = Device {
            addr: "not an address".into(),
            ..Default::default()
        };
        assert!(from_wire(&w).is_none());
    }

    #[test]
    fn statuses_carry_their_sentences() {
        let s = status_to_wire(&DeviceStatus::Changed(vec![Change::PortsOpened(vec![22])]));
        assert_eq!(s, WireStatus::Changed(vec!["Port 22 opened".into()]));
        assert_eq!(status_to_wire(&DeviceStatus::New), WireStatus::New);
    }
}
