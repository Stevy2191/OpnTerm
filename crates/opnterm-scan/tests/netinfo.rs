// SPDX-License-Identifier: GPL-3.0-or-later
//! Which network this computer is on: the default gateway parsers (recorded
//! Linux and macOS output), the Wi-Fi name parsers and matching a scanned
//! range to its interface, gateway and gateway MAC.

use std::net::Ipv4Addr;

use opnterm_scan::neigh::parse_ip_neigh;
use opnterm_scan::netinfo::*;
use opnterm_scan::{Interface, MacAddr, Network};

fn v4(s: &str) -> Ipv4Addr {
    s.parse().unwrap()
}

fn net(s: &str) -> Network {
    let (a, p) = s.split_once('/').unwrap();
    Network::new(v4(a), p.parse().unwrap()).unwrap()
}

fn mac(s: &str) -> MacAddr {
    s.parse().unwrap()
}

fn gw(interface: &str, addr: &str) -> Gateway {
    Gateway {
        interface: interface.into(),
        addr: v4(addr),
    }
}

fn iface(name: &str, addr: &str, network: &str) -> Interface {
    Interface {
        name: name.into(),
        addr: v4(addr),
        network: net(network),
    }
}

// The kernel prints the gateway as a little-endian machine stores it; the
// recorded file is from one.
#[cfg(target_endian = "little")]
#[test]
fn linux_proc_net_route() {
    let g = parse_proc_net_route(include_str!("fixtures/proc_net_route.txt"));
    // Lowest metric first; one per interface (eth0's metric 200 route is
    // dropped); no gateway-less route (wg0, subnets) and no route that is
    // not up (eth1).
    assert_eq!(g, [gw("eth0", "10.10.0.1"), gw("wlan0", "192.168.1.1")]);
}

#[test]
fn linux_proc_net_route_odd_input() {
    assert!(parse_proc_net_route("").is_empty());
    assert!(parse_proc_net_route("Iface\tDestination\n").is_empty());
    // Short and unparsable lines are skipped.
    let text = "Iface\tDestination\tGateway\nwlan0\t00000000\nwlan0\tzz\tzz\tzz\t0\t0\t0\tzz\n";
    assert!(parse_proc_net_route(text).is_empty());
}

#[test]
fn macos_netstat_rn() {
    let g = parse_netstat_rn(include_str!("fixtures/netstat_rn.txt"));
    // `link#18` is not an address; the rest are not default routes.
    assert_eq!(g, [gw("en0", "192.168.1.1"), gw("utun4", "10.8.0.1")]);
}

#[test]
fn macos_netstat_rn_older_columns() {
    // Before macOS 11 there were Refs and Use columns before Netif.
    let text = "Routing tables\n\nInternet:\n\
        Destination        Gateway            Flags        Refs      Use   Netif Expire\n\
        default            192.168.0.1        UGSc           75        0     en1\n\
        default            192.168.0.254      UGScI           1        0     en1\n";
    assert_eq!(parse_netstat_rn(text), [gw("en1", "192.168.0.1")]);
}

#[test]
fn nmcli_active_wifi() {
    let text = include_str!("fixtures/nmcli_wifi_list.txt");
    assert_eq!(parse_nmcli_active(text).as_deref(), Some("Home:Net \\ 2"));
    assert_eq!(parse_nmcli_active("no:Other\nno:\n"), None);
    // A hidden network that is active has no name to show.
    assert_eq!(parse_nmcli_active("yes:\n"), None);
}

#[test]
fn wifi_names_are_cleaned() {
    // As `iwgetid -r` prints it.
    assert_eq!(clean_wifi("HomeNet\n").as_deref(), Some("HomeNet"));
    assert_eq!(clean_wifi("").as_deref(), None);
    assert_eq!(clean_wifi("\n").as_deref(), None);
    // Hidden characters go; the length is capped.
    assert_eq!(clean_wifi("Ho\u{202e}me\u{7}").as_deref(), Some("Home"));
    let long = "x".repeat(100);
    assert!(clean_wifi(&long).unwrap().chars().count() <= MAX_WIFI_CHARS);
}

#[test]
fn wifi_name_refuses_option_like_interfaces() {
    assert_eq!(wifi_name(""), None);
    assert_eq!(wifi_name("--help"), None);
}

/// This computer: Wi-Fi on 192.168.1.0/24 with a router, a Docker bridge
/// with no gateway, and Ethernet on a network whose router has the same
/// address as another's.
fn machine() -> (Vec<Interface>, Vec<Gateway>) {
    (
        vec![
            iface("docker0", "172.17.0.1", "172.17.0.0/16"),
            iface("eth1", "10.0.0.5", "10.0.0.0/24"),
            iface("wlan0", "192.168.1.23", "192.168.1.0/24"),
        ],
        vec![gw("wlan0", "192.168.1.1"), gw("eth1", "10.0.0.1")],
    )
}

#[test]
fn identify_finds_the_interface_gateway_and_mac() {
    let (ifs, gws) = machine();
    let table = parse_ip_neigh(
        "192.168.1.1 dev wlan0 lladdr a4:83:e7:01:02:03 STALE\n\
         192.168.1.40 dev wlan0 lladdr b8:27:eb:12:34:56 REACHABLE\n",
    );
    let want = NetworkIdentity {
        subnet: net("192.168.1.0/24"),
        interface: "wlan0".into(),
        gateway: Some(v4("192.168.1.1")),
        gateway_mac: Some(mac("a4:83:e7:01:02:03")),
        wifi: None,
    };
    assert_eq!(
        identify(net("192.168.1.0/24"), &ifs, &gws, &table).as_ref(),
        Some(&want)
    );
    // Part of the subnet is the same network.
    assert_eq!(
        identify(net("192.168.1.128/25"), &ifs, &gws, &table).as_ref(),
        Some(&want)
    );
    assert_eq!(
        identify(net("192.168.1.40/32"), &ifs, &gws, &table).as_ref(),
        Some(&want)
    );
}

#[test]
fn identify_without_a_gateway_or_its_mac() {
    let (ifs, gws) = machine();
    // No gateway on the Docker bridge.
    let id = identify(net("172.17.0.0/16"), &ifs, &gws, &[]).unwrap();
    assert_eq!((id.interface.as_str(), id.gateway), ("docker0", None));
    assert_eq!(id.gateway_mac, None);
    // A gateway the neighbour table has not seen.
    let id = identify(net("10.0.0.0/24"), &ifs, &gws, &[]).unwrap();
    assert_eq!(id.gateway, Some(v4("10.0.0.1")));
    assert_eq!(id.gateway_mac, None);
}

#[test]
fn identify_refuses_networks_that_are_not_attached() {
    let (ifs, gws) = machine();
    // A routed or VPN range: no gateway MAC could tell it apart.
    assert_eq!(identify(net("172.20.0.0/24"), &ifs, &gws, &[]), None);
    assert_eq!(identify(net("192.168.1.0/24"), &[], &gws, &[]), None);
}

#[test]
fn identify_prefers_the_narrowest_interface() {
    let ifs = vec![
        iface("eth0", "10.0.0.5", "10.0.0.0/8"),
        iface("eth1", "10.1.2.5", "10.1.2.0/24"),
    ];
    let gws = vec![gw("eth0", "10.0.0.1"), gw("eth1", "10.1.2.1")];
    let id = identify(net("10.1.2.0/24"), &ifs, &gws, &[]).unwrap();
    assert_eq!(id.interface, "eth1");
    assert_eq!(id.gateway, Some(v4("10.1.2.1")));
}

#[test]
fn identify_ignores_a_gateway_outside_the_subnet() {
    // Some point-to-point setups route through an address not on the
    // interface's subnet; that is not this network's router.
    let ifs = vec![iface("eth0", "10.0.0.5", "10.0.0.0/24")];
    let gws = vec![gw("eth0", "192.0.2.1")];
    let id = identify(net("10.0.0.0/24"), &ifs, &gws, &[]).unwrap();
    assert_eq!(id.gateway, None);
}

#[test]
fn gateway_mac_is_taken_from_the_right_interface() {
    let table = parse_ip_neigh(
        "10.0.0.1 dev eth1 lladdr 02:22:33:44:55:66 REACHABLE\n\
         10.0.0.1 dev wlan0 lladdr a4:83:e7:01:02:03 REACHABLE\n",
    );
    let g = v4("10.0.0.1");
    assert_eq!(
        gateway_mac(g, "wlan0", &table),
        Some(mac("a4:83:e7:01:02:03"))
    );
    assert_eq!(
        gateway_mac(g, "eth1", &table),
        Some(mac("02:22:33:44:55:66"))
    );
    // Only on another interface: a different router, so no MAC.
    assert_eq!(gateway_mac(g, "eth9", &table), None);
}

#[test]
fn gateway_mac_from_a_table_without_interfaces() {
    // An entry that names no interface still counts.
    let mut table = parse_ip_neigh("192.168.1.1 dev wlan0 lladdr a4:83:e7:01:02:03 STALE\n");
    table[0].interface = None;
    assert_eq!(
        gateway_mac(v4("192.168.1.1"), "wlan0", &table),
        Some(mac("a4:83:e7:01:02:03"))
    );
}

#[test]
fn attached_networks_are_those_with_a_gateway() {
    let ifs = vec![
        iface("wlan0", "192.168.1.20", "192.168.1.0/24"),
        iface("eth1", "10.9.0.2", "10.9.0.0/30"),
        iface("tun0", "10.8.0.2", "10.8.0.0/24"),
    ];
    let gws = vec![
        gw("wlan0", "192.168.1.1"),
        // Not on its own interface's subnet: no network to watch.
        gw("tun0", "172.16.0.1"),
    ];
    let table = parse_ip_neigh("192.168.1.1 dev wlan0 lladdr a4:83:e7:01:02:03 REACHABLE\n");
    let ids = identify_attached(&ifs, &gws, &table);
    assert_eq!(ids.len(), 1);
    assert_eq!(ids[0].subnet, net("192.168.1.0/24"));
    assert_eq!(ids[0].gateway, Some(v4("192.168.1.1")));
    assert_eq!(ids[0].gateway_mac, Some(mac("a4:83:e7:01:02:03")));
    // No neighbour entry yet: still listed, without the MAC.
    let ids = identify_attached(&ifs, &gws, &[]);
    assert_eq!(ids[0].gateway_mac, None);
    // A second default route on the same interface is not listed twice.
    let twice = vec![gw("wlan0", "192.168.1.1"), gw("wlan0", "192.168.1.254")];
    assert_eq!(identify_attached(&ifs, &twice, &[]).len(), 1);
}

/// Prints what this computer reports, to check the tools on a real system:
/// `cargo test -p opnterm-scan --test netinfo -- --ignored --nocapture`.
#[test]
#[ignore = "reads this computer's network"]
fn this_computer() {
    println!("gateways: {:?}", gateways());
    for i in opnterm_scan::interfaces() {
        println!("{}: {:?}", i.label(), current(i.network));
    }
    println!("attached: {:?}", attached());
}
