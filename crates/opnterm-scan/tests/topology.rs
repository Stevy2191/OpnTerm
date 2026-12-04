// SPDX-License-Identifier: GPL-3.0-or-later
//! Switch topology on recorded SNMP walks (tests/walks, no switch
//! needed): the LLDP and CDP neighbours, the forwarding tables of both
//! MIBs, where each address is plugged in; and the SNMP client walking a
//! pretend switch (the `agent` feature) over v2c and v3.
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use opnterm_scan::snmp::agent::{Agent, User};
use opnterm_scan::snmp::usm::{AuthProto, PrivProto};
use opnterm_scan::snmp::{Client, Error, Security, Walk, parse_walk_text};
use opnterm_scan::topology::{self, Kind, Learned, Protocol, mac_text};
use zeroize::Zeroizing;

fn walk(name: &str) -> Walk {
    let path = format!("{}/tests/walks/{name}.walk", env!("CARGO_MANIFEST_DIR"));
    parse_walk_text(&std::fs::read_to_string(path).unwrap())
}

fn port<'a>(l: &'a Learned, name: &str) -> &'a topology::Port {
    l.ports.iter().find(|p| p.name == name).unwrap_or_else(|| {
        panic!(
            "no port {name} in {:?}",
            l.ports.iter().map(|p| &p.name).collect::<Vec<_>>()
        )
    })
}

fn macs(p: &topology::Port) -> Vec<String> {
    p.macs.iter().map(mac_text).collect()
}

#[test]
fn lldp_and_the_q_bridge_table() {
    let l = topology::parse(&walk("sw-core"));
    assert_eq!(l.sys_name.as_deref(), Some("sw-core"));
    assert!(l.sys_descr.as_deref().unwrap().starts_with("Juniper"));
    // LLDP's port numbers (501...) matched to IF-MIB's by name.
    let up = port(&l, "ge-0/0/48");
    assert_eq!(up.index, 48);
    assert!(up.is_uplink());
    let n = &up.neighbours[0];
    assert_eq!(n.protocol, Protocol::Lldp);
    assert_eq!(n.name.as_deref(), Some("sw-access"));
    assert_eq!(n.port.as_deref(), Some("Gi0/1"));
    assert_eq!(n.address, Some(Ipv4Addr::new(10, 0, 0, 3)));
    assert_eq!(n.chassis_mac, Some([0x00, 0x1b, 0x54, 0xaa, 0x00, 0x01]));
    assert_eq!(n.kind, Kind::Switch);
    assert_eq!(
        macs(up),
        [
            "00:1b:54:aa:00:01",
            "52:54:00:00:00:44",
            "52:54:00:00:00:55"
        ]
    );

    let ap = port(&l, "ge-0/0/2");
    assert_eq!(ap.neighbours[0].kind, Kind::AccessPoint);
    assert_eq!(ap.neighbours[0].name.as_deref(), Some("ap-lobby"));
    // A MAC port ID shows as a MAC address.
    assert_eq!(ap.neighbours[0].port.as_deref(), Some("24:5a:4c:00:00:02"));
    assert_eq!(ap.neighbours[0].address, Some(Ipv4Addr::new(10, 0, 0, 40)));
    assert!(!ap.is_uplink());
    let phone = port(&l, "ge-0/0/3");
    assert_eq!(phone.neighbours[0].kind, Kind::Phone);
    assert_eq!(macs(phone), ["00:04:f2:aa:bb:cc", "52:54:00:00:00:33"]);
    // The switch's own address (status self) and port 0 are left out;
    // a port with nothing on it is not listed.
    assert!(
        l.ports
            .iter()
            .all(|p| !macs(p).contains(&"00:11:22:33:44:00".to_string()))
    );
    assert!(
        l.ports
            .iter()
            .all(|p| p.name != "ge-0/0/4" && p.name != "vlan.1")
    );
}

#[test]
fn cdp_and_the_bridge_table() {
    let l = topology::parse(&walk("sw-access"));
    assert_eq!(l.sys_name.as_deref(), Some("sw-access.example.net"));
    let up = port(&l, "Gi0/1");
    let n = &up.neighbours[0];
    assert_eq!(n.protocol, Protocol::Cdp);
    assert_eq!(n.name.as_deref(), Some("sw-core"));
    assert_eq!(n.port.as_deref(), Some("ge-0/0/48"));
    assert_eq!(n.address, Some(Ipv4Addr::new(10, 0, 0, 2)));
    assert_eq!(n.description.as_deref(), Some("Juniper EX2300-24P"));
    assert_eq!(n.kind, Kind::Switch);
    assert!(up.is_uplink());
    let phone = port(&l, "Gi0/5");
    assert_eq!(phone.neighbours[0].kind, Kind::Phone);
    assert_eq!(
        phone.neighbours[0].address,
        Some(Ipv4Addr::new(10, 0, 5, 20))
    );
    assert_eq!(macs(phone), ["00:aa:bb:cc:dd:ee"]);
    // Bridge ports (7) become ifIndex (10107) and its name.
    let desk = port(&l, "Gi0/7");
    assert_eq!(desk.index, 10107);
    assert!(desk.neighbours.is_empty());
    assert_eq!(macs(desk), ["52:54:00:00:00:44", "52:54:00:00:00:55"]);
}

#[test]
fn each_address_on_the_port_it_is_plugged_into() {
    let core = topology::parse(&walk("sw-core"));
    let access = topology::parse(&walk("sw-access"));
    let p = topology::placements(&[&core, &access], |_, _| false);
    let at = |m: &str| {
        p.iter().find(|x| mac_text(&x.mac) == m).map(|x| {
            let l = [&core, &access][x.switch];
            (
                x.switch,
                l.ports
                    .iter()
                    .find(|q| q.index == x.port)
                    .unwrap()
                    .name
                    .clone(),
            )
        })
    };
    // Seen by sw-access only through its uplink: on sw-core's port.
    assert_eq!(at("52:54:00:12:34:56"), Some((0, "ge-0/0/1".into())));
    assert_eq!(at("aa:bb:cc:00:00:01"), Some((0, "ge-0/0/2".into())));
    assert_eq!(at("52:54:00:00:00:33"), Some((0, "ge-0/0/3".into())));
    // Seen by sw-core only through its uplink: on sw-access's port.
    assert_eq!(at("52:54:00:00:00:44"), Some((1, "Gi0/7".into())));
    assert_eq!(at("00:aa:bb:cc:dd:ee"), Some((1, "Gi0/5".into())));
    // Only ever behind uplinks: nowhere.
    assert_eq!(at("00:1b:54:aa:00:01"), None);
    assert_eq!(at("00:1f:12:00:00:30"), None);
}

/// A pretend switch on a free port of 127.0.0.1.
async fn agent(walk: Walk, community: Option<&str>, user: Option<User>) -> SocketAddr {
    let sock = tokio::net::UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = sock.local_addr().unwrap();
    tokio::spawn(Agent::new(walk, community.map(str::to_string), user).serve(sock));
    addr
}

fn v2c(c: &str) -> Security {
    Security::V2c {
        community: Zeroizing::new(c.into()),
    }
}

fn v3(user: &str, auth: &str, privacy: &str) -> Security {
    Security::V3 {
        user: user.into(),
        auth: Some((AuthProto::Sha256, Zeroizing::new(auth.into()))),
        privacy: Some((PrivProto::Aes128, Zeroizing::new(privacy.into()))),
    }
}

#[tokio::test]
async fn walks_over_v2c_match_the_recording() {
    let recorded = walk("sw-core");
    let addr = agent(recorded.clone(), Some("lab-ro"), None).await;
    let mut c = Client::connect(addr, v2c("lab-ro"), Duration::from_millis(500))
        .await
        .unwrap();
    let got = topology::poll(&mut c).await.unwrap();
    assert_eq!(topology::parse(&got), topology::parse(&recorded));
    // One table, and everything (across many GetBulk answers), in order.
    let lldp = c.walk(topology::LLDP_REM).await.unwrap();
    let want: Walk = recorded
        .iter()
        .filter(|(o, _)| o.starts_with(topology::LLDP_REM))
        .cloned()
        .collect();
    assert_eq!(lldp, want);
    assert_eq!(lldp.len(), 27);
    let all = c.walk(&[1]).await.unwrap();
    assert_eq!(all, recorded);
    // More than two GetBulk answers (30 rows each).
    assert!(all.len() > 60, "{}", all.len());
    // The BRIDGE table is not walked when Q-BRIDGE has one.
    let access = agent(walk("sw-access"), Some("lab-ro"), None).await;
    let mut c = Client::connect(access, v2c("lab-ro"), Duration::from_millis(500))
        .await
        .unwrap();
    let got = topology::parse(&topology::poll(&mut c).await.unwrap());
    assert_eq!(got.ports.iter().map(|p| p.macs.len()).sum::<usize>(), 5);
}

#[tokio::test]
async fn a_wrong_community_gets_no_answer() {
    let addr = agent(walk("sw-core"), Some("lab-ro"), None).await;
    let mut c = Client::connect(addr, v2c("public"), Duration::from_millis(150))
        .await
        .unwrap();
    let e = topology::poll(&mut c).await.unwrap_err();
    assert_eq!(e, Error::NoAnswer);
    assert!(e.to_string().contains("did not answer"));
}

#[tokio::test]
async fn walks_over_v3_signed_and_encrypted() {
    let user = User {
        name: "opnterm".into(),
        auth: Some((AuthProto::Sha256, "auth-pass-phrase".into())),
        privacy: Some((PrivProto::Aes128, "priv-pass-phrase".into())),
    };
    let recorded = walk("sw-access");
    let addr = agent(recorded.clone(), None, Some(user)).await;
    let mut c = Client::connect(
        addr,
        v3("opnterm", "auth-pass-phrase", "priv-pass-phrase"),
        Duration::from_millis(500),
    )
    .await
    .unwrap();
    let got = topology::poll(&mut c).await.unwrap();
    assert_eq!(topology::parse(&got), topology::parse(&recorded));

    // The wrong passwords and user, in words (never the secrets).
    let wrong = Client::connect(
        addr,
        v3("opnterm", "not-the-password", "priv-pass-phrase"),
        Duration::from_millis(300),
    )
    .await
    .unwrap()
    .walk(topology::SYSTEM)
    .await
    .unwrap_err();
    assert_eq!(
        wrong,
        Error::Refused("the authentication password is wrong".into())
    );
    assert!(!wrong.to_string().contains("not-the-password"));
    let wrong = Client::connect(
        addr,
        v3("opnterm", "auth-pass-phrase", "another-priv-pw"),
        Duration::from_millis(300),
    )
    .await
    .unwrap()
    .walk(topology::SYSTEM)
    .await
    .unwrap_err();
    assert_eq!(
        wrong,
        Error::Refused("the privacy password is wrong".into())
    );
    let wrong = Client::connect(
        addr,
        v3("someone", "auth-pass-phrase", "priv-pass-phrase"),
        Duration::from_millis(300),
    )
    .await
    .unwrap()
    .walk(topology::SYSTEM)
    .await
    .unwrap_err();
    assert_eq!(
        wrong,
        Error::Refused("the switch does not know this SNMPv3 user".into())
    );
}

/// Hostile answers never panic the readers.
#[test]
fn random_answers_do_not_panic() {
    use opnterm_scan::snmp::message;
    let core = walk("sw-core");
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let pdu = message::Pdu {
        tag: opnterm_scan::snmp::ber::GET_RESPONSE,
        request_id: 5,
        a: 0,
        b: 0,
        binds: core[..40].to_vec(),
    };
    let good = message::v2c(b"lab-ro", &pdu);
    for _ in 0..20_000 {
        let mut b = good.clone();
        for _ in 0..(next() % 6 + 1) {
            let i = (next() as usize) % b.len();
            b[i] = next() as u8;
        }
        let cut = (next() as usize) % (b.len() + 1);
        let _ = message::parse_v2c(&b[..cut]);
        if let Some(r) = message::parse_v3(&b[..cut]) {
            let _ = r.open(&b[..cut], &message::Keys::default());
        }
        let mut w = core.clone();
        w.truncate((next() as usize) % (w.len() + 1));
        let _ = topology::parse(&w);
    }
}
