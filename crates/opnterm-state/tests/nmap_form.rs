// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page's choices, without a window.

use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::nmap::{Entry, LIBRARY, SavedBody, SavedScan, ShellKind};
use opnterm_state::nmap_form::{NmapForm, RunFrom};

fn form() -> NmapForm {
    NmapForm::new(ShellKind::Posix, "nmap".into(), true)
}

fn entry(name: &str) -> &'static Entry {
    LIBRARY.iter().find(|e| e.name == name).unwrap()
}

fn host(root: bool) -> RunFrom {
    RunFrom::Host {
        workspace: WorkspaceId::new(),
        host: HostId::new(),
        root,
    }
}

#[test]
fn picking_a_scan_keeps_the_target() {
    let mut f = form();
    f.targets = "192.0.2.5".into();
    f.pick(entry("Top 100 ports"));
    assert_eq!(f.command().unwrap(), "nmap --top-ports 100 192.0.2.5");
    f.pick(entry("Check a UDP port"));
    assert_eq!(f.command().unwrap_err(), "Type a port.");
    f.set("ports", "161");
    assert_eq!(f.command().unwrap(), "sudo nmap -sU -p 161 -sV 192.0.2.5");
}

#[test]
fn the_command_shows_before_a_target_is_typed() {
    let mut f = form();
    f.pick(entry("Top 100 ports"));
    assert!(f.command().is_err());
    assert_eq!(f.shown(), "nmap --top-ports 100 {target}");
}

#[test]
fn typed_text_wins_until_back_to_options() {
    let mut f = form();
    f.targets = "192.0.2.5".into();
    f.pick(entry("Top 100 ports"));
    f.edit_command("nmap -F 192.0.2.5 | tail -3".into());
    assert!(f.is_typed());
    f.set("version", "");
    assert_eq!(f.command().unwrap(), "nmap -F 192.0.2.5 | tail -3");
    f.back_to_options();
    assert!(!f.is_typed());
    assert_eq!(
        f.command().unwrap(),
        "nmap --top-ports 100 -sV 192.0.2.5",
        "the options as they are now"
    );
}

#[test]
fn saving_typed_text_drops_the_target() {
    let mut f = form();
    f.targets = "192.0.2.5".into();
    f.edit_command("nmap -F 192.0.2.5".into());
    assert_eq!(f.to_save(), SavedBody::Typed("nmap -F {target}".into()));
    assert!(!f.keeps_address());
    f.edit_command("nmap -F 192.0.2.9".into());
    assert!(f.keeps_address());
}

#[test]
fn picking_a_saved_typed_scan_fills_the_target() {
    let saved = SavedScan {
        name: "Mine".into(),
        body: SavedBody::Typed("nmap -F {target}".into()),
    };
    let mut f = form();
    f.pick_saved(&saved);
    assert!(f.command().is_err(), "no target yet");
    f.targets = "192.0.2.5".into();
    assert_eq!(f.command().unwrap(), "nmap -F 192.0.2.5");
    f.targets = "192.0.2.6".into();
    assert_eq!(f.shown(), "nmap -F 192.0.2.6");
    assert_eq!(f.to_save(), saved.body);
}

#[test]
fn root_hosts_get_no_sudo() {
    let mut f = form();
    f.targets = "192.0.2.5".into();
    f.pick(entry("What system is it"));
    f.from = host(false);
    assert!(f.command().unwrap().starts_with("sudo nmap "));
    f.from = host(true);
    assert!(f.command().unwrap().starts_with("nmap "));
}

#[test]
fn ssh_hosts_use_posix_quoting_from_windows() {
    let mut f = NmapForm::new(ShellKind::PowerShell, r"C:\Nmap\nmap.exe".into(), false);
    f.targets = "192.0.2.5".into();
    f.pick(entry("Common UDP services"));
    assert_eq!(
        f.command().unwrap(),
        r"& 'C:\Nmap\nmap.exe' -sU -p '53,67,123,161,514' 192.0.2.5"
    );
    assert!(f.windows_admin_note());
    f.from = host(false);
    assert_eq!(
        f.command().unwrap(),
        "sudo nmap -sU -p 53,67,123,161,514 192.0.2.5"
    );
    assert!(!f.windows_admin_note());
}

#[test]
fn a_new_device_replaces_a_command_typed_for_another() {
    let mut f = NmapForm::new(ShellKind::Posix, "nmap".into(), true);
    f.pick(&LIBRARY[2]);
    f.targets = "192.0.2.5".into();
    f.edit_command("nmap -F 192.0.2.5".into());
    f.aim_at("192.0.2.9".into());
    assert!(!f.is_typed());
    assert_eq!(f.command().unwrap(), "nmap --top-ports 100 192.0.2.9");
}

#[test]
fn a_typed_command_follows_the_target_box() {
    let mut f = form();
    f.set_targets("192.0.2.5".into());
    f.edit_command("nmap -F 192.0.2.5 --reason".into());
    // As typed in the box, one key at a time.
    for t in ["192.0.2.", "", "192.0.2.9"] {
        f.set_targets(t.into());
    }
    assert!(f.is_typed());
    assert_eq!(f.command().unwrap(), "nmap -F 192.0.2.9 --reason");
    assert!(!f.ignores_target());
}

#[test]
fn a_typed_command_with_its_own_address_says_so() {
    let mut f = form();
    f.set_targets("192.0.2.5".into());
    f.edit_command("nmap -F 192.0.2.7".into());
    assert!(f.ignores_target());
    f.back_to_options();
    assert!(!f.ignores_target());
}

#[test]
fn a_second_address_is_kept_and_told() {
    let mut f = form();
    f.set_targets("192.0.2.5".into());
    f.edit_command("nmap 192.0.2.5 192.0.2.9".into());
    assert!(f.keeps_address());
    f.back_to_options();
    assert!(!f.keeps_address());
    f.set_extra("--exclude 192.0.2.9".into());
    assert!(f.keeps_address());
}

#[test]
fn an_nmap_installed_meanwhile_is_used() {
    let mut f = NmapForm::new(ShellKind::PowerShell, "nmap".into(), false);
    f.pick(&LIBRARY[2]);
    f.set_targets("192.0.2.5".into());
    let path = r"C:\Program Files (x86)\Nmap\nmap.exe";
    f.set_local_program(path.into());
    assert!(f.command().unwrap().contains(path));
}
