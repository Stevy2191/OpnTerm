// SPDX-License-Identifier: GPL-3.0-or-later
//! Device names: priority and cleaning, and the Bonjour, NetBIOS, SSDP /
//! UPnP and SNMP parsers on recorded and hostile replies, with fuzz loops
//! (no panic on random and mutated input).
use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddrV4};

use opnterm_scan::names::snmp;
use opnterm_scan::names::*;
use opnterm_scan::*;

fn ip(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

/// A small deterministic random generator for the fuzz loops.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let n = self.below(max + 1);
        (0..n).map(|_| self.next() as u8).collect()
    }

    /// `seed` with a few bytes changed, cut, or repeated.
    fn mutate(&mut self, seed: &[u8]) -> Vec<u8> {
        let mut v = seed.to_vec();
        for _ in 0..=self.below(4) {
            match self.below(4) {
                0 if !v.is_empty() => {
                    let i = self.below(v.len());
                    v[i] = self.next() as u8;
                }
                1 if !v.is_empty() => {
                    let i = self.below(v.len());
                    v.truncate(i);
                }
                2 => {
                    let i = self.below(v.len() + 1);
                    v.insert(i, self.next() as u8);
                }
                _ if !v.is_empty() => {
                    let i = self.below(v.len());
                    let j = (i + self.below(16)).min(v.len());
                    let piece = v[i..j].to_vec();
                    v.splice(i..i, piece);
                }
                _ => {}
            }
        }
        v
    }
}

/// Runs `f` on 100,000 inputs: half random, half mutated `seeds`.
fn fuzz(seeds: &[&[u8]], max: usize, mut f: impl FnMut(&[u8])) {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for i in 0..100_000 {
        let input = if i % 2 == 0 || seeds.is_empty() {
            rng.bytes(max)
        } else {
            let s = seeds[rng.below(seeds.len())];
            rng.mutate(s)
        };
        f(&input);
    }
}

// ---- Names ----

#[test]
fn names_are_cleaned() {
    assert_eq!(
        clean_name("  Seans-iPhone.local. ").as_deref(),
        Some("Seans-iPhone")
    );
    assert_eq!(clean_name("nas.LOCAL").as_deref(), Some("nas"));
    assert_eq!(clean_name("router.lan.").as_deref(), Some("router.lan"));
    assert_eq!(
        clean_name("Living\tRoom\n\n  TV\u{0}").as_deref(),
        Some("Living Room TV")
    );
    // Invisible characters that could disguise a name are removed.
    assert_eq!(
        clean_name("evil\u{202e}gnp.exe\u{200b}").as_deref(),
        Some("evilgnp.exe")
    );
    // Every format character, the grapheme joiner and Hangul fillers.
    for c in [
        '\u{00AD}',
        '\u{061C}',
        '\u{034F}',
        '\u{180E}',
        '\u{2066}',
        '\u{2069}',
        '\u{E0001}',
        '\u{E0041}',
        '\u{E007F}',
        '\u{115F}',
        '\u{1160}',
        '\u{3164}',
        '\u{FFA0}',
        '\u{600}',
    ] {
        assert!(hidden(c), "{c:?}");
        assert_eq!(
            clean_name(&format!("a{c}b")).as_deref(),
            Some("ab"),
            "{c:?}"
        );
        assert_eq!(clean_name(&c.to_string()), None, "{c:?}");
    }
    assert!(!hidden('\u{2019}') && !hidden('\u{e9}') && !hidden('\u{1F600}'));
    assert_eq!(clean_name(""), None);
    assert_eq!(clean_name(" \u{7} \u{feff} "), None);
    assert_eq!(clean_name(".local"), None);
    assert_eq!(clean_name("192.168.1.4"), None);
    assert_eq!(clean_name("192.168.1.4."), None);
    let long = "x".repeat(500);
    assert_eq!(clean_name(&long).unwrap().chars().count(), MAX_NAME_CHARS);
    let wide = "\u{1F600}".repeat(100);
    assert_eq!(clean_name(&wide).unwrap().chars().count(), MAX_NAME_CHARS);
    assert_eq!(clean_text("a  b", 3).as_deref(), Some("a b"));
    assert_eq!(clean_text("ab  c", 3).as_deref(), Some("ab"));
}

#[test]
fn best_name_follows_the_sources_priority() {
    use NameSource::*;
    let n = |v: &[(NameSource, &str)]| -> Vec<(NameSource, String)> {
        v.iter().map(|(s, n)| (*s, n.to_string())).collect()
    };
    assert_eq!(best_name(&[]), None);
    assert_eq!(best_name(&n(&[(Dns, "nas.lan")])), Some("nas.lan"));
    assert_eq!(
        best_name(&n(&[(Dns, "nas.lan"), (Snmp, "nas-sw"), (NetBios, "NAS")])),
        Some("NAS")
    );
    assert_eq!(
        best_name(&n(&[(NetBios, "NAS"), (Upnp, "Synology DS220+")])),
        Some("Synology DS220+")
    );
    // Within a source, the first (best) name wins.
    assert_eq!(
        best_name(&n(&[
            (Upnp, "TV"),
            (Mdns, "Living Room"),
            (Mdns, "LivingRoom-TV")
        ])),
        Some("Living Room")
    );
    assert!(Mdns < Upnp && Upnp < NetBios && NetBios < Snmp && Snmp < Dns);
}

#[test]
fn findings_apply_to_devices() {
    let mut d = Device::new(ip("10.0.0.5"));
    assert!(apply(
        &mut d,
        Finding::Names(NameSource::Dns, vec!["nas.lan.".into()])
    ));
    assert_eq!(d.best_name(), Some("nas.lan"));
    assert_eq!(d.dns_name(), Some("nas.lan"));
    // The same again changes nothing.
    assert!(!apply(
        &mut d,
        Finding::Names(NameSource::Dns, vec!["nas.lan".into()])
    ));
    assert!(apply(
        &mut d,
        Finding::Names(
            NameSource::Mdns,
            vec![
                "Office NAS".into(),
                "office nas".into(),
                "".into(),
                "nas.local.".into()
            ]
        )
    ));
    assert_eq!(d.best_name(), Some("Office NAS"));
    let sources: Vec<NameSource> = d.names.iter().map(|(s, _)| *s).collect();
    assert_eq!(
        sources,
        [NameSource::Mdns, NameSource::Mdns, NameSource::Dns]
    );

    assert!(apply(
        &mut d,
        Finding::Services(vec![
            "_smb._tcp".into(),
            "_afpovertcp._tcp".into(),
            "bad type".into(),
            "_smb._tcp".into()
        ])
    ));
    assert_eq!(d.services, ["_afpovertcp._tcp", "_smb._tcp"]);
    let many: Vec<String> = (0..100).map(|i| format!("_s{i}._tcp")).collect();
    apply(&mut d, Finding::Services(many));
    assert_eq!(d.services.len(), MAX_SERVICES);

    let info = UpnpInfo {
        friendly_name: Some("DS220".into()),
        model_name: Some("DS220+".into()),
        model_number: Some("DS220+".into()),
        ..UpnpInfo::default()
    };
    assert!(apply(&mut d, Finding::Upnp(info.clone())));
    assert_eq!(info.model().as_deref(), Some("DS220+"));
    assert!(d.names.contains(&(NameSource::Upnp, "DS220".into())));
    assert!(!apply(&mut d, Finding::Upnp(UpnpInfo::default())));
    assert!(apply(&mut d, Finding::Workgroup("WORKGROUP".into())));
    assert!(apply(
        &mut d,
        Finding::HostNames(vec!["nas.local.".into(), "NAS.local".into()])
    ));
    assert_eq!(d.mdns_hosts, ["nas"]);
    assert_eq!(d.host_names(), ["nas.lan", "nas.local"]);
    assert!(apply(
        &mut d,
        Finding::SysDescr("Linux nas 5.10\r\n".into())
    ));
    assert_eq!(d.sys_descr.as_deref(), Some("Linux nas 5.10"));
    let model = UpnpInfo {
        model_name: Some("LaserJet".into()),
        model_number: Some("M404".into()),
        ..UpnpInfo::default()
    };
    assert_eq!(model.model().as_deref(), Some("LaserJet M404"));
}

#[test]
fn community_is_not_printed() {
    let opts = ScanOptions {
        snmp: Some(Community("s3cret".into())),
        ..ScanOptions::default()
    };
    assert!(!format!("{opts:?}").contains("s3cret"));
    assert!(ScanOptions::default().snmp.is_none());
}

#[test]
fn clean_name_fuzz() {
    fuzz(&[b"Sean's iPhone.local."], 200, |b| {
        let s = String::from_utf8_lossy(b);
        if let Some(n) = clean_name(&s) {
            assert!(n.chars().count() <= MAX_NAME_CHARS);
            assert!(!n.chars().any(char::is_control));
        }
    });
}

// ---- NetBIOS ----

/// A node status reply as a Windows PC sends it: the name in full, then
/// the name table and the MAC address.
fn netbios_reply(id: u16, entries: &[(&str, u8, u16)]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[0x84, 0x00, 0, 0, 0, 1, 0, 0, 0, 0]);
    p.push(32);
    let mut name = [0u8; 16];
    name[0] = b'*';
    for b in name {
        p.push(b'A' + (b >> 4));
        p.push(b'A' + (b & 0xf));
    }
    p.push(0);
    p.extend_from_slice(&[0x00, 0x21, 0x00, 0x01, 0, 0, 0, 0]);
    let rdlen = 1 + entries.len() * 18 + 6;
    p.extend_from_slice(&(rdlen as u16).to_be_bytes());
    p.push(entries.len() as u8);
    for (n, suffix, flags) in entries {
        let mut e = [b' '; 15];
        e[..n.len()].copy_from_slice(n.as_bytes());
        p.extend_from_slice(&e);
        p.push(*suffix);
        p.extend_from_slice(&flags.to_be_bytes());
    }
    p.extend_from_slice(&[0x00, 0x15, 0x5d, 0x01, 0x02, 0x03]);
    p
}

fn windows_pc() -> Vec<u8> {
    netbios_reply(
        0x1234,
        &[
            ("DESKTOP-7Q2LM", 0x00, 0x0400),
            ("WORKGROUP", 0x00, 0x8400),
            ("DESKTOP-7Q2LM", 0x20, 0x0400),
            ("\u{1}\u{2}__MSBROWSE__\u{2}", 0x01, 0x8400),
        ],
    )
}

#[test]
fn netbios_query_and_reply() {
    let q = netbios::status_query(0xbeef);
    assert_eq!(q.len(), 50);
    assert_eq!(&q[..2], &[0xbe, 0xef]);
    assert_eq!(&q[12..15], b" CK");
    assert_eq!(&q[46..], &[0x00, 0x21, 0x00, 0x01]);

    let st = netbios::parse_status(&windows_pc(), Some(0x1234)).unwrap();
    assert_eq!(st.name.as_deref(), Some("DESKTOP-7Q2LM"));
    assert_eq!(st.workgroup.as_deref(), Some("WORKGROUP"));
    // The unit ID after the names: the adapter's MAC (#54).
    assert_eq!(st.mac, Some("00:15:5d:01:02:03".parse().unwrap()));
    // Another scan's id is ignored.
    assert_eq!(netbios::parse_status(&windows_pc(), Some(0x4321)), None);

    // A Samba server with only its file server name (0x20).
    let samba = netbios_reply(7, &[("NAS", 0x20, 0x0400), ("HOME", 0x1e, 0x8400)]);
    let st = netbios::parse_status(&samba, None).unwrap();
    assert_eq!(st.name.as_deref(), Some("NAS"));
    assert_eq!(st.workgroup, None);

    // The answer's name as a compression pointer.
    let mut ptr = windows_pc();
    ptr.splice(12..46, [0xc0, 0x0c]);
    assert_eq!(
        netbios::parse_status(&ptr, None).unwrap().name.as_deref(),
        Some("DESKTOP-7Q2LM")
    );

    // A count larger than the data: only the entries present are read.
    let mut big = windows_pc();
    big[56] = 200;
    assert!(netbios::parse_status(&big, None).is_some());
}

#[test]
fn netbios_rejects_truncated_and_garbage() {
    let good = windows_pc();
    // Cut before the first name table entry ends: nothing usable.
    for n in 0..75 {
        assert_eq!(netbios::parse_status(&good[..n], None), None, "{n}");
    }
    assert_eq!(netbios::parse_status(&[], None), None);
    assert_eq!(netbios::parse_status(&[0xff; 600], None), None);
    // A query (no response bit) and an error reply.
    let mut q = good.clone();
    q[2] = 0x04;
    assert_eq!(netbios::parse_status(&q, None), None);
    let mut e = good.clone();
    e[3] = 0x03;
    assert_eq!(netbios::parse_status(&e, None), None);
    // Unprintable names are skipped.
    let junk = netbios_reply(1, &[("\u{7f}\u{1b}", 0x00, 0x0400)]);
    assert_eq!(netbios::parse_status(&junk, None), None);
}

#[test]
fn netbios_fuzz() {
    let good = windows_pc();
    let samba = netbios_reply(7, &[("NAS", 0x20, 0x0400)]);
    fuzz(&[&good, &samba], 400, |b| {
        let _ = netbios::parse_status(b, None);
    });
}

// ---- SNMP ----

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    if content.len() < 128 {
        v.push(content.len() as u8);
    } else {
        v.push(0x82);
        v.extend_from_slice(&(content.len() as u16).to_be_bytes());
    }
    v.extend_from_slice(content);
    v
}

fn snmp_reply(id: u8, error: u8, binds: &[(&[u8], u8, &[u8])]) -> Vec<u8> {
    let mut vb = Vec::new();
    for (oid, tag, value) in binds {
        vb.extend(tlv(0x30, &[tlv(0x06, oid), tlv(*tag, value)].concat()));
    }
    let pdu = tlv(
        0xa2,
        &[
            tlv(0x02, &[id]),
            tlv(0x02, &[error]),
            tlv(0x02, &[0]),
            tlv(0x30, &vb),
        ]
        .concat(),
    );
    tlv(0x30, &[tlv(0x02, &[1]), tlv(0x04, b"public"), pdu].concat())
}

const SYS_NAME_OID: &[u8] = &[0x2b, 6, 1, 2, 1, 1, 5, 0];
const SYS_DESCR_OID: &[u8] = &[0x2b, 6, 1, 2, 1, 1, 1, 0];
const SYS_UPTIME_OID: &[u8] = &[0x2b, 6, 1, 2, 1, 1, 3, 0];
const HR_UPTIME_OID: &[u8] = &[0x2b, 6, 1, 2, 1, 25, 1, 1, 0];

fn switch_reply() -> Vec<u8> {
    snmp_reply(
        42,
        0,
        &[
            (SYS_NAME_OID, 0x04, b"core-sw-01"),
            (
                SYS_DESCR_OID,
                0x04,
                b"Cisco IOS Software, C2960X Software, Version 15.2(7)E8",
            ),
        ],
    )
}

#[test]
fn snmp_request_bytes() {
    let r = snmp::get_request(b"public", 1);
    let expected: Vec<u8> = [
        &[0x30, 0x51, 0x02, 0x01, 0x01, 0x04, 0x06][..],
        b"public",
        &[
            0xa0, 0x44, 0x02, 0x01, 0x01, 0x02, 0x01, 0x00, 0x02, 0x01, 0x00,
        ],
        &[0x30, 0x39],
        &[0x30, 0x0c, 0x06, 0x08],
        SYS_NAME_OID,
        &[0x05, 0x00],
        &[0x30, 0x0c, 0x06, 0x08],
        SYS_DESCR_OID,
        &[0x05, 0x00],
        &[0x30, 0x0d, 0x06, 0x09],
        HR_UPTIME_OID,
        &[0x05, 0x00],
        &[0x30, 0x0c, 0x06, 0x08],
        SYS_UPTIME_OID,
        &[0x05, 0x00],
    ]
    .concat();
    assert_eq!(r, expected);
    // Long community strings use the long length form.
    let long = snmp::get_request(&[b'c'; 200], 0x7fff_ffff);
    assert_eq!(&long[..2], &[0x30, 0x82]);
    assert_eq!(
        usize::from(u16::from_be_bytes([long[2], long[3]])),
        long.len() - 4
    );
}

#[test]
fn snmp_uptime_prefers_the_hosts_own() {
    // 8_640_000 hundredths: one day. TimeTicks is 0x43.
    let day = &[0x00, 0x83, 0xd6, 0x00][..];
    let hour = &[0x05, 0x7e, 0x40][..];
    let both = snmp_reply(
        42,
        0,
        &[(SYS_UPTIME_OID, 0x43, hour), (HR_UPTIME_OID, 0x43, day)],
    );
    assert_eq!(
        snmp::parse_response(&both, 42).unwrap().uptime_s,
        Some(86_400)
    );
    let only_sys = snmp_reply(42, 0, &[(SYS_UPTIME_OID, 0x43, hour)]);
    assert_eq!(
        snmp::parse_response(&only_sys, 42).unwrap().uptime_s,
        Some(3_600)
    );
    // Not a time: ignored.
    let odd = snmp_reply(42, 0, &[(HR_UPTIME_OID, 0x04, b"soon")]);
    assert_eq!(snmp::parse_response(&odd, 42), None);
}

#[test]
fn snmp_reply_parse() {
    let info = snmp::parse_response(&switch_reply(), 42).unwrap();
    assert_eq!(info.sys_name.as_deref(), Some("core-sw-01"));
    assert!(info.sys_descr.unwrap().starts_with("Cisco IOS"));
    // Another request's id, or an error status.
    assert_eq!(snmp::parse_response(&switch_reply(), 43), None);
    let err = snmp_reply(42, 2, &[(SYS_NAME_OID, 0x04, b"x")]);
    assert_eq!(snmp::parse_response(&err, 42), None);
    // noSuchObject (0x80) for sysName: only sysDescr is read.
    let partial = snmp_reply(
        42,
        0,
        &[(SYS_NAME_OID, 0x80, b""), (SYS_DESCR_OID, 0x04, b"UPS")],
    );
    let info = snmp::parse_response(&partial, 42).unwrap();
    assert_eq!(info.sys_name, None);
    assert_eq!(info.sys_descr.as_deref(), Some("UPS"));
    // Other OIDs are ignored.
    let other = snmp_reply(42, 0, &[(&[0x2b, 6, 1, 2, 1, 1, 6, 0], 0x04, b"lab")]);
    assert_eq!(snmp::parse_response(&other, 42), None);
}

#[test]
fn snmp_rejects_truncated_and_garbage() {
    let good = switch_reply();
    for n in 0..good.len() - 1 {
        assert_eq!(snmp::parse_response(&good[..n], 42), None, "{n}");
    }
    for bad in [
        &[][..],
        &[0x30, 0x80, 0x00, 0x00],             // indefinite length
        &[0x30, 0x84, 0xff, 0xff, 0xff, 0xff], // 4-byte length
        &[0x3f, 0x01, 0x00],                   // high tag number
        &[0x30, 0x05, 0x02, 0x01],             // longer than the data
        &[0xff; 64],
    ] {
        assert_eq!(snmp::parse_response(bad, 42), None, "{bad:?}");
    }
    // An OID arc too large for 32 bits.
    let huge = snmp_reply(
        42,
        0,
        &[(&[0x2b, 0xff, 0xff, 0xff, 0xff, 0x7f], 0x04, b"x")],
    );
    assert_eq!(snmp::parse_response(&huge, 42), None);
}

#[test]
fn snmp_fuzz() {
    let good = switch_reply();
    let req = snmp::get_request(b"public", 42);
    fuzz(&[&good, &req], 300, |b| {
        let _ = snmp::parse_response(b, 42);
    });
}

// ---- SSDP / UPnP ----

const SSDP_REPLY: &[u8] = b"HTTP/1.1 200 OK\r\n\
CACHE-CONTROL: max-age=1800\r\n\
EXT:\r\n\
LOCATION: http://192.168.1.20:49152/description.xml\r\n\
SERVER: Linux/4.9 UPnP/1.0 Sonos/70.3\r\n\
ST: upnp:rootdevice\r\n\
USN: uuid:RINCON_000E58A0B1C201400::upnp:rootdevice\r\n\r\n";

const DESCRIPTION: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<root xmlns="urn:schemas-upnp-org:device-1-0">
  <specVersion><major>1</major><minor>0</minor></specVersion>
  <device>
    <deviceType>urn:schemas-upnp-org:device:ZonePlayer:1</deviceType>
    <friendlyName>Living Room &amp; Kitchen &#8211; Sonos</friendlyName>
    <manufacturer>Sonos, Inc.</manufacturer>
    <modelName><![CDATA[Sonos One]]></modelName>
    <modelNumber>S18</modelNumber>
    <deviceList>
      <device>
        <friendlyName>Embedded renderer</friendlyName>
        <modelName>Not this one</modelName>
      </device>
    </deviceList>
  </device>
</root>"#;

fn targets(list: &[&str]) -> HashSet<Ipv4Addr> {
    list.iter().map(|s| ip(s)).collect()
}

#[test]
fn ssdp_reply_and_location() {
    assert_eq!(
        ssdp::parse_response(SSDP_REPLY).as_deref(),
        Some("http://192.168.1.20:49152/description.xml")
    );
    let lower = b"HTTP/1.1 200 OK\r\nlocation:  http://10.0.0.2/  \r\n\r\n";
    assert_eq!(
        ssdp::parse_response(lower).as_deref(),
        Some("http://10.0.0.2/")
    );
    assert_eq!(
        ssdp::parse_response(b"HTTP/1.1 404 Not Found\r\n\r\n"),
        None
    );
    assert_eq!(ssdp::parse_response(ssdp::M_SEARCH), None);
    assert_eq!(ssdp::parse_response(b"garbage"), None);

    let allowed = targets(&["192.168.1.20", "192.168.1.21"]);
    let from = ip("192.168.1.20");
    assert_eq!(
        ssdp::check_location("http://192.168.1.20:49152/description.xml", from, &allowed),
        Some((
            SocketAddrV4::new(from, 49152),
            "/description.xml".to_string()
        ))
    );
    assert_eq!(
        ssdp::check_location("HTTP://192.168.1.20", from, &allowed),
        Some((SocketAddrV4::new(from, 80), "/".to_string()))
    );
    assert_eq!(
        ssdp::check_location("http://192.168.1.20:8080/d.xml#frag", from, &allowed),
        Some((SocketAddrV4::new(from, 8080), "/d.xml".to_string()))
    );
    for bad in [
        // Another device, even one in the scan.
        "http://192.168.1.21/desc.xml",
        // Outside the scan, or not an address.
        "http://8.8.8.8/desc.xml",
        "http://192.168.1.20.evil.example/desc.xml",
        "http://router.lan/desc.xml",
        "http://3232235796/desc.xml",
        "http://0300.0250.0001.0024/",
        // Not plain HTTP, user info, bad ports.
        "https://192.168.1.20/desc.xml",
        "file:///etc/passwd",
        "http://evil.example@192.168.1.20/desc.xml",
        "http://192.168.1.20@evil.example/desc.xml",
        "http://192.168.1.20:0/",
        "http://192.168.1.20:99999/",
        "http://192.168.1.20:80:80/",
        "http://[::1]/",
        // A query string.
        "http://192.168.1.20?x=1",
        "http://192.168.1.20/desc.xml?a=b",
        // Ports of other services.
        "http://192.168.1.20:22/",
        "http://192.168.1.20:23/",
        "http://192.168.1.20:25/",
        "http://192.168.1.20:53/",
        "http://192.168.1.20:110/",
        "http://192.168.1.20:143/",
        "http://192.168.1.20:161/",
        "http://192.168.1.20:445/",
        "http://192.168.1.20:3389/",
        "http://192.168.1.20:5900/",
        // Control characters or spaces in the path.
        "http://192.168.1.20/a b",
        "http://192.168.1.20/a\r\nHost: evil",
        "",
        "http:/",
    ] {
        assert_eq!(ssdp::check_location(bad, from, &allowed), None, "{bad}");
    }
    // The responder must be in the scan as well.
    assert_eq!(
        ssdp::check_location("http://192.168.1.30/", ip("192.168.1.30"), &allowed),
        None
    );
    let long = format!("http://192.168.1.20/{}", "a".repeat(2000));
    assert_eq!(ssdp::check_location(&long, from, &allowed), None);
}

#[test]
fn upnp_description() {
    let info = ssdp::parse_description(DESCRIPTION.as_bytes()).unwrap();
    assert_eq!(
        info.friendly_name.as_deref(),
        Some("Living Room & Kitchen \u{2013} Sonos")
    );
    assert_eq!(info.manufacturer.as_deref(), Some("Sonos, Inc."));
    assert_eq!(info.model_name.as_deref(), Some("Sonos One"));
    assert_eq!(info.model_number.as_deref(), Some("S18"));
    assert_eq!(
        info.device_type.as_deref(),
        Some("urn:schemas-upnp-org:device:ZonePlayer:1")
    );
    assert_eq!(info.model().as_deref(), Some("Sonos One S18"));

    // A prefixed namespace and a BOM.
    let prefixed = "\u{feff}<u:root xmlns:u=\"urn:schemas-upnp-org:device-1-0\"><u:device>\
        <u:friendlyName>Router</u:friendlyName></u:device></u:root>";
    assert_eq!(
        ssdp::parse_description(prefixed.as_bytes())
            .unwrap()
            .friendly_name
            .as_deref(),
        Some("Router")
    );
    // Names only from root/device, not from deeper elements.
    let nested = "<root><x><device><friendlyName>No</friendlyName></device></x></root>";
    assert_eq!(ssdp::parse_description(nested.as_bytes()), None);
}

#[test]
fn upnp_description_hostile() {
    // External and internal entities are never expanded: the field is
    // dropped and the rest still read.
    let xxe = r#"<?xml version="1.0"?>
<!DOCTYPE root [
  <!ENTITY xxe SYSTEM "file:///etc/passwd">
  <!ENTITY lol "lol">
  <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
  <!ENTITY lol3 "&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;">
]>
<root><device>
  <friendlyName>&xxe;</friendlyName>
  <manufacturer>&lol3;</manufacturer>
  <modelName>Safe</modelName>
</device></root>"#;
    let info = ssdp::parse_description(xxe.as_bytes()).unwrap();
    assert_eq!(info.friendly_name, None);
    assert_eq!(info.manufacturer, None);
    assert_eq!(info.model_name.as_deref(), Some("Safe"));
    let only = r#"<!DOCTYPE r [<!ENTITY e SYSTEM "http://evil/">]><root><device><friendlyName>&e;</friendlyName></device></root>"#;
    assert_eq!(ssdp::parse_description(only.as_bytes()), None);

    // Oversized, deeply nested, broken, not UTF-8.
    let mut big = String::from("<root><device><friendlyName>");
    big.push_str(&"A".repeat(ssdp::MAX_DESCRIPTION));
    big.push_str("</friendlyName></device></root>");
    assert_eq!(ssdp::parse_description(big.as_bytes()), None);
    let deep = format!("{}{}", "<a>".repeat(10_000), "</a>".repeat(10_000));
    assert_eq!(ssdp::parse_description(deep.as_bytes()), None);
    assert_eq!(
        ssdp::parse_description(b"<root><device><friendlyName>X</modelName>"),
        None
    );
    assert_eq!(ssdp::parse_description(&[0xff, 0xfe, 0x00]), None);
    // A long value is dropped rather than cut mid-way.
    let long = format!(
        "<root><device><friendlyName>{}</friendlyName></device></root>",
        "B".repeat(5000)
    );
    assert_eq!(ssdp::parse_description(long.as_bytes()), None);
    // Control characters are removed and the name capped.
    let ctl = "<root><device><friendlyName>TV&#27;[31m\u{7}</friendlyName></device></root>";
    assert_eq!(
        ssdp::parse_description(ctl.as_bytes())
            .unwrap()
            .friendly_name
            .as_deref(),
        Some("TV[31m")
    );
}

#[test]
fn http_responses() {
    let body = DESCRIPTION.as_bytes();
    let ok = [
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes(),
        body,
        b"trailing junk",
    ]
    .concat();
    assert_eq!(ssdp::http_body(&ok).as_deref(), Some(body));
    let no_len = [b"HTTP/1.0 200 OK\r\n\r\n".as_slice(), body].concat();
    assert_eq!(ssdp::http_body(&no_len).as_deref(), Some(body));
    let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;x=y\r\n world\r\n0\r\n\r\n";
    assert_eq!(
        ssdp::http_body(chunked).as_deref(),
        Some(&b"hello world"[..])
    );

    // Redirects are not followed; errors, short bodies and huge bodies.
    let redirect = b"HTTP/1.1 302 Found\r\nLocation: http://8.8.8.8/x.xml\r\n\r\n";
    assert_eq!(ssdp::http_body(redirect), None);
    assert_eq!(ssdp::http_body(b"HTTP/1.1 500 Oops\r\n\r\n"), None);
    let short = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc";
    assert_eq!(ssdp::http_body(short), None);
    let huge = [
        b"HTTP/1.1 200 OK\r\n\r\n".as_slice(),
        &vec![b'a'; ssdp::MAX_DESCRIPTION + 1],
    ]
    .concat();
    assert_eq!(ssdp::http_body(&huge), None);
    let huge_chunk = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffff\r\nabc";
    assert_eq!(ssdp::http_body(huge_chunk), None);
    assert_eq!(ssdp::dechunk(b"zz\r\n"), None);
    assert_eq!(ssdp::dechunk(b"3\r\nab"), None);
    assert_eq!(ssdp::http_body(b"HTTP/1.1 200"), None);
}

#[test]
fn ssdp_and_http_fuzz() {
    fuzz(&[SSDP_REPLY], 400, |b| {
        if let Some(loc) = ssdp::parse_response(b) {
            let _ = ssdp::check_location(&loc, ip("192.168.1.20"), &targets(&["192.168.1.20"]));
        }
    });
    let chunked: &[u8] =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
    let plain: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
    fuzz(&[chunked, plain], 300, |b| {
        let _ = ssdp::http_body(b);
        let _ = ssdp::dechunk(b);
    });
    let allowed = targets(&["10.0.0.1"]);
    fuzz(&[b"http://10.0.0.1:8080/d.xml"], 80, |b| {
        let s = String::from_utf8_lossy(b);
        if let Some((addr, path)) = ssdp::check_location(&s, ip("10.0.0.1"), &allowed) {
            assert_eq!(*addr.ip(), ip("10.0.0.1"));
            assert!(path.starts_with('/') && path.bytes().all(|c| c.is_ascii_graphic()));
        }
    });
}

#[test]
fn upnp_description_fuzz() {
    fuzz(&[DESCRIPTION.as_bytes()], 600, |b| {
        if let Some(info) = ssdp::parse_description(b) {
            for v in [&info.friendly_name, &info.manufacturer, &info.model_name] {
                assert!(
                    v.as_ref()
                        .is_none_or(|v| v.chars().count() <= MAX_NAME_CHARS)
                );
            }
        }
    });
}

/// Serves one HTTP response on a local port; returns the address.
async fn serve_once(response: Vec<u8>) -> SocketAddrV4 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let std::net::SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
        unreachable!()
    };
    tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let n = s.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"GET /desc.xml HTTP/1.0\r\n"));
        let _ = s.write_all(&response).await;
    });
    addr
}

#[tokio::test]
async fn description_fetch() {
    let body = DESCRIPTION.as_bytes();
    let ok = [
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes(),
        body,
    ]
    .concat();
    let addr = serve_once(ok).await;
    let info = ssdp::fetch_description(addr, "/desc.xml".into())
        .await
        .unwrap();
    assert_eq!(info.manufacturer.as_deref(), Some("Sonos, Inc."));

    // A body over the cap is dropped, however it ends.
    let mut huge = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
    huge.extend(vec![b'x'; 200 * 1024]);
    let addr = serve_once(huge).await;
    assert_eq!(
        ssdp::fetch_description(addr, "/desc.xml".into()).await,
        None
    );

    // A redirect is not followed.
    let addr =
        serve_once(b"HTTP/1.1 301 Moved\r\nLocation: http://8.8.8.8/\r\n\r\n".to_vec()).await;
    assert_eq!(
        ssdp::fetch_description(addr, "/desc.xml".into()).await,
        None
    );
}

// ---- Bonjour / mDNS ----

mod mdns_packets {
    use hickory_proto::op::{Message, MessageType, OpCode};
    use hickory_proto::rr::rdata::{A, PTR, SRV, TXT};
    use hickory_proto::rr::{Name, RData, Record};
    use std::net::Ipv4Addr;

    /// A name with raw UTF-8 labels, as mDNS sends them.
    fn name(s: &str) -> Name {
        Name::from_labels(s.trim_end_matches('.').split('.').map(str::as_bytes)).unwrap()
    }

    fn rec(n: &str, data: RData) -> Record {
        Record::from_rdata(name(n), 10, data)
    }

    /// A reply as an iPhone sends it to a legacy unicast browse.
    pub fn iphone(addr: Ipv4Addr) -> Vec<u8> {
        let mut m = Message::new(0, MessageType::Response, OpCode::Query);
        m.metadata.authoritative = true;
        m.answers.push(rec(
            "_services._dns-sd._udp.local.",
            RData::PTR(PTR(name("_companion-link._tcp.local."))),
        ));
        m.answers.push(rec(
            "_companion-link._tcp.local.",
            RData::PTR(PTR(name("Sean’s iPhone._companion-link._tcp.local."))),
        ));
        m.answers.push(rec(
            "_airplay._tcp.local.",
            RData::PTR(PTR(name("Sean’s iPhone._airplay._tcp.local."))),
        ));
        m.answers.push(rec(
            "_raop._tcp.local.",
            RData::PTR(PTR(name("A1B2C3D4E5F6@Sean’s iPhone._raop._tcp.local."))),
        ));
        m.additionals.push(rec(
            "Sean’s iPhone._companion-link._tcp.local.",
            RData::SRV(SRV::new(0, 0, 49152, name("Seans-iPhone.local."))),
        ));
        m.additionals
            .push(rec("Seans-iPhone.local.", RData::A(A(addr))));
        m.to_vec().unwrap()
    }

    /// A Bonjour sleep proxy (`proxy`) answering for a sleeping Mac at
    /// another address, plus a service of its own.
    pub fn sleep_proxy(proxy: Ipv4Addr, sleeper: Ipv4Addr) -> Vec<u8> {
        let mut m = Message::new(0, MessageType::Response, OpCode::Query);
        m.answers.push(rec(
            "_smb._tcp.local.",
            RData::PTR(PTR(name("Sean’s MacBook._smb._tcp.local."))),
        ));
        m.answers.push(rec(
            "_smb._tcp.local.",
            RData::PTR(PTR(name("Apple TV._smb._tcp.local."))),
        ));
        // An instance with no SRV in the reply: not credited either.
        m.answers.push(rec(
            "_smb._tcp.local.",
            RData::PTR(PTR(name("Unknown._smb._tcp.local."))),
        ));
        m.additionals.push(rec(
            "Sean’s MacBook._smb._tcp.local.",
            RData::SRV(SRV::new(0, 0, 445, name("Seans-MacBook.local."))),
        ));
        m.additionals.push(rec(
            "Apple TV._smb._tcp.local.",
            RData::SRV(SRV::new(0, 0, 445, name("Apple-TV.local."))),
        ));
        m.additionals
            .push(rec("Seans-MacBook.local.", RData::A(A(sleeper))));
        m.additionals
            .push(rec("Apple-TV.local.", RData::A(A(proxy))));
        m.to_vec().unwrap()
    }

    pub fn chromecast() -> Vec<u8> {
        let mut m = Message::new(0, MessageType::Response, OpCode::Query);
        m.answers.push(rec(
            "_googlecast._tcp.local.",
            RData::PTR(PTR(name(
                "Chromecast-Ultra-0a1b2c3d4e5f._googlecast._tcp.local.",
            ))),
        ));
        m.additionals.push(rec(
            "Chromecast-Ultra-0a1b2c3d4e5f._googlecast._tcp.local.",
            RData::TXT(
                TXT::try_new(
                    [
                        &b"id=0a1b2c3d4e5f"[..],
                        b"md=Chromecast Ultra",
                        b"fn=Living Room TV",
                    ]
                    .into_iter(),
                )
                .unwrap(),
            ),
        ));
        m.to_vec().unwrap()
    }

    fn txt(items: &[&[u8]]) -> RData {
        RData::TXT(TXT::try_new(items.iter().copied()).unwrap())
    }

    /// A MacBook's AirPlay and RAOP answers, with its `_device-info` TXT
    /// (#55).
    pub fn macbook(addr: Ipv4Addr) -> Vec<u8> {
        let mut m = Message::new(0, MessageType::Response, OpCode::Query);
        m.answers.push(rec(
            "_airplay._tcp.local.",
            RData::PTR(PTR(name("Steve’s MacBook Pro._airplay._tcp.local."))),
        ));
        m.additionals.push(rec(
            "Steve’s MacBook Pro._airplay._tcp.local.",
            RData::SRV(SRV::new(0, 0, 7000, name("Steves-MBP.local."))),
        ));
        m.additionals.push(rec(
            "Steve’s MacBook Pro._device-info._tcp.local.",
            txt(&[b"model=MacBookPro18,3", b"osxvers=24"]),
        ));
        m.additionals.push(rec(
            "Steve’s MacBook Pro._airplay._tcp.local.",
            txt(&[
                b"deviceid=AA:BB",
                b"model=MacBookPro18,3",
                b"srcvers=770.8.1",
            ]),
        ));
        m.additionals.push(rec(
            "A1B2C3D4E5F6@Steve’s MacBook Pro._raop._tcp.local.",
            txt(&[b"am=MacBookPro18,3", b"model="]),
        ));
        m.additionals
            .push(rec("Steves-MBP.local.", RData::A(A(addr))));
        m.to_vec().unwrap()
    }

    pub fn reverse(addr: Ipv4Addr, host: &str) -> Vec<u8> {
        let mut m = Message::new(0, MessageType::Response, OpCode::Query);
        m.answers.push(rec(
            &super::mdns::reverse_name(addr),
            RData::PTR(PTR(name(host))),
        ));
        m.to_vec().unwrap()
    }
}

/// A reply to a reverse lookup, written out byte by byte as Avahi sends it
/// (`20.1.168.192.in-addr.arpa PTR nas.local`), with name compression.
fn avahi_reverse() -> Vec<u8> {
    let mut p = vec![
        0x00, 0x00, 0x84, 0x00, // id, response + authoritative
        0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, // 1 question, 1 answer
    ];
    for l in ["20", "1", "168", "192", "in-addr", "arpa"] {
        p.push(l.len() as u8);
        p.extend_from_slice(l.as_bytes());
    }
    p.push(0);
    p.extend_from_slice(&[0x00, 0x0c, 0x00, 0x01]); // PTR, IN
    p.extend_from_slice(&[0xc0, 0x0c]); // name: pointer to the question
    p.extend_from_slice(&[0x00, 0x0c, 0x80, 0x01]); // PTR, IN + cache flush
    p.extend_from_slice(&[0x00, 0x00, 0x00, 0x0a]); // TTL 10
    p.extend_from_slice(&[
        0x00, 0x0b, 3, b'n', b'a', b's', 5, b'l', b'o', b'c', b'a', b'l', 0,
    ]);
    p
}

#[test]
fn mdns_queries() {
    let q = mdns::query(&[mdns::SERVICES.to_string(), "_ipp._tcp.local.".to_string()]).unwrap();
    // id 0, a query, two questions.
    assert_eq!(&q[..6], &[0, 0, 0, 0, 0, 2]);
    assert_eq!(
        mdns::reverse_name(ip("192.168.1.20")),
        "20.1.168.192.in-addr.arpa."
    );
    assert!(mdns::BROWSED.iter().all(|t| t.starts_with('_')));
}

#[test]
fn mdns_replies() {
    let phone = ip("192.168.1.30");
    let r = mdns::parse_reply(&mdns_packets::iphone(phone), phone).unwrap();
    assert_eq!(r.service_types, ["_companion-link._tcp"]);
    assert!(
        r.instances
            .contains(&("_companion-link._tcp".into(), "Sean’s iPhone".into()))
    );
    assert!(
        r.instances
            .contains(&("_raop._tcp".into(), "A1B2C3D4E5F6@Sean’s iPhone".into()))
    );
    assert_eq!(r.hosts, ["Seans-iPhone.local."]);

    // Sent by another address, whose host resolves to the phone: none of
    // the phone's names or instances are credited to the sender.
    let r = mdns::parse_reply(&mdns_packets::iphone(phone), ip("192.168.1.31")).unwrap();
    assert!(r.hosts.is_empty() && r.instances.is_empty());
    assert_eq!(r.service_types, ["_companion-link._tcp"]);

    // A sleep proxy: only what resolves to its own address is its own.
    let proxy = ip("192.168.1.2");
    let r =
        mdns::parse_reply(&mdns_packets::sleep_proxy(proxy, ip("192.168.1.50")), proxy).unwrap();
    assert_eq!(
        r.instances,
        [("_smb._tcp".to_string(), "Apple TV".to_string())]
    );
    assert_eq!(r.hosts, ["Apple-TV.local."]);

    let cast = mdns::parse_reply(&mdns_packets::chromecast(), ip("192.168.1.40")).unwrap();
    assert_eq!(
        cast.friendly,
        [("_googlecast._tcp".to_string(), "Living Room TV".to_string())]
    );

    // A Chromecast's TXT says nothing of its model to the type guess.
    assert!(cast.models.is_empty());

    let mac = ip("192.168.1.41");
    let r = mdns::parse_reply(&mdns_packets::macbook(mac), mac).unwrap();
    assert_eq!(r.models, ["MacBookPro18,3"]);
    // `osxvers=24` is Darwin 24: macOS 15 (#55).
    assert_eq!(r.os_versions, [(1, "15".to_string())]);
    assert!(apply(
        &mut Device::new(mac),
        Finding::OsVersion("15".into())
    ));
    for (darwin, macos) in [("19", "10.15"), ("20", "11"), ("24", "15"), ("25", "26")] {
        assert_eq!(mdns::macos_version(darwin).as_deref(), Some(macos));
    }
    assert_eq!(mdns::macos_version("x"), None);
    assert_eq!(mdns::macos_version("4"), None);
    let mut d = Device::new(mac);
    assert!(apply(&mut d, Finding::Model("MacBookPro18,3".into())));
    assert!(!apply(&mut d, Finding::Model("MacBookPro18,3".into())));
    assert_eq!(d.model.as_deref(), Some("MacBookPro18,3"));
    // Control characters are not kept; a model of nothing else is none.
    assert!(!apply(&mut d, Finding::Model("\u{1b}\u{7}".into())));
    assert_eq!(d.model.as_deref(), Some("MacBookPro18,3"));

    let nas = ip("192.168.1.20");
    let r = mdns::parse_reply(&mdns_packets::reverse(nas, "nas.local."), nas).unwrap();
    assert_eq!(r.hosts, ["nas.local."]);
    // A reverse answer for another address is ignored.
    assert_eq!(
        mdns::parse_reply(
            &mdns_packets::reverse(nas, "nas.local."),
            ip("192.168.1.21")
        ),
        None
    );
    let r = mdns::parse_reply(&avahi_reverse(), nas).unwrap();
    assert_eq!(r.hosts, ["nas.local."]);
    // Queries and garbage are not replies.
    let q = mdns::query(&[mdns::SERVICES.to_string()]).unwrap();
    assert_eq!(mdns::parse_reply(&q, nas), None);
    assert_eq!(mdns::parse_reply(&[0xff; 40], nas), None);
    assert_eq!(mdns::parse_reply(&[], nas), None);
}

#[test]
fn mdns_fuzz() {
    let phone = mdns_packets::iphone(ip("10.0.0.2"));
    let cast = mdns_packets::chromecast();
    let mac = mdns_packets::macbook(ip("10.0.0.2"));
    let avahi = avahi_reverse();
    fuzz(&[&phone, &cast, &mac, &avahi], 512, |b| {
        let _ = mdns::parse_reply(b, ip("10.0.0.2"));
    });
}

// ---- macOS ----

#[test]
fn browsed_types_are_declared_for_macos() {
    let plist = include_str!("../../../apps/opnterm-mac/assets/Info.plist");
    assert!(plist.contains("<string>_services._dns-sd._udp</string>"));
    for t in mdns::BROWSED {
        assert!(plist.contains(&format!("<string>{t}</string>")), "{t}");
    }
}
