// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page's rules: options, library, checks and the command line.
//! Nothing here runs nmap or scans anything.

use std::collections::HashSet;

use opnterm_core::nmap::{
    LIBRARY, OPTIONS, RunAs, Scan, ShellKind, check_typed, clashes, command, needs_admin, option,
    parse_targets, script_warning,
};

fn scan(ids: &[(&str, &str)]) -> Scan {
    let mut s = Scan::default();
    for (id, v) in ids {
        s.set(id, v);
    }
    s
}

#[test]
fn option_ids_and_flags_are_unique() {
    let ids: HashSet<_> = OPTIONS.iter().map(|o| o.id).collect();
    let flags: HashSet<_> = OPTIONS.iter().map(|o| o.flag).collect();
    assert_eq!(ids.len(), OPTIONS.len());
    assert_eq!(flags.len(), OPTIONS.len());
    for o in OPTIONS {
        assert!(!o.label.is_empty() && !o.words.is_empty(), "{}", o.id);
        assert!(o.flag.starts_with('-'), "{}", o.id);
        for x in o.excludes {
            assert!(option(x).is_some(), "{} excludes {x}", o.id);
            assert_ne!(*x, o.id);
        }
    }
}

#[test]
fn library_has_no_clashes() {
    assert_eq!(LIBRARY.len(), 10);
    for e in &LIBRARY {
        let s = (e.scan)();
        assert_eq!(clashes(&s), Vec::<String>::new(), "{}", e.name);
        for id in s.options.keys() {
            assert!(option(id).is_some(), "{} uses {id}", e.name);
        }
    }
}

#[test]
fn clashes_work_both_ways() {
    for ids in [["ports", "top_ports"], ["top_ports", "ports"]] {
        let c = clashes(&scan(&[(ids[0], "80"), (ids[1], "80")]));
        assert_eq!(c, ["Choose either Ports or Top ports, not both."]);
    }
    for ids in [["find_only", "udp"], ["udp", "find_only"]] {
        assert_eq!(clashes(&scan(&[(ids[0], ""), (ids[1], "")])).len(), 1);
    }
    // Both list each other: still said once.
    assert_eq!(
        clashes(&scan(&[("find_only", ""), ("list_only", "")])).len(),
        1
    );
}

const SH: RunAs = RunAs {
    shell: ShellKind::Posix,
    sudo: true,
    program: "nmap",
};
const POWERSHELL: RunAs = RunAs {
    shell: ShellKind::PowerShell,
    sudo: false,
    program: "nmap",
};

fn entry(name: &str) -> Scan {
    let e = LIBRARY.iter().find(|e| e.name == name).expect(name);
    (e.scan)()
}

fn cmd(name: &str, ports: &str, targets: &str, run: &RunAs) -> String {
    let mut s = entry(name);
    s.set("ports", ports);
    command(&s, targets, run).unwrap()
}

#[test]
fn commands_read_as_expected() {
    let udp = "Check a UDP port";
    let tcp = "Check a TCP port";
    assert_eq!(
        cmd(udp, "161", "192.0.2.5", &SH),
        "sudo nmap -sU -p 161 -sV 192.0.2.5"
    );
    assert_eq!(
        cmd(tcp, "443", "192.0.2.5", &SH),
        "nmap -p 443 -sV 192.0.2.5"
    );
    assert_eq!(
        cmd(udp, "53, 161", "192.0.2.5", &SH),
        "sudo nmap -sU -p 53,161 -sV 192.0.2.5"
    );
    assert_eq!(
        cmd(udp, "53,161", "192.0.2.5", &POWERSHELL),
        "nmap -sU -p '53,161' -sV 192.0.2.5"
    );
    assert_eq!(
        cmd(tcp, "22", "2001:db8::1", &SH),
        "nmap -p 22 -sV -6 2001:db8::1"
    );
    assert_eq!(
        cmd(tcp, "22", "2001:db8::/120", &SH),
        "nmap -p 22 -sV -6 2001:db8::/120"
    );
    assert_eq!(
        cmd(tcp, "22", "192.0.2.*", &SH),
        "nmap -p 22 -sV '192.0.2.*'"
    );
    assert_eq!(
        command(&entry("All TCP ports"), "srv.example nas.example", &SH).unwrap(),
        "nmap -p- srv.example nas.example"
    );
    let mut s = entry("Path to the device");
    s.set("speed", "4");
    assert_eq!(
        command(&s, "192.0.2.5", &SH).unwrap(),
        "sudo nmap -sn --traceroute -T4 192.0.2.5"
    );
    s.set("speed", "3");
    assert!(!command(&s, "192.0.2.5", &SH).unwrap().contains("-T"));
}

#[test]
fn every_library_scan_makes_a_command() {
    for e in &LIBRARY {
        let mut s = (e.scan)();
        if s.value("ports") == Some("") {
            s.set("ports", "161");
        }
        assert!(command(&s, "192.0.2.5", &SH).is_ok(), "{}", e.name);
    }
}

#[test]
fn a_program_path_with_spaces_runs_in_powershell() {
    let run = RunAs {
        program: r"C:\Program Files (x86)\Nmap\nmap.exe",
        ..POWERSHELL
    };
    assert_eq!(
        cmd("Check a TCP port", "22", "192.0.2.5", &run),
        r"& 'C:\Program Files (x86)\Nmap\nmap.exe' -p 22 -sV 192.0.2.5"
    );
}

#[test]
fn the_shell_is_known_from_its_name() {
    let of = |p: &str| ShellKind::of(std::path::Path::new(p));
    assert_eq!(of("/bin/zsh"), ShellKind::Posix);
    assert_eq!(of("PowerShell.exe"), ShellKind::PowerShell);
    assert_eq!(of("/usr/local/bin/pwsh"), ShellKind::PowerShell);
}

#[test]
fn udp_and_tcp_together_name_both() {
    let s = scan(&[("udp", ""), ("tcp", ""), ("ports", "53")]);
    let c = command(&s, "192.0.2.5", &SH).unwrap();
    assert!(c.contains("-sT -sU"), "{c}");
}

#[test]
fn hostile_targets_are_refused() {
    for t in [
        "-oN/x", "$(id)", "a;b", "`id`", "a|b", "a'b", "a\u{1b}b", "a&b", "a>b",
    ] {
        assert!(parse_targets(t).is_err(), "{t:?}");
        assert!(command(&entry("Top 100 ports"), t, &SH).is_err(), "{t:?}");
    }
    assert!(parse_targets("").is_err());
    assert!(parse_targets(&"a ".repeat(65)).is_err());
    assert!(parse_targets(&"a".repeat(256)).is_err());
    let e = parse_targets("https://srv.example").unwrap_err();
    assert_eq!(e, "Leave out https:// and type only the name or address.");
}

#[test]
fn extra_flags_never_reach_the_shell() {
    let mut s = Scan {
        extra: "--reason ; reboot $(id)".into(),
        ..Scan::default()
    };
    assert_eq!(
        command(&s, "192.0.2.5", &SH).unwrap(),
        "nmap --reason ';' reboot '$(id)' 192.0.2.5"
    );
    assert_eq!(
        command(&s, "192.0.2.5", &POWERSHELL).unwrap(),
        "nmap --reason ';' reboot '$(id)' 192.0.2.5"
    );
    // PowerShell takes curly quotes as quotes too.
    s.extra = "a\u{2019};reboot".into();
    assert_eq!(
        command(&s, "192.0.2.5", &POWERSHELL).unwrap(),
        "nmap 'a\u{2019}\u{2019};reboot' 192.0.2.5"
    );
    s.extra = "--script-args 'a=b c'".into();
    assert_eq!(
        command(&s, "192.0.2.5", &SH).unwrap(),
        "nmap --script-args 'a=b c' 192.0.2.5"
    );
    for bad in ["\"open", "--reason\nreboot", "a\u{1b}b"] {
        s.extra = bad.into();
        assert!(command(&s, "192.0.2.5", &SH).is_err(), "{bad:?}");
    }
}

#[test]
fn admin_flags_in_the_extra_box_count() {
    let with = |extra: &str| Scan {
        extra: extra.into(),
        ..Scan::default()
    };
    assert!(needs_admin(&with("-O")));
    assert!(needs_admin(&with("--reason -sX")));
    assert!(needs_admin(&with("-sUV")));
    assert!(!needs_admin(&with("-sV --reason")));
    assert!(!needs_admin(&with("-sT")));
}

#[test]
fn bad_ports_are_explained() {
    for p in ["70000", "90-80", "ssh;id", "80,,90", "80-", "1-2-3"] {
        let s = scan(&[("ports", p)]);
        assert!(command(&s, "192.0.2.5", &SH).is_err(), "{p}");
    }
    let s = scan(&[("ports", " ")]);
    assert_eq!(command(&s, "192.0.2.5", &SH).unwrap_err(), "Type a port.");
    let s = scan(&[("ports", "T:80,443,U:53,100-200")]);
    assert_eq!(
        command(&s, "192.0.2.5", &SH).unwrap(),
        "nmap -p T:80,443,U:53,100-200 192.0.2.5"
    );
}

#[test]
fn other_values_are_checked() {
    for (id, bad) in [
        ("top_ports", "0"),
        ("top_ports", "many"),
        ("max_retries", "21"),
        ("speed", "9"),
        ("scripts", ""),
        ("scripts", "$(id)"),
        ("scripts", "-oN"),
        ("host_timeout", ""),
        ("host_timeout", "-oN"),
        ("script_args", "a\nb"),
    ] {
        let s = scan(&[(id, bad)]);
        assert!(command(&s, "192.0.2.5", &SH).is_err(), "{id} {bad:?}");
    }
    let s = scan(&[("scripts", "ssl-cert, http-title")]);
    assert_eq!(
        command(&s, "192.0.2.5", &SH).unwrap(),
        "nmap --script ssl-cert,http-title 192.0.2.5"
    );
}

#[test]
fn clashes_stop_the_command() {
    let s = scan(&[("ports", "80"), ("fast", "")]);
    assert_eq!(
        command(&s, "192.0.2.5", &SH).unwrap_err(),
        "Choose either Ports or Fewer ports, not both."
    );
}

#[test]
fn mixed_address_kinds_are_explained() {
    let s = entry("Top 100 ports");
    assert_eq!(
        command(&s, "192.0.2.5 2001:db8::1", &SH).unwrap_err(),
        "Scan IPv4 and IPv6 addresses separately."
    );
}

#[test]
fn typed_commands_are_checked() {
    for bad in [
        "nmap x\nreboot",
        "nmap {target}",
        "  ",
        "nmap \u{3} x",
        &"a".repeat(4097),
    ] {
        assert!(check_typed(bad).is_err(), "{bad:?}");
    }
    assert!(check_typed("nmap -sn 192.0.2.0/24 | grep up").is_ok());
}

#[test]
fn risky_scripts_warn() {
    for c in [
        "nmap --script vuln x",
        "nmap --script=ssh-brute x",
        "nmap --script \"not safe\" x",
        "nmap --script 'http-*' x",
        "nmap --script ssl-cert,dos x",
        "nmap --script all x",
    ] {
        assert!(script_warning(c).is_some(), "{c}");
    }
    for c in [
        "nmap --script ssl-cert,ssl-enum-ciphers x",
        "nmap --script-args vulns.showall x",
        "nmap vuln.example",
    ] {
        assert!(script_warning(c).is_none(), "{c}");
    }
}
