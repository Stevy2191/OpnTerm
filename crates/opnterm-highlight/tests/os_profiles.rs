// SPDX-License-Identifier: GPL-3.0-or-later
//! The macOS and Windows profiles: detection and sample command output.

use opnterm_highlight::*;

fn profile(id: &str) -> &'static Profile {
    builtin_profiles().iter().find(|p| p.id == id).unwrap()
}

fn detected(lines: &[&str]) -> Option<&'static str> {
    detect(builtin_profiles(), lines).map(|p| p.id.as_str())
}

/// The coloured pieces of `line` with their slot.
fn slots<'a>(id: &str, line: &'a str) -> Vec<(&'a str, Slot)> {
    Highlighter::new(profile(id))
        .unwrap()
        .spans(line)
        .iter()
        .filter_map(|s| match s.fg {
            Some(ColorRef::Slot(slot)) => Some((&line[s.range.clone()], slot)),
            _ => None,
        })
        .collect()
}

fn has(id: &str, line: &str, text: &str, slot: Slot) {
    let got = slots(id, line);
    assert!(
        got.contains(&(text, slot)),
        "{text:?} as {slot:?} in {line:?}: {got:?}"
    );
}

fn lacks(id: &str, line: &str, text: &str) {
    let got = slots(id, line);
    assert!(
        got.iter().all(|(t, _)| *t != text),
        "{text:?} coloured in {line:?}: {got:?}"
    );
}

#[test]
fn detects_macos_prompts_and_uname() {
    assert_eq!(
        detected(&["Last login: Tue Dec  8", "Steves-MBP:~ steve$ "]),
        Some("macos")
    );
    assert_eq!(detected(&["steve@Steves-MacBook-Pro ~ % "]), Some("macos"));
    assert_eq!(
        detected(&["Darwin Steves-MBP.local 24.1.0 Darwin Kernel"]),
        Some("macos")
    );
    // Still Linux for the Linux prompts.
    assert_eq!(detected(&["steve@box:~$"]), Some("linux"));
    assert_eq!(detected(&["root@box:/opt/stacks# "]), Some("linux"));
}

#[test]
fn detects_windows_prompts_and_banner() {
    assert_eq!(detected(&[r"C:\Users\steve>"]), Some("windows"));
    assert_eq!(detected(&[r"PS C:\Users\steve> "]), Some("windows"));
    assert_eq!(
        detected(&["Microsoft Windows [Version 10.0.22631.4460]"]),
        Some("windows")
    );
    // Cisco keeps its prompts.
    assert_eq!(detected(&["Switch>"]), Some("cisco-ios"));
}

#[test]
fn macos_ifconfig() {
    let m = "macos";
    let line = "en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500";
    has(m, line, "en0", Slot::Interface);
    has(m, line, "UP", Slot::Up);
    has(m, line, "RUNNING", Slot::Up);
    has(m, "\tether a4:83:e7:1:2:3", "a4:83:e7:1:2:3", Slot::Mac);
    let line = "\tinet6 fe80::1c2b:3d4e:5f60:7a8b%en0 prefixlen 64 secured scopeid 0xb";
    has(m, line, "fe80::1c2b:3d4e:5f60:7a8b%en0", Slot::Ip);
    has(
        m,
        "\tinet 192.168.1.20 netmask 0xffffff00",
        "192.168.1.20",
        Slot::Ip,
    );
    has(m, "\tstatus: active", "status: active", Slot::Up);
    has(m, "\tstatus: inactive", "status: inactive", Slot::Down);
    has(
        m,
        "lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST>",
        "lo0",
        Slot::Interface,
    );
    has(
        m,
        "utun3: flags=8051<UP,POINTOPOINT>",
        "utun3",
        Slot::Interface,
    );
    has(m, "awdl0: flags=8863<UP>", "awdl0", Slot::Interface);
}

#[test]
fn macos_netstat_networksetup_pmset_log() {
    let m = "macos";
    let line = "default            192.168.1.1        UGScg                 en0";
    has(m, line, "192.168.1.1", Slot::Ip);
    has(m, line, "en0", Slot::Interface);
    has(
        m,
        "fe80::%lo0/64      fe80::1%lo0        UcI   lo0",
        "fe80::%lo0/64",
        Slot::Ip,
    );
    has(
        m,
        "Ethernet Address: a4:83:e7:01:02:03",
        "a4:83:e7:01:02:03",
        Slot::Mac,
    );
    // pmset: nothing to colour, and the percentage is not an address.
    let line = " -InternalBattery-0 (id=1234)\t87%; charging; 0:42 remaining present: true";
    lacks(m, line, "0:42");
    let line = "2026-12-08 10:40:38.123456-0600 localhost kernel[0]: <Error> disk0 failed";
    has(m, line, "<Error>", Slot::Error);
    has(m, line, "failed", Slot::Error);
    lacks(m, line, "10:40:38");
    has(m, "kernel[0]: <Notice> wake", "<Notice>", Slot::Log);
    has(
        m,
        "ls: /private: Operation not permitted",
        "Operation not permitted",
        Slot::Error,
    );
    has(
        m,
        "Steves-MBP:~ steve$ ifconfig",
        "Steves-MBP:~ steve$",
        Slot::Prompt,
    );
    has(
        m,
        "steve@Steves-MBP ~ % ls",
        "steve@Steves-MBP",
        Slot::Prompt,
    );
}

#[test]
fn windows_ipconfig() {
    let w = "windows";
    has(
        w,
        "Ethernet adapter Ethernet 2:",
        "Ethernet 2",
        Slot::Interface,
    );
    has(w, "Wireless LAN adapter Wi-Fi:", "Wi-Fi", Slot::Interface);
    let line = "Ethernet adapter vEthernet (Default Switch):";
    has(w, line, "vEthernet (Default Switch)", Slot::Interface);
    let line = "   Physical Address. . . . . . . . . : 00-15-5D-01-02-03";
    has(w, line, "00-15-5D-01-02-03", Slot::Mac);
    let line = "   IPv4 Address. . . . . . . . . . . : 192.168.1.10(Preferred)";
    has(w, line, "192.168.1.10", Slot::Ip);
    let line = "   Link-local IPv6 Address . . . . . : fe80::1c2b:3d4e:5f60:7a8b%12(Preferred)";
    has(w, line, "fe80::1c2b:3d4e:5f60:7a8b%12", Slot::Ip);
    let line = "   Media State . . . . . . . . . . . : Media disconnected";
    has(w, line, "Media disconnected", Slot::Down);
}

#[test]
fn windows_get_netadapter_service_netstat() {
    let w = "windows";
    let line = "Ethernet  Intel(R) Ethernet Connection I219-V   12 Up    00-15-5D-01-02-03  1 Gbps";
    has(w, line, "Up", Slot::Up);
    has(w, line, "00-15-5D-01-02-03", Slot::Mac);
    let line = "Loopback Pseudo-Interface 1  Software Loopback  1 Up";
    has(w, line, "Loopback Pseudo-Interface 1", Slot::Interface);
    has(w, "Wi-Fi     Disconnected", "Disconnected", Slot::Down);
    has(
        w,
        "Running  WinRM              Windows Remote Management",
        "Running",
        Slot::Up,
    );
    has(
        w,
        "Stopped  Spooler            Print Spooler",
        "Stopped",
        Slot::Down,
    );
    let line = "  TCP    0.0.0.0:22             0.0.0.0:0              LISTENING";
    has(w, line, "0.0.0.0", Slot::Ip);
    has(
        w,
        "  TCP    [::]:22                [::]:0                 LISTENING",
        "::",
        Slot::Ip,
    );
    has(
        w,
        r"PS C:\Users\steve> Get-Service",
        r"PS C:\Users\steve>",
        Slot::Prompt,
    );
    has(
        w,
        r"C:\Users\steve>ipconfig",
        r"C:\Users\steve>",
        Slot::Prompt,
    );
}

#[test]
fn windows_powershell_error() {
    let w = "windows";
    has(
        w,
        "Get-Item : Access is denied",
        "Access is denied",
        Slot::Error,
    );
    let line = "    + CategoryInfo          : PermissionDenied: (C:\\secret:String) [Get-Item]";
    let got = slots(w, line);
    assert!(got.iter().all(|(_, s)| *s == Slot::Error), "{got:?}");
    assert_eq!(got.iter().map(|(t, _)| t.len()).sum::<usize>(), line.len());
    let line = "    + FullyQualifiedErrorId : ItemExistsUnauthorizedAccessError";
    assert!(slots(w, line).iter().all(|(_, s)| *s == Slot::Error));
    let line = "WARNING: The names of some imported commands include unapproved verbs.";
    let got = slots(w, line);
    assert_eq!(got.iter().map(|(t, _)| t.len()).sum::<usize>(), line.len());
    assert!(got.iter().all(|(_, s)| *s == Slot::Warning), "{got:?}");
}
