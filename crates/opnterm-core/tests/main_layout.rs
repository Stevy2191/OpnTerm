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
    let mut d = drawer(true);
    d.on_terminal_focus();
    assert!(!d.open);
}

#[test]
fn hosts_icon_toggles_other_rail_items_close() {
    let mut d = drawer(false);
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
    // The web's rail, and the desktop's with Nmap.
    assert_eq!(
        RailItem::TOP,
        [
            RailItem::Hosts,
            RailItem::Dashboard,
            RailItem::Discovery,
            RailItem::Credentials
        ]
    );
    assert_eq!(
        RailItem::DESKTOP_TOP,
        [
            RailItem::Hosts,
            RailItem::Dashboard,
            RailItem::Discovery,
            RailItem::Nmap,
            RailItem::Credentials
        ]
    );
    assert_eq!(MORE_MENU.len(), 7);
    assert_eq!(LOCAL_LABEL, "local shell · always here");
}

#[test]
fn icon_files_exist_for_every_action() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let svg_dirs = [
        root.join("crates/opnterm-ui/assets/icons/host"),
        root.join("apps/opnterm-web/static/icons/host"),
    ];
    let android = root.join("apps/opnterm-android/app/src/main/res/drawable");
    for action in HostAction::ORDER {
        let name = format!("{action:?}").to_lowercase();
        for dir in &svg_dirs {
            let path = dir.join(format!("{name}.svg"));
            let svg = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(
                !svg.contains('#'),
                "{} has a hard-coded colour",
                path.display()
            );
            assert!(svg.contains("currentColor"), "{}", path.display());
        }
        let xml = android.join(format!("host_{name}.xml"));
        assert!(xml.exists(), "{} is missing", xml.display());
    }
}

fn has() -> CardHas {
    CardHas {
        forwards: false,
        tunnel_running: false,
        metrics: true,
    }
}

#[test]
fn card_buttons_follow_the_feature_switches() {
    use HostAction::*;
    use opnterm_core::about::Features;
    // A plain SSH host: terminal, files, tmux, metrics, more.
    let plain = Features::default();
    assert_eq!(
        card_actions(Protocol::Ssh, &plain, has()),
        vec![Terminal, Files, Tmux, Metrics, More]
    );
    // Switched off by the user: gone.
    let off = Features {
        files: Some(false),
        tmux: Some(false),
        metrics: Some(false),
        ..Features::default()
    };
    assert_eq!(
        card_actions(Protocol::Ssh, &off, has()),
        vec![Terminal, More]
    );
    // Docker and Services only when turned on; Tunnels with forwards.
    let on = Features {
        docker: Some(true),
        services: Some(true),
        ..Features::default()
    };
    let fwd = CardHas {
        forwards: true,
        ..has()
    };
    assert_eq!(
        card_actions(Protocol::Ssh, &on, fwd),
        HostAction::ORDER.to_vec()
    );
    // Tunnels switched off still shows while one runs (to stop it).
    let no_tunnels = Features {
        tunnels: Some(false),
        ..Features::default()
    };
    assert!(!card_actions(Protocol::Ssh, &no_tunnels, fwd).contains(&Tunnels));
    let running = CardHas {
        tunnel_running: true,
        ..fwd
    };
    assert!(card_actions(Protocol::Ssh, &no_tunnels, running).contains(&Tunnels));
    // Metrics only when collected.
    let none = CardHas {
        metrics: false,
        ..has()
    };
    assert!(!card_actions(Protocol::Ssh, &plain, none).contains(&Metrics));
    // Other protocols: never more than host_actions allows.
    assert_eq!(
        card_actions(Protocol::Telnet, &on, fwd),
        vec![Terminal, More]
    );
    assert_eq!(card_actions(Protocol::Rdp, &on, fwd), vec![More]);
}

#[test]
fn a_narrow_card_keeps_terminal_and_more() {
    use HostAction::*;
    let all = HostAction::ORDER.to_vec();
    assert_eq!(fit_actions(all.clone(), 8), all);
    assert_eq!(
        fit_actions(all.clone(), 5),
        vec![Terminal, Files, Tmux, Metrics, More]
    );
    assert_eq!(fit_actions(all.clone(), 2), vec![Terminal, More]);
    // Never fewer than Terminal and More, even with no room.
    assert_eq!(fit_actions(all, 0), vec![Terminal, More]);
    assert_eq!(fit_actions(vec![More], 0), vec![More]);
}

#[test]
fn the_tool_strip_is_the_host_buttons_that_apply_in_the_strips_order() {
    use ToolKind::*;
    use opnterm_core::about::Features;
    use opnterm_core::main_layout::{ToolKind, tools_for};
    // A plain SSH host: what its card shows (no Docker, Services, Tunnels).
    assert_eq!(
        tools_for(Protocol::Ssh, &Features::default(), has()),
        vec![Terminal, Files, Tmux, Metrics]
    );
    // Everything on: the strip's own order, not the card's.
    let on = Features {
        docker: Some(true),
        services: Some(true),
        ..Features::default()
    };
    let fwd = CardHas {
        forwards: true,
        ..has()
    };
    assert_eq!(
        tools_for(Protocol::Ssh, &on, fwd),
        vec![Terminal, Files, Services, Docker, Tmux, Tunnels, Metrics]
    );
    assert_eq!(tools_for(Protocol::Ssh, &on, fwd), ToolKind::ORDER.to_vec());
    // Switched off by the user, or metrics not collected: gone.
    let off = Features {
        files: Some(false),
        tmux: Some(false),
        ..Features::default()
    };
    assert_eq!(
        tools_for(Protocol::Ssh, &off, has()),
        vec![Terminal, Metrics]
    );
    let none = CardHas {
        metrics: false,
        ..has()
    };
    assert!(!tools_for(Protocol::Ssh, &on, none).contains(&Metrics));
    // A running tunnel keeps Tunnels on the strip.
    let no_tunnels = Features {
        tunnels: Some(false),
        ..Features::default()
    };
    let running = CardHas {
        tunnel_running: true,
        ..fwd
    };
    assert!(tools_for(Protocol::Ssh, &no_tunnels, running).contains(&Tunnels));
    // Other protocols: the terminal only, or nothing (own window).
    assert_eq!(tools_for(Protocol::Telnet, &on, fwd), vec![Terminal]);
    assert_eq!(tools_for(Protocol::Serial, &on, fwd), vec![Terminal]);
    assert!(tools_for(Protocol::Rdp, &on, fwd).is_empty());
    assert!(tools_for(Protocol::Vnc, &on, fwd).is_empty());
    // The labels are the mockup's, and every tool maps to a host button and back.
    let labels: Vec<&str> = ToolKind::ORDER.iter().map(|t| t.label()).collect();
    assert_eq!(
        labels,
        [
            "Terminal", "Files", "Services", "Docker", "tmux", "Tunnels", "Metrics"
        ]
    );
    for t in ToolKind::ORDER {
        assert_eq!(ToolKind::of_action(t.action()), Some(t));
    }
    assert_eq!(ToolKind::of_action(HostAction::More), None);
}

#[test]
fn opening_a_page_closes_the_drawer_however_it_was_opened() {
    let mut d = drawer(true);
    assert!(d.on_page(), "it was open");
    assert!(!d.open);
    // Already closed: nothing changed, and it does not come back.
    assert!(!d.on_page());
    assert!(!d.open);
}

#[test]
fn escape_closes_the_drawer_once_nothing_in_it_needs_it() {
    // A menu, a selection or a search in the drawer goes first.
    let mut d = drawer(true);
    assert!(d.on_escape(true));
    assert!(d.open);
    assert!(d.on_escape(false));
    assert!(!d.open);
    // Closed: Escape is the terminal's.
    assert!(!d.on_escape(false));
}

/// A drawer that is not pinned.
fn drawer(open: bool) -> Drawer {
    Drawer {
        open,
        pinned: false,
    }
}

#[test]
fn a_pinned_drawer_closes_only_when_asked() {
    let mut d = drawer(true);
    d.toggle_pin();
    assert!(d.pinned && d.open);
    d.on_terminal_focus();
    assert!(d.open);
    assert!(!d.on_page(), "it did not close");
    assert!(d.open);
    d.on_rail(RailItem::Dashboard);
    assert!(d.open);
    assert!(d.on_escape(false));
    assert!(d.open);
    // Hosts and the shortcut close it and bring it back, still pinned.
    d.on_rail(RailItem::Hosts);
    assert!(!d.open && d.pinned);
    d.toggle();
    assert!(d.open && d.pinned);
    // Unpinned, it stays for now and closes by itself again.
    d.toggle_pin();
    assert!(d.open && !d.pinned);
    d.on_terminal_focus();
    assert!(!d.open);
}
