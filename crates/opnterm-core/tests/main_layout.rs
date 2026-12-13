// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::main_layout::*;
use opnterm_core::model::Protocol;

#[test]
fn ssh_hosts_get_every_button_in_order() {
    assert_eq!(host_actions(Protocol::Ssh), HostAction::ORDER.to_vec());
}

#[test]
fn telnet_has_no_files_or_tunnels() {
    assert_eq!(
        host_actions(Protocol::Telnet),
        vec![HostAction::Terminal, HostAction::More]
    );
    assert_eq!(
        host_actions(Protocol::Serial),
        vec![HostAction::Terminal, HostAction::More]
    );
}

#[test]
fn rdp_and_vnc_only_more() {
    assert_eq!(host_actions(Protocol::Rdp), vec![HostAction::More]);
    assert_eq!(host_actions(Protocol::Vnc), vec![HostAction::More]);
}

#[test]
fn drawer_closes_when_a_terminal_takes_focus() {
    let mut d = Drawer { open: true };
    d.on_terminal_focus();
    assert!(!d.open);
}

#[test]
fn hosts_icon_toggles_other_rail_items_close() {
    let mut d = Drawer { open: false };
    d.on_rail(RailItem::Hosts);
    assert!(d.open);
    d.on_rail(RailItem::Hosts);
    assert!(!d.open);
    d.open = true;
    d.on_rail(RailItem::Dashboard);
    assert!(!d.open);
    d.open = true;
    d.on_rail(RailItem::Settings);
    assert!(!d.open);
}

#[test]
fn toggle_flips_and_constants_are_locked() {
    let mut d = Drawer::default();
    d.toggle();
    assert!(d.open);
    assert_eq!(
        (TITLE_BAR, RAIL, DRAWER, TAB_ROW, STATUS_BAR),
        (40.0, 52.0, 280.0, 36.0, 24.0)
    );
    assert_eq!((PANE_GAP, PANE_RADIUS, PANE_HEADER), (6.0, 8.0, 24.0));
    assert_eq!(RailItem::TOP.len(), 4);
    assert_eq!(MORE_MENU.len(), 7);
    assert_eq!(LOCAL_LABEL, "local shell · always here");
}
