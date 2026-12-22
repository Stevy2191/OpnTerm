// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page's rules: options, library, checks and the command line.
//! Nothing here runs nmap or scans anything.

use std::collections::HashSet;

use opnterm_core::nmap::{
    LIBRARY, NmapPrefs, OPTIONS, Os, PROBE_COMMAND, Probe, RunAs, SavedBody, Scan, ShellKind,
    check_typed, clashes, command, fill_target, find_local, install_command, names_address,
    needs_admin, option, parse_probe, parse_targets, script_warning, strip_target,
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

#[test]
fn disturbing_scripts_without_a_telling_name_warn_too() {
    for name in [
        "http-slowloris",
        "smb-flood",
        "http-sql-injection",
        "ftp-vsftpd-backdoor",
    ] {
        let c = format!("nmap --script {name} x");
        assert!(script_warning(&c).is_some(), "{c}");
    }
}

#[test]
fn addresses_are_seen_in_a_command() {
    for c in [
        "nmap {target} 192.0.2.9",
        "nmap --exclude=192.0.2.0/24 {target}",
        "nmap -D192.0.2.9 {target}",
        "nmap -6 2001:db8::1",
        "nmap '192.0.2.9'",
    ] {
        assert!(names_address(c), "{c}");
    }
    for c in ["nmap -p 80,443 --open {target}", "nmap -p 1-100 {target}"] {
        assert!(!names_address(c), "{c}");
    }
}

#[test]
fn saved_scans_round_trip() {
    let mut p = NmapPrefs::default();
    let mut s = entry("Check a UDP port");
    s.set("ports", "161");
    s.extra = "--reason".into();
    p.save("SNMP", SavedBody::Options(s.clone())).unwrap();
    p.save("Mine", SavedBody::Typed("nmap -A {target}".into()))
        .unwrap();
    assert_eq!(NmapPrefs::from_json(Some(&p.to_json())), p);

    let mut v = p.to_json();
    v["saved"][0]["options"]["nope"] = "1".into();
    v["saved"].as_array_mut().unwrap().push("junk".into());
    assert_eq!(NmapPrefs::from_json(Some(&v)), p);
    for junk in [serde_json::json!(3), serde_json::json!({"saved": 3})] {
        assert_eq!(NmapPrefs::from_json(Some(&junk)), NmapPrefs::default());
    }
    assert_eq!(NmapPrefs::from_json(None), NmapPrefs::default());
}

#[test]
fn saved_scans_are_named_replaced_and_limited() {
    let body = |t: &str| SavedBody::Typed(t.into());
    let mut p = NmapPrefs::default();
    assert!(p.save("  ", body("a")).is_err());
    assert!(p.save(&"n".repeat(61), body("a")).is_err());
    assert!(p.save("Long", body(&"a".repeat(4097))).is_err());
    p.save(" One ", body("a")).unwrap();
    p.save("One", body("b")).unwrap();
    assert_eq!(p.saved.len(), 1);
    assert_eq!(p.saved[0].body, body("b"));
    p.save("Two", body("c")).unwrap();
    assert!(p.rename("One", "Two").is_err());
    p.rename("One", "Three").unwrap();
    assert!(p.saved.iter().any(|s| s.name == "Three"));
    p.remove("Two");
    assert_eq!(p.saved.len(), 1);
    for i in 0..99 {
        p.save(&format!("n{i}"), body("x")).unwrap();
    }
    assert!(p.save("One too many", body("x")).is_err());
    assert!(p.save("n5", body("y")).is_ok(), "replacing still works");
}

#[test]
fn saved_scans_keep_no_target() {
    assert_eq!(
        strip_target("nmap -p 80 192.0.2.5", "192.0.2.5"),
        "nmap -p 80 {target}"
    );
    assert_eq!(
        strip_target("nmap 192.0.2.55", "192.0.2.5"),
        "nmap 192.0.2.55"
    );
    assert_eq!(
        strip_target("nmap '192.0.2.*' srv.example -v", "192.0.2.* srv.example"),
        "nmap {target} -v"
    );
    let sh = ShellKind::Posix;
    assert_eq!(
        fill_target("nmap {target} -v", "192.0.2.* srv.example", sh).unwrap(),
        "nmap '192.0.2.*' srv.example -v"
    );
    assert!(fill_target("nmap {target}", "$(id)", sh).is_err());
    assert!(fill_target("nmap {target}", "", sh).is_err());
    assert_eq!(
        fill_target("nmap 192.0.2.9", "", sh).unwrap(),
        "nmap 192.0.2.9"
    );
}

#[test]
fn probe_answers() {
    let missing = |rest: &str| parse_probe(&format!("opnterm-nmap=no\n{rest}\n"));
    assert_eq!(parse_probe("opnterm-nmap=yes\nos=Linux\n"), Probe::Found);
    assert_eq!(
        parse_probe("Welcome!\r\nopnterm-nmap=yes\r\n"),
        Probe::Found
    );
    for (rest, os) in [
        ("os=Linux\nid=ubuntu debian", Os::Debian),
        ("os=Linux\nid=debian ", Os::Debian),
        ("os=Linux\nid=rocky rhel centos fedora", Os::Fedora),
        ("os=Linux\nid=arch ", Os::Arch),
        ("os=Linux\nid=opensuse-leap suse opensuse", Os::Suse),
        ("os=Linux\nid=alpine ", Os::Alpine),
        ("os=Darwin", Os::Mac),
        ("os=FreeBSD\nid=freebsd ", Os::Other),
        ("", Os::Other),
    ] {
        assert_eq!(missing(rest), Probe::Missing(os), "{rest}");
    }
    for none in ["% Invalid input detected", ""] {
        assert_eq!(parse_probe(none), Probe::NoShell);
    }
    assert_eq!(install_command(Os::Mac), Some("brew install nmap"));
    assert_eq!(install_command(Os::Other), None);
}

#[cfg(unix)]
#[test]
fn probe_script_runs() {
    let out = std::process::Command::new("sh")
        .args(["-c", PROBE_COMMAND])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_ne!(
        parse_probe(&String::from_utf8_lossy(&out.stdout)),
        Probe::NoShell
    );
}

#[cfg(unix)]
#[test]
fn find_local_looks_in_the_extra_folders() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("nmap");
    std::fs::write(&file, "#!/bin/sh\n").unwrap();
    let none = Some(std::ffi::OsStr::new(""));
    assert_eq!(find_local(none, &[dir.path()]), None, "not a program");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(find_local(none, &[dir.path()]), Some(file.clone()));
    assert_eq!(find_local(Some(dir.path().as_os_str()), &[]), Some(file));
    assert_eq!(find_local(none, &[]), None);
}
