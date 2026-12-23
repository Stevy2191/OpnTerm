// SPDX-License-Identifier: GPL-3.0-or-later
//! Device type and OS: the built-in rule table parses and every pattern
//! compiles; recorded signal sets of common devices get the right type and
//! OS; bad rule files are refused; overrides win over the guess.

use std::net::Ipv4Addr;

use opnterm_state::device_kind::*;
use opnterm_state::discovery::*;

/// A recorded device: what a scan of it found.
#[derive(Default)]
struct Rec {
    vendor: Option<&'static str>,
    ports: &'static [u16],
    services: &'static [&'static str],
    names: &'static [(&'static str, &'static str)],
    upnp_type: Option<&'static str>,
    ssh: Option<&'static str>,
    web: Option<(u16, Option<&'static str>, Option<&'static str>)>,
    ttl: Option<u8>,
    /// The model it announces over Bonjour.
    model: Option<&'static str>,
    /// The OS version it announces over Bonjour.
    os_version: Option<&'static str>,
    sys_descr: Option<&'static str>,
    /// It is one of this computer's default gateways.
    gateway: bool,
    /// Its SNMP says it forwards traffic.
    forwards: bool,
}

fn device(r: Rec) -> DiscoveredDevice {
    let mut d = DiscoveredDevice {
        addr: Some(Ipv4Addr::new(192, 168, 1, 50)),
        vendor: r.vendor.map(str::to_string),
        mac: r.vendor.map(|_| "aa:bb:cc:dd:ee:ff".to_string()),
        open_ports: r.ports.to_vec(),
        services: r.services.iter().map(|s| s.to_string()).collect(),
        names: r
            .names
            .iter()
            .map(|(s, n)| (s.to_string(), n.to_string()))
            .collect(),
        name: r.names.first().map(|(_, n)| n.to_string()),
        upnp_type: r.upnp_type.map(str::to_string),
        ssh_banner: r.ssh.map(str::to_string),
        web: r
            .web
            .map(|(port, server, title)| WebPage {
                port,
                server: server.map(str::to_string),
                title: title.map(str::to_string),
                realm: None,
            })
            .into_iter()
            .collect(),
        ttl: r.ttl,
        device_model: r.model.map(str::to_string),
        os_version: r.os_version.map(str::to_string),
        sys_descr: r.sys_descr.map(str::to_string),
        gateway: r.gateway,
        forwards: r.forwards,
        ping: r.ttl.is_some(),
        answering: true,
        ..DiscoveredDevice::default()
    };
    d.refresh_guess();
    d
}

#[track_caller]
fn check(d: &DiscoveredDevice, kind: DeviceKind, os: Option<&str>) {
    let g = &d.guess;
    assert_eq!(g.kind, kind, "type of {g:?}");
    assert_eq!(g.os_text().as_deref(), os, "OS of {g:?}");
    if kind != DeviceKind::Unknown {
        assert!(g.confidence >= 25, "confidence of {g:?}");
        assert!(!g.why.is_empty(), "why of {g:?}");
    }
}

#[test]
fn builtin_rules_parse_and_every_pattern_compiles() {
    let rules = parse_rules(RULES_TOML).expect("rules parse");
    assert!(rules.len() > 200, "{} rules", rules.len());
    assert_eq!(builtin_rules().len(), rules.len());
}

#[test]
fn synology_nas() {
    let d = device(Rec {
        vendor: Some("Synology Incorporated"),
        ports: &[22, 80, 139, 443, 445, 5000, 5001],
        services: &["_afpovertcp._tcp", "_http._tcp", "_smb._tcp"],
        ssh: Some("SSH-2.0-OpenSSH_8.2"),
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::Nas, Some("Synology DSM"));
    let why = d.guess.why_text();
    assert!(why.starts_with("Synology (manufacturer)"), "{why}");
    assert!(why.contains("port 5000") && why.contains("_smb"), "{why}");
    assert!(d.guess.confidence >= 75, "{:?}", d.guess);
}

#[test]
fn hp_printer() {
    let d = device(Rec {
        vendor: Some("HP Inc."),
        ports: &[80, 443, 631, 9100],
        services: &[
            "_ipp._tcp",
            "_pdl-datastream._tcp",
            "_printer._tcp",
            "_uscan._tcp",
        ],
        web: Some((
            80,
            Some("HP HTTP Server; HP Color LaserJet MFP M477fdw - CF379A"),
            Some("HP Color LaserJet MFP M477fdw"),
        )),
        ttl: Some(255),
        ..Rec::default()
    });
    check(&d, DeviceKind::Printer, None);
    assert!(d.guess.confidence >= 75);
}

#[test]
fn ubiquiti_access_point() {
    let d = device(Rec {
        vendor: Some("Ubiquiti Inc"),
        ports: &[22],
        names: &[("DNS", "u6-lite-office.lan")],
        ssh: Some("SSH-2.0-dropbear_2019.78"),
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::AccessPoint, Some("Linux (embedded)"));
}

#[test]
fn cisco_switch_with_cisco_ssh() {
    let d = device(Rec {
        vendor: Some("Cisco Systems, Inc"),
        ports: &[22, 23, 80],
        ssh: Some("SSH-2.0-Cisco-1.25"),
        web: Some((80, Some("cisco-IOS"), None)),
        ttl: Some(255),
        ..Rec::default()
    });
    check(&d, DeviceKind::Switch, Some("Cisco IOS"));
    assert_eq!(device_profile_hint(&d), Some("cisco-ios"));
}

#[test]
fn ubuntu_server() {
    let d = device(Rec {
        vendor: Some("Dell Inc."),
        ports: &[22, 80, 443],
        ssh: Some("SSH-2.0-OpenSSH_8.9p1 Ubuntu-3ubuntu0.6"),
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::LinuxServer, Some("Linux (Ubuntu)"));
    assert!(d.guess.os_why.iter().any(|w| w.contains("Ubuntu")));
    assert_eq!(device_profile_hint(&d), None);
}

#[test]
fn windows_pc() {
    let d = device(Rec {
        vendor: Some("Intel Corporate"),
        ports: &[135, 139, 445, 3389],
        names: &[("NetBIOS", "OFFICE-PC")],
        ttl: Some(128),
        ..Rec::default()
    });
    check(&d, DeviceKind::WindowsPc, Some("Windows"));
    assert!(d.guess.confidence >= 75, "{:?}", d.guess);
}

/// A Debian machine running xrdp (a made-up one) is not a Windows PC: Remote
/// Desktop alone gives no Windows type and no OS, whatever else is open.
#[test]
fn remote_desktop_alone_is_not_windows() {
    let d = device(Rec {
        ports: &[22, 3389],
        ssh: Some("SSH-2.0-OpenSSH_9.2p1 Debian-2+deb12u3"),
        ttl: Some(64),
        ..Rec::default()
    });
    assert_ne!(d.guess.kind, DeviceKind::WindowsPc, "{:?}", d.guess);
    assert!(
        !d.guess.os.as_deref().is_some_and(|o| o.contains("Windows")),
        "{:?}",
        d.guess
    );
    assert!(
        !d.guess.os_why.iter().any(|w| w.contains("3389")),
        "{:?}",
        d.guess
    );
    // 3389 alone, nothing else known: no OS and no Windows type.
    let d = device(Rec {
        ports: &[3389],
        ..Rec::default()
    });
    assert_ne!(d.guess.kind, DeviceKind::WindowsPc, "{:?}", d.guess);
    assert_eq!(d.guess.os, None, "{:?}", d.guess);
    // Samba's file sharing beside it does not make it Windows either.
    let d = device(Rec {
        ports: &[22, 139, 445, 3389],
        ssh: Some("SSH-2.0-OpenSSH_9.2p1 Debian-2+deb12u3"),
        ttl: Some(64),
        ..Rec::default()
    });
    assert!(
        !d.guess.os.as_deref().is_some_and(|o| o.contains("Windows")),
        "{:?}",
        d.guess
    );
    // A Linux VM on Hyper-V (a Microsoft network card) running xrdp.
    let d = device(Rec {
        vendor: Some("Microsoft Corporation"),
        ports: &[22, 3389],
        ssh: Some("SSH-2.0-OpenSSH_9.2p1 Debian-2+deb12u3"),
        ttl: Some(64),
        ..Rec::default()
    });
    assert_ne!(d.guess.kind, DeviceKind::WindowsPc, "{:?}", d.guess);
    assert!(
        !d.guess.os.as_deref().is_some_and(|o| o.contains("Windows")),
        "{:?}",
        d.guess
    );
    // With Windows services beside it, it is a Windows PC.
    let d = device(Rec {
        ports: &[135, 3389],
        ..Rec::default()
    });
    check(&d, DeviceKind::WindowsPc, Some("Windows"));
}

#[test]
fn iphone_with_private_mac() {
    let d = device(Rec {
        vendor: Some(PRIVATE_ADDRESS),
        services: &["_apple-mobdev2._tcp", "_companion-link._tcp"],
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::Phone, Some("iOS/iPadOS"));
    assert!(d.guess.why.iter().any(|w| w == "private MAC address"));
}

#[test]
fn apple_tv() {
    let d = device(Rec {
        vendor: Some("Apple, Inc."),
        ports: &[7000],
        services: &[
            "_airplay._tcp",
            "_companion-link._tcp",
            "_mediaremotetv._tcp",
            "_raop._tcp",
            "_sleep-proxy._udp",
        ],
        names: &[("Bonjour", "Living Room")],
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::MediaPlayer, Some("tvOS"));
}

/// What a MacBook, an iPhone and an Apple TV announce in their Bonjour TXT
/// records (`model=`) decides their type, AirPlay or not (#55).
#[test]
fn apple_devices_from_their_announced_model() {
    let mac = device(Rec {
        vendor: Some("Apple, Inc."),
        services: &[
            "_airplay._tcp",
            "_companion-link._tcp",
            "_device-info._tcp",
            "_raop._tcp",
        ],
        names: &[("Bonjour", "Steve's MacBook Pro")],
        model: Some("MacBookPro18,3"),
        ..Rec::default()
    });
    check(&mac, DeviceKind::Mac, Some("macOS"));
    assert!(
        mac.guess.why_text().contains("MacBookPro18,3"),
        "{:?}",
        mac.guess
    );
    assert!(mac.guess.confidence >= 75, "{:?}", mac.guess);

    let tv = device(Rec {
        vendor: Some("Apple, Inc."),
        services: &["_airplay._tcp", "_companion-link._tcp", "_raop._tcp"],
        names: &[("Bonjour", "Living Room")],
        model: Some("AppleTV11,1"),
        ..Rec::default()
    });
    check(&tv, DeviceKind::MediaPlayer, Some("tvOS"));

    let phone = device(Rec {
        vendor: Some(PRIVATE_ADDRESS),
        services: &["_airplay._tcp", "_companion-link._tcp"],
        model: Some("iPhone15,2"),
        ..Rec::default()
    });
    check(&phone, DeviceKind::Phone, Some("iOS/iPadOS"));
}

/// The OS version an Apple device announces over Bonjour (`osxvers=`,
/// `osvers=`) shows with its OS, and only with an Apple OS (#55).
#[test]
fn apple_os_version_from_bonjour() {
    let mac = device(Rec {
        vendor: Some("Apple, Inc."),
        services: &["_airplay._tcp", "_device-info._tcp"],
        model: Some("MacBookPro18,3"),
        os_version: Some("15"),
        ..Rec::default()
    });
    check(&mac, DeviceKind::Mac, Some("macOS 15"));
    assert_eq!(mac.guess.os_version.as_deref(), Some("15"));

    let tv = device(Rec {
        vendor: Some("Apple, Inc."),
        services: &["_airplay._tcp"],
        model: Some("AppleTV11,1"),
        os_version: Some("18.1"),
        ..Rec::default()
    });
    check(&tv, DeviceKind::MediaPlayer, Some("tvOS 18.1"));

    // A Linux box that claims a version: the version is not shown.
    let pi = device(Rec {
        vendor: Some("Raspberry Pi Trading Ltd"),
        ports: &[22],
        ssh: Some("SSH-2.0-OpenSSH_9.2p1 Debian-2+deb12u3"),
        os_version: Some("15"),
        ..Rec::default()
    });
    assert_eq!(pi.guess.os.as_deref(), Some("Linux"), "{:?}", pi.guess);
    assert_eq!(pi.guess.os_version, None);
    assert!(!pi.guess.os_text().unwrap().contains("15"));

    // A version learned later guesses again.
    let mut later = device(Rec {
        vendor: Some("Apple, Inc."),
        model: Some("MacBookPro18,3"),
        ..Rec::default()
    });
    check(&later, DeviceKind::Mac, Some("macOS"));
    later.os_version = Some("26".into());
    later.refresh_guess();
    check(&later, DeviceKind::Mac, Some("macOS 26"));
}

/// The MacBook from a real scan that came out as "TV / media player 41%":
/// no `_device-info`, a name with "MBPLT" in it.
#[test]
fn macbook_by_its_abbreviated_name() {
    let d = device(Rec {
        vendor: Some("Apple, Inc."),
        services: &["_airplay._tcp", "_raop._tcp"],
        names: &[("Bonjour", "ATS-ITB-SSTMBPLT")],
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::Mac, Some("macOS"));
    let names: [&'static [(&str, &str)]; 4] = [
        &[("Bonjour", "Steves-MBP")],
        &[("Bonjour", "jane-mba")],
        &[("Bonjour", "MBAir-2")],
        &[("Bonjour", "Sam-MacBook-Pro")],
    ];
    for names in names {
        let d = device(Rec {
            vendor: Some("Apple, Inc."),
            services: &["_airplay._tcp"],
            names,
            ..Rec::default()
        });
        assert_eq!(d.guess.kind, DeviceKind::Mac, "{names:?}: {:?}", d.guess);
    }
}

#[test]
fn airplay_alone_is_not_a_tv() {
    let d = device(Rec {
        vendor: Some("Apple, Inc."),
        services: &["_airplay._tcp", "_raop._tcp"],
        ..Rec::default()
    });
    assert_ne!(d.guess.kind, DeviceKind::MediaPlayer, "{:?}", d.guess);
    // A Mac that shares files and its screen as well.
    let d = device(Rec {
        vendor: Some("Apple, Inc."),
        ports: &[88, 445, 5900],
        services: &[
            "_airplay._tcp",
            "_companion-link._tcp",
            "_raop._tcp",
            "_smb._tcp",
        ],
        ..Rec::default()
    });
    check(&d, DeviceKind::Mac, Some("macOS"));
    // An AirPlay speaker, with nothing a Mac or phone has, still is one.
    let d = device(Rec {
        vendor: Some("Sonos, Inc."),
        services: &["_airplay._tcp", "_raop._tcp", "_spotify-connect._tcp"],
        names: &[("Bonjour", "Kitchen")],
        ..Rec::default()
    });
    check(&d, DeviceKind::MediaPlayer, None);
    assert!(
        d.guess
            .why
            .iter()
            .any(|w| w == "AirPlay without Mac or phone services"),
        "{:?}",
        d.guess
    );
}

/// The router this computer reaches the network through is a router,
/// whatever its manufacturer's other rules lean to.
#[test]
fn this_networks_gateway_is_a_router() {
    let d = device(Rec {
        vendor: Some("Ubiquiti Inc"),
        ports: &[80, 443],
        gateway: true,
        ..Rec::default()
    });
    let g = &d.guess;
    assert_eq!(g.kind, DeviceKind::Router, "{g:?}");
    assert!(g.confidence >= 90, "{g:?}");
    assert!(
        g.why.iter().any(|w| w.contains("This network's router")),
        "{g:?}"
    );
}

/// A Linux server running Docker forwards traffic and is still a server.
#[test]
fn a_docker_host_is_not_a_router() {
    let d = device(Rec {
        ports: &[22, 80],
        ssh: Some("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3"),
        forwards: true,
        ..Rec::default()
    });
    assert_eq!(d.guess.kind, DeviceKind::LinuxServer, "{:?}", d.guess);
}

/// A Cisco that forwards is a router rather than a switch.
#[test]
fn a_cisco_that_forwards_is_a_router() {
    let d = device(Rec {
        vendor: Some("Cisco Systems, Inc"),
        forwards: true,
        ..Rec::default()
    });
    assert_eq!(d.guess.kind, DeviceKind::Router, "{:?}", d.guess);
}

/// A later report without the flags does not clear them.
#[test]
fn a_later_report_keeps_gateway_and_forwards() {
    let mut d = device(Rec {
        gateway: true,
        forwards: true,
        ..Rec::default()
    });
    d.merge(device(Rec::default()), 10);
    assert!(d.gateway && d.forwards);
}

/// Quantum-Gate from a real scan: a UniFi gateway across a router (so no
/// MAC or manufacturer) that answers SNMP.
#[test]
fn unifi_gateway_from_snmp() {
    let d = device(Rec {
        ports: &[80, 443],
        names: &[("SNMP", "Quantum-Gate")],
        sys_descr: Some("Ubiquiti UniFi UDM-SE 4.0.6 Linux 4.19.152 al324"),
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::Router, Some("UniFi OS"));
}

#[test]
fn chromecast() {
    let d = device(Rec {
        vendor: Some("Google, Inc."),
        ports: &[8008, 8009, 8443],
        services: &["_googlecast._tcp"],
        upnp_type: Some("urn:dial-multiscreen-org:device:dial:1"),
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::MediaPlayer, None);
    assert!(d.guess.confidence >= 75);
}

#[test]
fn hikvision_camera() {
    let d = device(Rec {
        vendor: Some("Hangzhou Hikvision Digital Technology Co.,Ltd."),
        ports: &[80, 443, 554, 8000],
        web: Some((80, Some("App-webs/"), None)),
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::Camera, None);
    assert!(d.guess.confidence >= 75);
}

#[test]
fn raspberry_pi_with_debian_ssh() {
    let d = device(Rec {
        vendor: Some("Raspberry Pi Trading Ltd"),
        ports: &[22],
        ssh: Some("SSH-2.0-OpenSSH_9.2p1 Debian-2+deb12u2"),
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::LinuxServer, Some("Linux (Debian)"));
}

#[test]
fn unknown_device() {
    let d = device(Rec {
        ttl: Some(64),
        ..Rec::default()
    });
    check(&d, DeviceKind::Unknown, None);
    assert_eq!(d.confidence(), None);
    assert!(d.guess.why.is_empty());
    // Nothing at all.
    let d = device(Rec::default());
    check(&d, DeviceKind::Unknown, None);
}

#[test]
fn local_ssh_server_alone_is_a_linux_server() {
    // What the Discovery smoke test sees: 127.0.0.1 with sshd on 2222.
    let d = device(Rec {
        ports: &[2222],
        ssh: Some("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5"),
        ..Rec::default()
    });
    check(&d, DeviceKind::LinuxServer, Some("Linux (Ubuntu)"));
}

#[test]
fn override_wins_everywhere() {
    let mut d = device(Rec {
        vendor: Some("Synology Incorporated"),
        ports: &[5000],
        names: &[("Bonjour", "diskstation")],
        ..Rec::default()
    });
    assert_eq!(d.kind(), DeviceKind::Nas);
    let mut o = DeviceOverrides::default();
    let ip = d.ip();
    let mac = d.mac.clone();
    let by_ip = DeviceId {
        mac: None,
        ip,
        mac_unique: false,
    };
    let by_mac = DeviceId {
        mac: mac.as_deref(),
        ip,
        mac_unique: true,
    };
    // Set before the MAC was known: keyed by IP, then moved to the MAC.
    o.set_name(by_ip, Some("  Backup \u{202e}  box\u{200b} "));
    o.set_kind(by_mac, Some(DeviceKind::LinuxServer));
    assert_eq!(o.iter().count(), 1);
    assert!(matches!(o.iter().next().unwrap().0, DeviceKey::Mac(_)));
    d.apply_override(o.get(by_mac));
    assert_eq!(d.title(), "Backup box");
    assert_eq!(d.kind(), DeviceKind::LinuxServer);
    assert_eq!(d.confidence(), None);
    assert_eq!(kind_text(&d), "Linux server (set by you)");
    assert_eq!(cell_text(&d, Column::Type), "Linux server");
    assert_eq!(cell_text(&d, Column::Name), "Backup box");
    assert_eq!(d.to_found().name.as_deref(), Some("Backup box"));
    assert!(matches(&d, "backup linux"));
    // A rescan keeps them.
    let newer = d.clone();
    d.merge(newer, 5);
    assert_eq!(d.title(), "Backup box");
    // Cleared.
    o.set_name(by_mac, Some("   "));
    o.set_kind(by_mac, None);
    assert!(o.is_empty());
    d.apply_override(o.get(by_mac));
    assert_eq!(d.title(), "diskstation");
    assert_eq!(d.kind(), DeviceKind::Nas);
    // Long names are cut; control characters alone make no name.
    o.set_name(by_ip, Some(&"x".repeat(500)));
    assert_eq!(
        o.get(by_ip).unwrap().name.as_ref().unwrap().len(),
        MAX_USER_NAME
    );
    o.set_name(by_ip, Some("\u{0}\u{202e}\u{feff}"));
    assert!(o.is_empty());
}

fn at(ip: [u8; 4], mac: Option<&str>) -> DiscoveredDevice {
    DiscoveredDevice {
        addr: Some(Ipv4Addr::from(ip)),
        mac: mac.map(str::to_string),
        name: Some(format!("dev{}", ip[3])),
        answering: true,
        ..DiscoveredDevice::default()
    }
}

#[test]
fn a_shared_mac_does_not_rename_every_address() {
    // A range extender answers ARP for the devices behind it.
    let shared = "aa:bb:cc:00:00:01";
    let mut devices = vec![
        at([10, 0, 0, 2], Some(shared)),
        at([10, 0, 0, 3], Some(shared)),
        at([10, 0, 0, 4], Some("aa:bb:cc:00:00:04")),
    ];
    let mut o = DeviceOverrides::default();
    let counts = mac_counts(&devices);
    o.set_name(device_id(&devices[0], &counts), Some("Laptop"));
    o.set_name(device_id(&devices[2], &counts), Some("Printer"));
    apply_overrides(&mut devices, &mut o);
    assert_eq!(devices[0].title(), "Laptop");
    assert_eq!(devices[1].title(), "dev3");
    assert_eq!(devices[2].title(), "Printer");
    let keys: Vec<&DeviceKey> = o.iter().map(|(k, _)| k).collect();
    assert!(keys.contains(&&DeviceKey::MacIp(
        shared.into(),
        Ipv4Addr::new(10, 0, 0, 2)
    )));
    assert!(keys.contains(&&DeviceKey::Mac("aa:bb:cc:00:00:04".into())));
    // A MAC-only override made while the MAC was unique is not used once
    // a second address shows that MAC.
    devices.push(at([10, 0, 0, 5], Some("AA:BB:CC:00:00:04")));
    apply_overrides(&mut devices, &mut o);
    assert_eq!(devices[2].title(), "dev4");
    assert_eq!(devices[3].title(), "dev5");
}

#[test]
fn an_override_set_by_address_moves_to_the_mac_when_it_is_learned() {
    // Renamed mid-sweep, before the neighbour table gave the MAC.
    let mut devices = vec![at([10, 0, 0, 7], None)];
    let mut o = DeviceOverrides::default();
    let counts = mac_counts(&devices);
    o.set_name(device_id(&devices[0], &counts), Some("NAS"));
    devices[0].mac = Some("aa:bb:cc:00:00:07".into());
    apply_overrides(&mut devices, &mut o);
    assert_eq!(devices[0].title(), "NAS");
    let keys: Vec<DeviceKey> = o.iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(keys, vec![DeviceKey::Mac("aa:bb:cc:00:00:07".into())]);
    // Writing under the MAC drops any IP entry, so clearing it leaves
    // nothing behind to come back.
    let ip_only = DeviceId {
        mac: None,
        ip: Ipv4Addr::new(10, 0, 0, 7),
        mac_unique: false,
    };
    o.set_kind(ip_only, Some(DeviceKind::Nas));
    let counts = mac_counts(&devices);
    o.set_name(device_id(&devices[0], &counts), None);
    o.set_kind(device_id(&devices[0], &counts), None);
    assert!(o.is_empty(), "{o:?}");
    apply_overrides(&mut devices, &mut o);
    assert_eq!(devices[0].title(), "dev7");
}

#[test]
fn a_banner_from_a_port_now_closed_is_dropped() {
    let mut d = device(Rec {
        ports: &[22, 80],
        ssh: Some("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13.5"),
        web: Some((80, Some("lighttpd"), Some("Router"))),
        ..Rec::default()
    });
    d.ssh_port = Some(22);
    assert_eq!(d.kind(), DeviceKind::LinuxServer);
    // A report from the middle of a sweep (no ports known) keeps them.
    let mut mid = d.clone();
    mid.ssh_banner = None;
    mid.web.clear();
    mid.open_ports.clear();
    d.merge(mid, 2);
    assert!(d.ssh_banner.is_some() && !d.web.is_empty());
    // A full report that tried 22 and 80 and found them closed drops them.
    let mut later = d.clone();
    later.ssh_banner = None;
    later.web.clear();
    later.open_ports = vec![443];
    later.probed = vec![22, 80, 443];
    d.merge(later, 3);
    assert_eq!(d.ssh_banner, None);
    assert!(d.web.is_empty());
    assert_eq!(d.kind(), DeviceKind::Unknown);
}

#[test]
fn every_kind_has_a_key_and_label() {
    for k in DeviceKind::ALL {
        assert_eq!(DeviceKind::from_key(k.key()), Some(k));
        assert!(!k.label().is_empty());
    }
    assert!(DeviceKind::Router.is_network_gear());
    assert!(!DeviceKind::Nas.is_network_gear());
}

#[test]
fn confidence_grows_with_score_and_margin() {
    assert_eq!(confidence_of(0, 0), 0);
    assert_eq!(confidence_of(100, 0), 100);
    assert!(confidence_of(100, 90) < confidence_of(100, 10));
    assert!(confidence_of(40, 0) < confidence_of(90, 0));
    assert_eq!(confidence_of(200, 0), 100);
    assert_eq!(confidence_label(90), "High");
    assert_eq!(confidence_label(60), "Medium");
    assert_eq!(confidence_label(30), "Low");
}

#[test]
fn bad_rule_files_are_refused() {
    let s = "settings = { min_score = 30, min_confidence = 25, min_os_score = 20 }\n";
    let ok = format!("{s}rule = [{{ port = 22, type = 'linux_server', weight = 10 }}]");
    assert!(parse_rules(&ok).is_ok());
    for bad in [
        // Unknown type, unknown key, no matcher, nothing given.
        "rule = [{ port = 22, type = 'toaster', weight = 10 }]",
        "rule = [{ port = 22, type = 'nas', weight = 10, colour = 'red' }]",
        "rule = [{ type = 'nas', weight = 10 }]",
        "rule = [{ port = 22, weight = 10 }]",
        // Bad regex, too big a regex, weights out of range.
        "rule = [{ vendor = '(unclosed', type = 'nas', weight = 10 }]",
        "rule = [{ vendor = '\\w{1000}\\w{1000}\\w{1000}', type = 'nas', weight = 10 }]",
        "rule = [{ port = 22, type = 'nas', weight = 1000 }]",
        // Bad ports and TTL ranges, "unknown" as a type.
        "rule = [{ port = 0, type = 'nas', weight = 10 }]",
        "rule = [{ ttl = [100, 50], type = 'nas', weight = 10 }]",
        "rule = [{ port = 22, type = 'unknown', weight = 10 }]",
        "rule = [{ port = 22, os_detail = 'Ubuntu', type = 'nas', weight = 10 }]",
        "rule = [{ port = 22, os_weight = 5, type = 'nas', weight = 10 }]",
        "rule = [{ only_ports = [0, 22], type = 'nas', weight = 10 }]",
        "rule = [{ port = 22, type = 'nas', weight = 10, why = '' }]",
        "rule = [{ no_ports = [], type = 'nas', weight = 10 }]",
        "rule = [{ no_service = '(unclosed', type = 'nas', weight = 10 }]",
    ] {
        assert!(parse_rules(&format!("{s}{bad}")).is_err(), "{bad}");
    }
    // Texts too long to show.
    for (key, n) in [("os", 65), ("why", 201)] {
        let rule = format!(
            "{s}rule = [{{ port = 22, type = 'nas', weight = 10, {key} = '{}' }}]",
            "w".repeat(n)
        );
        assert!(parse_rules(&rule).is_err(), "{key}");
    }
    // No settings.
    assert!(parse_rules("rule = []").is_err());
}

#[test]
fn hostile_signals_do_not_break_the_guess() {
    let long = "Synology ".repeat(10_000);
    let names: Vec<(String, String)> = (0..100)
        .map(|i| ("DNS".to_string(), format!("{i}\u{202e}iphone")))
        .collect();
    let mut d = DiscoveredDevice {
        addr: Some(Ipv4Addr::new(10, 0, 0, 1)),
        vendor: Some(long),
        names,
        ssh_banner: Some("SSH-2.0-\u{0}\u{ffff}".into()),
        ..DiscoveredDevice::default()
    };
    d.refresh_guess();
    // The why stays short.
    assert!(d.guess.why.iter().all(|w| w.chars().count() < 80));
}

/// The gateway is the router, whatever the maker's other rules lean to,
/// with high confidence.
#[test]
fn a_gateway_is_a_router_whoever_made_it() {
    for vendor in [
        "Ubiquiti Inc",
        "Cisco Systems, Inc",
        "Fortinet, Inc.",
        "Netgate",
        "Raspberry Pi Trading Ltd",
        "Synology Incorporated",
    ] {
        let d = device(Rec {
            vendor: Some(vendor),
            ports: &[80, 443],
            gateway: true,
            ..Rec::default()
        });
        let g = &d.guess;
        assert_eq!(g.kind, DeviceKind::Router, "{vendor}: {g:?}");
        assert!(g.confidence >= 90, "{vendor}: {g:?}");
        assert_eq!(
            g.why.first().map(String::as_str),
            Some("This network's router")
        );
    }
}

/// A firewall that is the gateway is still called Router, and a device
/// that is not the gateway stays a firewall.
#[test]
fn a_firewall_that_is_the_gateway_is_a_router() {
    for (vendor, title, name) in [
        ("Fortinet, Inc.", "FortiGate", "fortigate-1"),
        ("Netgate", "pfSense - Login", "pfsense"),
    ] {
        let rec = |gateway| Rec {
            vendor: Some(vendor),
            ports: &[80, 443],
            names: Box::leak(Box::new([("DNS", name)])),
            web: Some((80, None, Some(title))),
            gateway,
            ..Rec::default()
        };
        let g = device(rec(true)).guess;
        assert_eq!(g.kind, DeviceKind::Router, "{vendor}: {g:?}");
        assert!(g.confidence >= 90, "{vendor}: {g:?}");
        let g = device(rec(false)).guess;
        assert_eq!(g.kind, DeviceKind::Firewall, "{vendor}: {g:?}");
        assert!(g.confidence >= 90, "{vendor}: {g:?}");
    }
}

/// A Linux gateway is a router, and its OS guess stays.
#[test]
fn a_linux_gateway_is_a_router_and_still_linux() {
    let d = device(Rec {
        ports: &[22, 53],
        ssh: Some("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3"),
        ttl: Some(64),
        gateway: true,
        ..Rec::default()
    });
    let g = &d.guess;
    assert_eq!(g.kind, DeviceKind::Router, "{g:?}");
    assert!(g.confidence >= 90, "{g:?}");
    assert_eq!(g.os.as_deref(), Some("Linux"), "{g:?}");
}

/// A type the user set wins over the gateway.
#[test]
fn the_users_type_wins_over_the_gateway() {
    let mut d = device(Rec {
        gateway: true,
        ..Rec::default()
    });
    d.user_kind = Some(DeviceKind::Firewall);
    assert_eq!(d.kind(), DeviceKind::Firewall);
}

/// A thin Docker host: forwards, answers DNS and web, says "Linux" over
/// SNMP and shows no SSH line. Not a router.
#[test]
fn a_thin_docker_host_is_not_a_router() {
    let d = device(Rec {
        forwards: true,
        ttl: Some(64),
        ports: &[53, 80],
        sys_descr: Some("Linux host 6.8.0 x86_64"),
        ..Rec::default()
    });
    assert_ne!(d.guess.kind, DeviceKind::Router, "{:?}", d.guess);
}

/// A router that runs Linux and forwards stays one.
#[test]
fn a_linux_router_that_forwards_is_still_a_router() {
    let d = device(Rec {
        vendor: Some("Ubiquiti Inc"),
        forwards: true,
        ports: &[22, 80, 443],
        sys_descr: Some("Ubiquiti UniFi UDM-SE 4.0.6 Linux 4.19.152 al324"),
        ..Rec::default()
    });
    assert_eq!(d.guess.kind, DeviceKind::Router, "{:?}", d.guess);
}

#[test]
fn a_virtual_machine_is_not_a_hypervisor() {
    // Its network card tells a virtual machine; what it runs is its OS.
    let linux = device(Rec {
        vendor: Some("VMware, Inc."),
        ports: &[22, 80],
        ssh: Some("SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13"),
        web: Some((80, None, Some("Apache2 Ubuntu Default Page: It works"))),
        ttl: Some(64),
        ..Rec::default()
    });
    check(&linux, DeviceKind::VirtualMachine, Some("Linux (Ubuntu)"));
    assert!(linux.guess.confidence >= 50, "{:?}", linux.guess);
    let windows = device(Rec {
        vendor: Some("Proxmox Server Solutions GmbH"),
        ports: &[135, 139, 445, 3389],
        ttl: Some(128),
        ..Rec::default()
    });
    check(&windows, DeviceKind::VirtualMachine, Some("Windows"));
    // One that is a firewall says so.
    let firewall = device(Rec {
        vendor: Some("Proxmox Server Solutions GmbH"),
        ports: &[53, 80, 443],
        names: &[("dns", "opnsense")],
        web: Some((443, None, Some("Login | OPNsense"))),
        ..Rec::default()
    });
    check(&firewall, DeviceKind::Firewall, Some("OPNsense"));
}

#[test]
fn what_runs_virtual_machines_is_a_hypervisor() {
    let proxmox = device(Rec {
        vendor: Some("Dell Inc."),
        ports: &[22, 8006],
        ssh: Some("SSH-2.0-OpenSSH_9.2p1 Debian-2+deb12u3"),
        ttl: Some(64),
        ..Rec::default()
    });
    check(&proxmox, DeviceKind::Hypervisor, Some("Linux (Proxmox VE)"));
    // ESXi's own address can have VMware's virtual card too.
    let esxi = device(Rec {
        vendor: Some("VMware, Inc."),
        ports: &[80, 443, 902],
        ttl: Some(64),
        ..Rec::default()
    });
    check(&esxi, DeviceKind::Hypervisor, Some("VMware ESXi"));
    assert_eq!(DeviceKind::Hypervisor.label(), "Hypervisor");
    assert_eq!(DeviceKind::VirtualMachine.label(), "Virtual machine");
}
