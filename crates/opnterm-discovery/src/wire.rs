// SPDX-License-Identifier: GPL-3.0-or-later
//! Devices as the server's discovery API sends them
//! (`opnterm_proto::discovery::Device`), to and from the app's
//! [`DiscoveredDevice`], so the server and the web page share the app's
//! type guess, columns and actions.

use std::net::Ipv4Addr;

use opnterm_proto::discovery::{Device, DeviceStatus as WireStatus, WebPage as WirePage};

use crate::device_kind::{DeviceKind, Guess};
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
        device_model: d.device_model.clone(),
        os_version: d.os_version.clone(),
        ping: d.ping,
        rtt_us: d.rtt_us,
        open_ports: d.open_ports.clone(),
        mac: d.mac.clone(),
        mac_source: d.mac_source.clone(),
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
        smb_os: d.smb_os.clone(),
        domain: d.domain.clone(),
        smb1: d.smb1,
        clock_skew_ms: d.clock_skew_ms,
        uptime_s: d.uptime_s,
        gateway: d.gateway,
        forwards: d.forwards,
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
        addresses: Vec::new(),
        other_names: Vec::new(),
        kinds_seen: Vec::new(),
    }
}

/// The app's form of a device from the server, its type guessed again
/// here (the server's guess came from the same rules). `None` when its
/// address is not an IPv4 address.
pub fn from_wire(d: &Device) -> Option<DiscoveredDevice> {
    let mut out = fields(d)?;
    out.refresh_guess();
    Some(out)
}

/// Like [`from_wire`], with the type and OS as the server guessed them
/// (the web page, which does not run the rules itself).
pub fn from_wire_as_sent(d: &Device) -> Option<DiscoveredDevice> {
    let mut out = fields(d)?;
    out.guess = Guess {
        kind: DeviceKind::from_key(&d.kind).unwrap_or_default(),
        confidence: d.confidence.unwrap_or(0),
        os: d.os.clone(),
        os_detail: None,
        os_version: None,
        why: d
            .why
            .split(" + ")
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect(),
        os_why: Vec::new(),
    };
    Some(out)
}

fn fields(d: &Device) -> Option<DiscoveredDevice> {
    let addr: Ipv4Addr = d.addr.parse().ok()?;
    Some(DiscoveredDevice {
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
        device_model: d.device_model.clone(),
        os_version: d.os_version.clone(),
        ping: d.ping,
        rtt_us: d.rtt_us,
        open_ports: d.open_ports.clone(),
        mac: d.mac.clone(),
        mac_source: d.mac_source.clone(),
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
        gateway: d.gateway,
        forwards: d.forwards,
        smb_os: d.smb_os.clone(),
        domain: d.domain.clone(),
        smb1: d.smb1,
        clock_skew_ms: d.clock_skew_ms,
        uptime_s: d.uptime_s,
        guess: Default::default(),
        user_name: d.user_name.clone(),
        user_kind: d.user_kind.as_deref().and_then(DeviceKind::from_key),
        user_notes: d.user_notes.clone(),
        guessed_from: 0,
    })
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
        assert_eq!(back.mac_source, None);
        let mut routed = d.clone();
        routed.mac_source = Some("from the router's ARP table".into());
        assert_eq!(
            from_wire(&to_wire(&routed)).unwrap().mac_source,
            routed.mac_source
        );
        // And through JSON.
        let json = serde_json::to_string(&w).unwrap();
        let again: Device = serde_json::from_str(&json).unwrap();
        assert_eq!(again, w);
    }

    fn windows_pc() -> DiscoveredDevice {
        let mut d = DiscoveredDevice {
            addr: Some(Ipv4Addr::new(192, 168, 1, 30)),
            open_ports: vec![445],
            smb_os: Some("Windows 11 (22631)".into()),
            domain: Some("EXAMPLE".into()),
            smb1: Some(false),
            clock_skew_ms: Some(-250),
            uptime_s: Some(86_400),
            gateway: true,
            forwards: true,
            answering: true,
            ..Default::default()
        };
        d.refresh_guess();
        d
    }

    #[test]
    fn new_details_cross_the_wire() {
        let d = windows_pc();
        let w = to_wire(&d);
        let json = serde_json::to_string(&w).unwrap();
        let again: Device = serde_json::from_str(&json).unwrap();
        for back in [
            from_wire(&again).unwrap(),
            from_wire_as_sent(&again).unwrap(),
        ] {
            assert_eq!(back.smb_os, d.smb_os);
            assert_eq!(back.domain, d.domain);
            assert_eq!(back.smb1, Some(false));
            assert_eq!(back.clock_skew_ms, Some(-250));
            assert_eq!(back.uptime_s, Some(86_400));
            assert!(back.gateway && back.forwards);
        }
    }

    #[test]
    fn nothing_new_is_sent_when_nothing_is_known() {
        let json = serde_json::to_string(&to_wire(&printer())).unwrap();
        for key in [
            "smb_os",
            "domain",
            "smb1",
            "clock_skew_ms",
            "uptime_s",
            "\"gateway\"",
            "\"forwards\"",
        ] {
            assert!(!json.contains(key), "{key}");
        }
    }

    #[test]
    fn older_wire_devices_still_load() {
        // What an older server sent: none of the new keys.
        let mut json: serde_json::Value = serde_json::to_value(to_wire(&windows_pc())).unwrap();
        let object = json.as_object_mut().unwrap();
        for key in [
            "smb_os",
            "domain",
            "smb1",
            "clock_skew_ms",
            "uptime_s",
            "gateway",
            "forwards",
        ] {
            assert!(object.remove(key).is_some(), "{key}");
        }
        let w: Device = serde_json::from_value(json).unwrap();
        let d = from_wire(&w).unwrap();
        assert_eq!(
            (d.smb_os, d.domain, d.smb1, d.clock_skew_ms, d.uptime_s),
            (None, None, None, None, None)
        );
        assert!(!d.gateway && !d.forwards);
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
    fn the_page_keeps_the_servers_guess() {
        let d = printer();
        let mut w = to_wire(&d);
        // A guess the rules would not make from these signals: kept as sent.
        w.kind = "router".into();
        w.kind_label = "Router".into();
        w.os = Some("Linux (OpenWrt)".into());
        w.confidence = Some(60);
        w.why = "port 80 + _ipp".into();
        let back = from_wire_as_sent(&w).unwrap();
        assert_eq!(back.kind(), DeviceKind::Router);
        assert_eq!(back.confidence(), Some(60));
        assert_eq!(back.guess.os_text().as_deref(), Some("Linux (OpenWrt)"));
        assert_eq!(back.guess.why, vec!["port 80", "_ipp"]);
        // The user's type still wins.
        w.user_kind = Some("nas".into());
        let back = from_wire_as_sent(&w).unwrap();
        assert_eq!((back.kind(), back.confidence()), (DeviceKind::Nas, None));
        w.why = String::new();
        assert!(from_wire_as_sent(&w).unwrap().guess.why.is_empty());
        w.addr = "fe80::1".into();
        assert!(from_wire_as_sent(&w).is_none());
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
