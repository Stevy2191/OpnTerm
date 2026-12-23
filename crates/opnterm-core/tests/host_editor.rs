// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::host_editor::*;
use opnterm_core::inherit::{InheritField, Source, folder_chain, resolve};
use opnterm_core::model::{Folder, Host, Workspace};

const ALL_FIELDS: [InheritField; 28] = [
    InheritField::Credential,
    InheritField::DeviceProfile,
    InheritField::Route,
    InheritField::Algorithms,
    InheritField::Keepalive,
    InheritField::Scrollback,
    InheritField::FontSize,
    InheritField::LogSession,
    InheritField::Tmux,
    InheritField::SudoAutofill,
    InheritField::Metrics,
    InheritField::JumpHost,
    InheritField::ProxyCommand,
    InheritField::Network,
    InheritField::IgnoreMounts,
    InheritField::KeepaliveMaxMisses,
    InheritField::AgentForwarding,
    InheritField::UseAgent,
    InheritField::CommandHistory,
    InheritField::OnDrop,
    InheritField::OnExit,
    InheritField::StartupSnippet,
    InheritField::SuAutofill,
    InheritField::StatusCheckSecs,
    InheritField::MainMount,
    InheritField::ContainerAlerts,
    InheritField::JobAlerts,
    InheritField::SerialLine,
];

fn fixture() -> (Workspace, Vec<Folder>, Host) {
    let fx: serde_json::Value = serde_json::from_str(include_str!("fixtures/parity.json")).unwrap();
    let i = &fx["input"];
    (
        serde_json::from_value(i["workspace"].clone()).unwrap(),
        serde_json::from_value(i["folders"].clone()).unwrap(),
        serde_json::from_value(i["host"].clone()).unwrap(),
    )
}

#[test]
fn every_inherit_field_has_a_row() {
    // A new InheritField variant breaks this match, so the list above
    // and the rows are updated together.
    for f in ALL_FIELDS {
        match f {
            InheritField::Credential
            | InheritField::DeviceProfile
            | InheritField::Route
            | InheritField::Algorithms
            | InheritField::Keepalive
            | InheritField::Scrollback
            | InheritField::FontSize
            | InheritField::LogSession
            | InheritField::Tmux
            | InheritField::SudoAutofill
            | InheritField::Metrics
            | InheritField::JumpHost
            | InheritField::ProxyCommand
            | InheritField::Network
            | InheritField::IgnoreMounts
            | InheritField::KeepaliveMaxMisses
            | InheritField::AgentForwarding
            | InheritField::UseAgent
            | InheritField::CommandHistory
            | InheritField::OnDrop
            | InheritField::OnExit
            | InheritField::StartupSnippet
            | InheritField::SuAutofill
            | InheritField::StatusCheckSecs
            | InheritField::MainMount
            | InheritField::ContainerAlerts
            | InheritField::JobAlerts
            | InheritField::SerialLine => {}
        }
        let n = rows().iter().filter(|r| r.field == Some(f)).count();
        assert_eq!(n, 1, "{f:?} is on {n} rows");
    }
}

#[test]
fn rows_are_unique_and_grouped_in_section_order() {
    let r = rows();
    for (i, a) in r.iter().enumerate() {
        assert!(r[i + 1..].iter().all(|b| b.id != a.id), "{:?} twice", a.id);
        assert!(!a.label.is_empty());
    }
    let order: Vec<Section> = r.iter().map(|r| r.section).collect();
    let mut sorted = order.clone();
    sorted.sort_by_key(|s| Section::ALL.iter().position(|x| x == s));
    assert_eq!(order, sorted);
    for s in Section::ALL {
        assert!(section_rows(s).count() > 0, "{s:?} is empty");
    }
}

#[test]
fn section_labels() {
    let l: Vec<_> = Section::ALL.iter().map(|s| s.label()).collect();
    assert_eq!(
        l,
        [
            "Connection",
            "Look & features",
            "Terminal",
            "Monitoring",
            "Forwarding",
            "Routing",
            "Security"
        ]
    );
}

#[test]
fn search_matches_label_and_help() {
    let hits = search("keep");
    for id in [RowId::Keepalive, RowId::KeepaliveMaxMisses, RowId::OnExit] {
        assert!(hits.contains(&id), "{id:?}");
    }
    assert_eq!(search("KEEP"), hits);
    assert_eq!(search("Keep the tab"), vec![RowId::OnExit]);
    assert!(search("zzz").is_empty());
    assert_eq!(search("").len(), rows().len());
    assert_eq!(search("  ").len(), rows().len());
}

#[test]
fn from_text_names_the_folder() {
    let (_, folders, _) = fixture();
    let f = &folders[0];
    assert_eq!(from_text(&Source::Folder(f.id), &folders), "from Linux");
    assert_eq!(
        from_text(&Source::Workspace, &folders),
        "from Host defaults"
    );
    assert_eq!(from_text(&Source::App, &folders), "from app default");
    assert_eq!(from_text(&Source::Host, &folders), "set on this host");
    assert_eq!(
        from_text(
            &Source::Folder(opnterm_core::ids::FolderId::new()),
            &folders
        ),
        "from folder"
    );
}

#[test]
fn summaries_for_fixture() {
    let (ws, folders, host) = fixture();
    let chain = folder_chain(&folders, host.folder);
    let eff = resolve(&host, &chain, &ws, &[]);
    let got: Vec<String> = Section::ALL
        .iter()
        .map(|s| section_summary(*s, &host, &eff))
        .collect();
    assert_eq!(
        got,
        [
            "SSH · h · asks each time",
            "No tags",
            "10000 lines · reconnects on its own · tmux off",
            "Metrics on · ignores /boot",
            "No forwards · agent forwarding off",
            "Direct",
            "Legacy algorithms off",
        ]
    );
}

#[test]
fn nothing_offers_server_sessions_per_host() {
    // The rows are named by their ids' debug text here: an id has no text
    // of its own.
    for r in rows() {
        assert_ne!(format!("{:?}", r.id), "ServerSessions");
        assert_ne!(r.label, "Server sessions");
    }
    assert!(
        rows()
            .iter()
            .any(|r| r.field == Some(InheritField::Route) && r.label == "Connect from")
    );
}

#[test]
fn a_serial_host_has_a_device_and_a_line_and_nothing_of_a_network() {
    use opnterm_core::model::Protocol;
    let serial = |id| row_applies(id, Protocol::Serial);
    for id in [
        RowId::SerialDevice,
        RowId::SerialLine,
        RowId::SerialAutoOpen,
    ] {
        assert!(
            serial(id) && !row_applies(id, Protocol::Ssh) && !row_applies(id, Protocol::Telnet)
        );
    }
    for id in [
        RowId::Address,
        RowId::SignInAs,
        RowId::Tmux,
        RowId::Metrics,
        RowId::HostKey,
    ] {
        assert!(!serial(id) && row_applies(id, Protocol::Ssh), "{id:?}");
    }
    assert_eq!(
        sections_for(Protocol::Serial),
        [Section::Connection, Section::Look, Section::Terminal]
    );
    assert_eq!(sections_for(Protocol::Ssh), Section::ALL);
    assert!(!row_applies(RowId::Keepalive, Protocol::Telnet));
}
