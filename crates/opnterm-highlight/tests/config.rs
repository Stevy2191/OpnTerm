// SPDX-License-Identifier: GPL-3.0-or-later
//! Cleaning a saved config (#161). Made-up configs.

use opnterm_highlight::config::clean;
use opnterm_highlight::{ConfigCommand, builtin_profiles};

fn of(id: &str) -> ConfigCommand {
    let p = builtin_profiles().iter().find(|p| p.id == id).unwrap();
    p.config.clone().unwrap()
}

fn cisco(bytes: u32, at: &str, clock: u32) -> String {
    format!(
        "Building configuration...\n\nCurrent configuration : {bytes} bytes\n!\n\
         ! Last configuration change at {at}\n! NVRAM config last updated at {at}\n!\n\
         hostname core-sw-01\n!\ninterface GigabitEthernet0/1\n description uplink\n!\n\
         ntp clock-period {clock}\nend\n"
    )
}

#[test]
fn two_cisco_saves_minutes_apart_are_equal() {
    let a = clean(
        &of("cisco-ios"),
        &cisco(1234, "10:40:38 UTC Mon Dec 21 2026", 17_179_870),
    );
    let b = clean(
        &of("cisco-ios"),
        &cisco(1240, "10:52:01 UTC Mon Dec 21 2026", 17_179_912),
    );
    assert_eq!(a, b);
    assert!(a.contains("hostname core-sw-01\n"), "{a}");
    assert!(a.contains("\n description uplink\n"), "{a}");
    assert!(a.ends_with("\nend\n"), "{a}");
}

#[test]
fn edgeswitch_uptime_is_dropped() {
    let at = |up: &str, time: &str| {
        format!(
            "!Current Configuration:\n!\n!System Description \"EdgeSwitch 24-Port\"\n\
             !System Up Time          \"{up}\"\n!Current SNTP Synchronized Time: {time}\n!\n\
             vlan database\nvlan 10\nexit\n"
        )
    };
    let a = clean(
        &of("edgeswitch"),
        &at("5 days 3 hrs 2 mins 10 secs", "Dec 21 10:40:38 2026 UTC"),
    );
    let b = clean(
        &of("edgeswitch"),
        &at("5 days 4 hrs 0 mins 2 secs", "Dec 21 11:38:30 2026 UTC"),
    );
    assert_eq!(a, b);
    assert!(a.contains("vlan 10\n"));
}

#[test]
fn line_endings_and_trailing_space() {
    assert_eq!(clean(&of("cisco-ios"), "a \r\nb\r\n\r\n"), "a\nb\n");
    assert_eq!(clean(&of("cisco-ios"), "\r\n \r\n"), "");
}

#[test]
fn a_real_change_still_shows() {
    let before = cisco(1234, "10:40:38 UTC Mon Dec 21 2026", 1);
    let after = before.replace("description uplink", "description uplink-2");
    assert_ne!(
        clean(&of("cisco-ios"), &before),
        clean(&of("cisco-ios"), &after)
    );
}
