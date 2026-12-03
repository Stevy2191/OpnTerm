// SPDX-License-Identifier: GPL-3.0-or-later
//! `wg-quick` files from routers and tools: what is read, what is written
//! back, what is left out, and the keys.

use std::net::IpAddr;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::network::{DEFAULT_KEEPALIVE, DEFAULT_MTU, IpNet, Network, NetworkKey};
use opnterm_core::secret::Secret;
use opnterm_wg::config::{
    ConfError, FormField, MAX_CONF_BYTES, NetworkForm, WgConf, next_address, parse,
    parse_addresses, peer_block, write,
};
use opnterm_wg::keys;

const FIXTURES: [(&str, &str); 8] = [
    ("opnsense", include_str!("fixtures/opnsense.conf")),
    ("pfsense", include_str!("fixtures/pfsense.conf")),
    ("unifi", include_str!("fixtures/unifi.conf")),
    ("mikrotik", include_str!("fixtures/mikrotik.conf")),
    ("wg-easy", include_str!("fixtures/wg-easy.conf")),
    ("glinet", include_str!("fixtures/glinet.conf")),
    ("wg-genkey", include_str!("fixtures/wg-genkey.conf")),
    (
        "no-private-key",
        include_str!("fixtures/no-private-key.conf"),
    ),
];

fn net(s: &str) -> IpNet {
    s.parse().unwrap()
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn fixture(name: &str) -> WgConf {
    let (_, text) = FIXTURES.iter().find(|(n, _)| *n == name).unwrap();
    parse(text).unwrap_or_else(|e| panic!("{name}: {e}"))
}

static WORKSPACE: std::sync::LazyLock<WorkspaceId> = std::sync::LazyLock::new(WorkspaceId::new);

fn network(conf: WgConf) -> (Network, Option<NetworkKey>) {
    conf.into_network(*WORKSPACE, "Home")
}

#[test]
fn every_fixture_reads() {
    for (name, text) in FIXTURES {
        let c = parse(text).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(keys::decode(&c.peer.public_key).is_ok(), "{name}");
        assert!(!c.addresses.is_empty(), "{name}");
        assert!(!c.peer.allowed_ips.is_empty(), "{name}");
    }
}

#[test]
fn what_each_fixture_holds() {
    let c = fixture("opnsense");
    assert_eq!(c.addresses, [net("10.10.10.2/32")]);
    assert_eq!(c.dns, [ip("10.10.10.1")]);
    assert_eq!(
        c.peer.allowed_ips,
        [net("10.10.10.0/24"), net("192.168.1.0/24")]
    );
    assert_eq!(c.peer.endpoint, "vpn.example.com:51820");
    assert_eq!(c.mtu, DEFAULT_MTU);
    assert!(c.ignored.is_empty());

    // pfSense: no keepalive in the file gets the default; ListenPort is
    // not used (the app picks its own port).
    let c = fixture("pfsense");
    assert_eq!(c.peer.persistent_keepalive, Some(DEFAULT_KEEPALIVE));
    assert!(c.peer.preshared_key.is_some());
    assert!(c.dns.is_empty());
    assert_eq!(
        c.ignored.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(),
        ["ListenPort"]
    );

    let c = fixture("unifi");
    assert_eq!(c.peer.allowed_ips, [net("0.0.0.0/0")]);

    // CRLF line endings.
    let c = fixture("mikrotik");
    assert_eq!(c.peer.endpoint, "203.0.113.77:13231");
    assert_eq!(c.dns, [ip("192.168.88.1")]);

    // `PersistentKeepalive = 0` is off.
    let c = fixture("wg-easy");
    assert_eq!(
        c.addresses,
        [net("10.8.0.2/24"), net("fdcc:ad94:bacf:61a4::cafe:2/112")]
    );
    assert_eq!(c.dns, [ip("1.1.1.1"), ip("2606:4700:4700::1111")]);
    assert_eq!(c.peer.persistent_keepalive, None);
    assert_eq!(c.mtu, 1420);

    let c = fixture("glinet");
    assert_eq!(c.mtu, 1412);
    assert_eq!(c.peer.endpoint, "abc1234.glddns.com:51820");

    // Repeated Address lines add up; an allowed range drops host bits.
    let c = fixture("wg-genkey");
    assert_eq!(
        c.addresses,
        [net("10.200.0.5/32"), net("fd42:42:42::5/128")]
    );
    assert_eq!(c.dns, [ip("10.200.0.1")]);
    assert_eq!(
        c.peer.allowed_ips,
        [
            net("10.200.0.0/24"),
            net("192.168.50.0/24"),
            net("fd42:42:42::/64")
        ]
    );
    assert_eq!(c.peer.endpoint, "[2001:db8::1]:51820");
    assert_eq!(c.peer.persistent_keepalive, Some(15));

    let c = fixture("no-private-key");
    assert!(c.private_key.is_none());
    let (_, key) = network(c);
    assert_eq!(key, None);
}

#[test]
fn conf_round_trip() {
    for (name, text) in FIXTURES {
        let (n, key) = network(parse(text).unwrap());
        // With this device's key, as a file to take elsewhere.
        let written = write(&n, key.as_ref());
        let again = parse(&written).unwrap_or_else(|e| panic!("{name}: {e}\n{}", *written));
        assert!(again.ignored.is_empty(), "{name}: {:?}", again.ignored);
        let (mut n2, key2) = network(again);
        n2.id = n.id;
        assert_eq!(n2, n, "{name}");
        assert_eq!(
            key2.map(|k| (k.private_key, k.preshared_key)),
            key.clone().map(|k| (k.private_key, k.preshared_key)),
            "{name}"
        );
        // Without it, as a synced network is shared: no secret at all.
        let bare = write(&n, None);
        assert!(!bare.contains("PrivateKey"), "{name}");
        assert!(!bare.contains("PresharedKey"), "{name}");
        let (mut n3, key3) = network(parse(&bare).unwrap());
        n3.id = n.id;
        assert_eq!((n3, key3), (n.clone(), None), "{name}");
    }
}

#[test]
fn post_up_ignored_never_run() {
    let marker = std::path::Path::new("/tmp/opnterm-wg-postup-ran");
    let _ = std::fs::remove_file(marker);
    let c = fixture("wg-genkey");
    let ignored: Vec<(String, Option<String>)> = c
        .ignored
        .iter()
        .map(|i| (i.key.clone(), i.detail.clone()))
        .collect();
    assert_eq!(
        ignored,
        [
            ("DNS".into(), Some("search domain home.lan".into())),
            ("Table".into(), None),
            ("FwMark".into(), None),
            ("SaveConfig".into(), None),
            ("PreUp".into(), None),
            ("PostUp".into(), None),
            ("PostDown".into(), None),
        ]
    );
    // What the app shows never includes the command.
    let shown: Vec<String> = c.ignored.iter().map(ToString::to_string).collect();
    assert!(shown.contains(&"PostUp (line 11): not used".to_string()));
    assert!(
        !shown
            .iter()
            .any(|s| s.contains("iptables") || s.contains("touch"))
    );
    // Nothing ran, and nothing of it is written back.
    assert!(!marker.exists());
    let (n, key) = network(c);
    let written = write(&n, key.as_ref());
    for k in ["PostUp", "PreUp", "PostDown", "Table", "FwMark", "touch"] {
        assert!(!written.contains(k), "{k}");
    }
}

#[test]
fn keepalive_values() {
    let base = |extra: &str| {
        format!(
            "[Interface]\nAddress = 10.0.0.2/32\n[Peer]\nPublicKey = {}\n\
             Endpoint = a.example:1\nAllowedIPs = 10.0.0.0/24\n{extra}",
            fixture("opnsense").peer.public_key
        )
    };
    let ka = |extra: &str| parse(&base(extra)).unwrap().peer.persistent_keepalive;
    assert_eq!(ka(""), Some(DEFAULT_KEEPALIVE));
    assert_eq!(ka("PersistentKeepalive = 0"), None);
    assert_eq!(ka("PersistentKeepalive = off"), None);
    assert_eq!(ka("PersistentKeepalive = 40"), Some(40));
    assert!(parse(&base("PersistentKeepalive = soon")).is_err());
}

#[test]
fn bad_files_say_why() {
    let pk = fixture("opnsense").peer.public_key;
    let conf = |iface: &str, peers: &str| format!("[Interface]\n{iface}\n{peers}");
    let peer = |endpoint: &str| {
        format!("[Peer]\nPublicKey = {pk}\nEndpoint = {endpoint}\nAllowedIPs = 10.0.0.0/24\n")
    };
    let addr = "Address = 10.0.0.2/32";
    let good = peer("a.example:51820");
    assert!(parse(&conf(addr, &good)).is_ok());

    let err = |text: &str| parse(text).unwrap_err();
    assert_eq!(err(&conf(addr, "")), ConfError::PeerCount(0));
    assert_eq!(
        err(&conf(addr, &format!("{good}{good}"))),
        ConfError::PeerCount(2)
    );
    assert_eq!(
        err(&conf("", &good)),
        ConfError::Missing("[Interface] Address")
    );
    assert_eq!(err(&good), ConfError::Missing("[Interface] section"));
    assert_eq!(
        err(&conf(
            addr,
            &format!("[Peer]\nPublicKey = {pk}\nAllowedIPs = 10.0.0.0/24\n")
        )),
        ConfError::Missing("[Peer] Endpoint")
    );
    for endpoint in [
        "a.example",
        "a.example:0",
        "a.example:99999",
        "2001:db8::1:51820",
        "[nope]:1",
        ":51820",
        "a b:1",
    ] {
        assert!(
            matches!(err(&conf(addr, &peer(endpoint))), ConfError::Line(..)),
            "{endpoint}"
        );
    }
    assert!(parse(&conf(addr, &peer("[2001:db8::1]:51820"))).is_ok());
    assert!(parse(&conf(addr, &peer("192.0.2.1:51820"))).is_ok());

    // Line numbers point at the problem.
    assert_eq!(
        err(&conf("Address = 10.0.0.2/32\nPrivateKey = short", &good)),
        ConfError::Line(
            3,
            "PrivateKey: not a WireGuard key (44 characters of base64)".into()
        )
    );
    assert!(matches!(
        err(&conf("Address = 10.0.0.2/32\nMTU = 100", &good)),
        ConfError::Line(3, _)
    ));
    assert!(matches!(
        err(&conf("Address = 10.0.0.300/32", &good)),
        ConfError::Line(2, _)
    ));
    assert!(matches!(
        err(&format!("Address = 1.2.3.4\n{}", conf(addr, &good))),
        ConfError::Line(1, _)
    ));
    assert!(matches!(
        err(&conf(addr, &format!("{good}[Other]\n"))),
        ConfError::Line(..)
    ));
    assert!(matches!(
        err(&conf(
            "Address = 10.0.0.2/32\nMTU = 1400\nMTU = 1400",
            &good
        )),
        ConfError::Line(4, _)
    ));
    assert_eq!(err(&"#".repeat(MAX_CONF_BYTES + 1)), ConfError::TooLarge);
}

#[test]
fn messages_do_not_echo_odd_text() {
    let e = parse("[Interface]\nAddress = \u{1b}[31mred\n")
        .unwrap_err()
        .to_string();
    assert!(!e.contains('\u{1b}'), "{e}");
}

#[test]
fn public_keys_match_wg_pubkey() {
    // Made with `wg genkey | tee /dev/stderr | wg pubkey` for this test.
    for (private, public) in [
        (
            "EIYE2SpgrJSYDoF0J9hRx3oyCz0rRk8jI1uSVXASv2k=",
            "Zj/tKXFkFz4HdsNF/RNDQJ5YpvxoeMEhB5jHIxXJLTM=",
        ),
        (
            "YIfukZIjHh0zXbGM5688amfU65k1wjBeZOOmvS2iFVY=",
            "4kZb1bygQqH3vOvOw9CRdRdu5Rq+3rFgN5AyN0g2hDw=",
        ),
    ] {
        assert_eq!(keys::public_key(&Secret::from(private)).unwrap(), public);
    }
    assert!(keys::public_key(&Secret::from("not a key")).is_err());
}

#[test]
fn generated_keys_are_new_and_clamped() {
    let a = keys::generate();
    let b = keys::generate();
    assert_ne!(a, b);
    assert_eq!(a.expose().len(), 44);
    let bytes = keys::decode(a.expose()).unwrap();
    assert_eq!(bytes[0] & 7, 0);
    assert_eq!(bytes[31] & 0xc0, 0x40);
    assert_ne!(keys::public_key(&a).unwrap(), keys::public_key(&b).unwrap());
    // The key never shows in debug output.
    assert_eq!(format!("{a:?}"), "Secret(***)");
}

fn form() -> NetworkForm {
    NetworkForm {
        endpoint: " home.example.com:51820 ".into(),
        public_key: keys::public_key(&keys::generate()).unwrap(),
        addresses: "10.8.0.2/32".into(),
        allowed_ips: "192.168.1.0/24, 10.8.0.0/24".into(),
        dns: "192.168.1.1".into(),
    }
}

#[test]
fn create_form_checks_each_field() {
    let conf = form().check().unwrap();
    assert_eq!(conf.private_key, None);
    assert_eq!(conf.peer.endpoint, "home.example.com:51820");
    assert_eq!(conf.addresses, [net("10.8.0.2/32")]);
    assert_eq!(
        conf.peer.allowed_ips,
        [net("192.168.1.0/24"), net("10.8.0.0/24")]
    );
    assert_eq!(conf.dns, [ip("192.168.1.1")]);
    assert_eq!(conf.mtu, DEFAULT_MTU);
    assert_eq!(conf.peer.persistent_keepalive, Some(DEFAULT_KEEPALIVE));
    // DNS may be empty.
    let empty_dns = NetworkForm {
        dns: String::new(),
        ..form()
    };
    assert!(empty_dns.check().unwrap().dns.is_empty());

    let field = |f: NetworkForm| f.check().unwrap_err().0;
    assert_eq!(
        field(NetworkForm {
            endpoint: "home.example.com".into(),
            ..form()
        }),
        FormField::Endpoint
    );
    assert_eq!(
        field(NetworkForm {
            endpoint: "  ".into(),
            ..form()
        }),
        FormField::Endpoint
    );
    assert_eq!(
        field(NetworkForm {
            public_key: "not a key".into(),
            ..form()
        }),
        FormField::PublicKey
    );
    assert_eq!(
        field(NetworkForm {
            addresses: "".into(),
            ..form()
        }),
        FormField::Addresses
    );
    assert_eq!(
        field(NetworkForm {
            allowed_ips: "".into(),
            ..form()
        }),
        FormField::AllowedIps
    );
    assert_eq!(
        field(NetworkForm {
            dns: "lan".into(),
            ..form()
        }),
        FormField::Dns
    );
}

#[test]
fn peer_block_for_the_router() {
    let (network, _) = network(form().check().unwrap());
    let private = keys::generate();
    let public = keys::public_key(&private).unwrap();
    // A second device, with its own address from the router.
    let key = NetworkKey {
        network: network.id,
        private_key: private,
        preshared_key: None,
        addresses: vec![net("10.8.0.3/24")],
    };
    let block = peer_block(&network, &key, "Laptop (OpnTerm)").unwrap();
    assert_eq!(
        block.as_str(),
        format!("[Peer]\n# Laptop (OpnTerm)\nPublicKey = {public}\nAllowedIPs = 10.8.0.3/32\n")
    );
    // The device's own address is what its tunnel uses, and what its file
    // says.
    assert!(write(&network, Some(&key)).contains("Address = 10.8.0.3/24\n"));
    // A preshared key goes with it; the private key never does.
    let psk = keys::generate();
    let key = NetworkKey {
        preshared_key: Some(psk.clone()),
        addresses: Vec::new(),
        ..key
    };
    let block = peer_block(&network, &key, "Laptop").unwrap();
    assert!(block.contains(&format!("PresharedKey = {}\n", psk.expose())));
    assert!(block.contains("AllowedIPs = 10.8.0.2/32\n"));
    assert!(!block.contains(key.private_key.expose()));
}

#[test]
fn device_addresses() {
    assert_eq!(
        parse_addresses("10.8.0.3, fd00::3/128").unwrap(),
        [net("10.8.0.3/32"), net("fd00::3/128")]
    );
    assert!(parse_addresses(" ").is_err());
    assert!(parse_addresses("10.8.0.300").is_err());
    assert_eq!(next_address(&net("10.8.0.2/24")), Some(net("10.8.0.3/24")));
    assert_eq!(next_address(&net("fd00::2/128")), Some(net("fd00::3/128")));
    assert_eq!(next_address(&net("255.255.255.255/32")), None);
}
