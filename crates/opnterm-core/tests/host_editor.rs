// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::host_editor::*;
use opnterm_core::ids::{CredentialId, WorkspaceId};
use opnterm_core::inherit::{InheritField, Source, folder_chain, resolve};
use opnterm_core::model::{Credential, CredentialChoice, CredentialKind, Folder, Host, Workspace};

const ALL_FIELDS: [InheritField; 29] = [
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
    InheritField::ConfigSave,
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
            | InheritField::ConfigSave
            | InheritField::SuAutofill
            | InheritField::StatusCheckSecs
            | InheritField::MainMount
            | InheritField::ContainerAlerts
            | InheritField::JobAlerts
            | InheritField::SerialLine => {}
        }
        let n = rows().iter().filter(|r| r.field == Some(f)).count();
        // Where a connection starts is not a setting any more: a server
        // workspace's hosts go through the server, the others do not.
        let want = usize::from(f != InheritField::Route);
        assert_eq!(n, want, "{f:?} is on {n} rows");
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
fn the_basics_come_first_and_are_few() {
    let l: Vec<_> = Section::ALL.iter().map(|s| s.label()).collect();
    assert_eq!(
        l,
        [
            "Basics",
            "Look & features",
            "Terminal",
            "Connection",
            "Forwarding",
            "Monitoring",
            "Security"
        ]
    );
    let basics: Vec<_> = section_rows(Section::Basics).map(|r| r.id).collect();
    assert_eq!(
        basics,
        [
            RowId::Protocol,
            RowId::NameFolder,
            RowId::Address,
            RowId::SignInAs,
            RowId::SudoPassword,
            RowId::JumpHosts,
            RowId::WinRmLink,
            RowId::SerialDevice,
            RowId::SerialLine,
            RowId::SerialAutoOpen,
        ]
    );
}

#[test]
fn no_setting_is_shown_twice() {
    for (i, a) in rows().iter().enumerate() {
        for b in &rows()[i + 1..] {
            assert_ne!(a.label, b.label);
        }
    }
}

#[test]
fn a_folder_shows_the_hosts_rows_in_the_hosts_order() {
    let ids = |t: Target| -> Vec<RowId> {
        rows()
            .iter()
            .map(|r| r.id)
            .filter(|r| applies(t, *r))
            .collect()
    };
    assert_eq!(ids(Target::Host).len(), rows().len());
    // Everything a folder can pass down, plus its own name and look.
    for r in rows().iter().filter(|r| r.field.is_some()) {
        for t in [Target::Folder, Target::Defaults, Target::Many] {
            assert!(applies(t, r.id), "{:?} is missing for {t:?}", r.id);
        }
    }
    for id in [RowId::NameFolder, RowId::ColourIcon, RowId::SudoPassword] {
        assert!(ids(Target::Folder).contains(&id), "{id:?}");
    }
    for id in [
        RowId::Address,
        RowId::Protocol,
        RowId::HostKey,
        RowId::Notes,
    ] {
        assert!(!ids(Target::Folder).contains(&id), "{id:?}");
        assert!(!ids(Target::Many).contains(&id), "{id:?}");
    }
    // Several hosts keep their own names, and can get a tag together.
    assert!(!ids(Target::Many).contains(&RowId::NameFolder));
    assert!(ids(Target::Many).contains(&RowId::Tags));
    assert_eq!(sections(Target::Host), Section::ALL.to_vec());
}

#[test]
fn a_value_says_whose_it_is() {
    assert_eq!(Target::Host.own_text(), "Set on this host");
    assert_eq!(Target::Folder.own_text(), "Set on this folder");
    let (_, folders, _) = fixture();
    assert_eq!(
        back_text(&Source::Folder(folders[0].id)),
        "Use the folder\u{2019}s"
    );
    assert_eq!(back_text(&Source::Workspace), "Use Host defaults");
    assert_eq!(back_text(&Source::App), "Use the app default");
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
    assert_eq!(
        from_text(&Source::Folder(f.id), &folders),
        "From folder Linux"
    );
    assert_eq!(
        from_text(&Source::Workspace, &folders),
        "From Host defaults"
    );
    assert_eq!(from_text(&Source::App, &folders), "App default");
    assert_eq!(from_text(&Source::Host, &folders), "Set on this host");
    assert_eq!(
        from_text(
            &Source::Folder(opnterm_core::ids::FolderId::new()),
            &folders
        ),
        "From its folder"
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
            "Keepalive 30 s",
            "No forwards · agent forwarding off",
            "Metrics on · ignores /boot",
            "Old encryption off",
        ]
    );
}

#[test]
fn nothing_asks_where_a_host_runs() {
    for r in rows() {
        let t = format!("{} {}", r.label, r.help).to_lowercase();
        for no in [
            "server session",
            "connect from",
            "runs on the server",
            "admin",
        ] {
            assert!(!t.contains(no), "{:?} says {no}", r.id);
        }
    }
}

#[test]
fn a_telnet_switch_can_have_its_enable_password() {
    // Save config on a switch uses the sudo password as its enable password.
    assert!(!opnterm_core::host_editor::ssh_only(RowId::SudoPassword));
    assert!(row(RowId::SudoPassword).help.contains("enable password"));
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
        sections_for(Target::Host, Protocol::Serial),
        [Section::Basics, Section::Look, Section::Terminal]
    );
    assert_eq!(sections_for(Target::Host, Protocol::Ssh), Section::ALL);
    assert!(!row_applies(RowId::Keepalive, Protocol::Telnet));
    // A folder passes the line down, but no port.
    for t in [Target::Folder, Target::Defaults, Target::Many] {
        assert!(shows(t, Protocol::Ssh, RowId::SerialLine), "{t:?}");
        assert!(!shows(t, Protocol::Ssh, RowId::SerialDevice), "{t:?}");
    }
}

#[test]
fn a_powershell_host_has_a_connection_and_nothing_of_ssh() {
    use opnterm_core::model::Protocol;
    let shown = |id| row_applies(id, Protocol::WinRm);
    for id in [
        RowId::WinRmLink,
        RowId::Address,
        RowId::SignInAs,
        RowId::JumpHosts,
        RowId::Network,
        RowId::StatusChecks,
        RowId::StartupSnippet,
        RowId::HostKey,
    ] {
        assert!(shown(id), "{id:?}");
    }
    for id in [
        RowId::SudoPassword,
        RowId::ProxyCommand,
        RowId::PortForwards,
        RowId::Tmux,
        RowId::AgentForwarding,
        RowId::LegacyAlgorithms,
        RowId::Metrics,
        RowId::SerialLine,
    ] {
        assert!(!shown(id), "{id:?}");
    }
    for p in [Protocol::Ssh, Protocol::Telnet, Protocol::Serial] {
        assert!(!row_applies(RowId::WinRmLink, p));
    }
    assert!(!applies(Target::Folder, RowId::WinRmLink));
    assert!(!applies(Target::Many, RowId::WinRmLink));
    assert_eq!(row(RowId::WinRmLink).section, Section::Basics);
    assert!(sections_for(Target::Host, Protocol::Unknown).is_empty());
}

#[test]
fn a_powershell_host_signs_in_with_a_password() {
    use opnterm_core::forms::{FieldError, HostForm};
    use opnterm_core::model::{Protocol, WinRmLink};
    let mut f = HostForm::new_in(None);
    f.name = "win-01".into();
    f.address = "win-01".into();
    f.set_protocol(Protocol::WinRm);
    assert_eq!(f.port, "5986");
    f.set_winrm_link(WinRmLink::Http);
    assert_eq!(
        (f.port.as_str(), f.settings.winrm),
        ("5985", WinRmLink::Http)
    );
    assert!(f.validate().is_empty());
    // A saved host's port follows too.
    let saved = f.to_host(None, WorkspaceId::new()).unwrap();
    let mut again = HostForm::from_host(&saved);
    again.set_winrm_link(WinRmLink::Https);
    assert_eq!(again.port, "5986");
    // A port that was typed stays.
    f.port = "8080".into();
    f.port_touched = true;
    f.set_winrm_link(WinRmLink::Https);
    assert_eq!(f.port, "8080");

    let agent = Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: WorkspaceId::new(),
        name: "agent".into(),
        username: "admin".into(),
        domain: None,
        kind: CredentialKind::Agent {
            socket: None,
            key_hint: None,
        },
    };
    f.settings.credential = CredentialChoice::Saved(agent.id);
    let saved = [agent.clone()];
    assert_eq!(f.sign_in_error(&saved), Some(FieldError::PasswordNeeded));
    f.settings.credential = CredentialChoice::Own(Box::new(agent));
    assert_eq!(f.validate(), [FieldError::PasswordNeeded]);
    assert_eq!(
        FieldError::PasswordNeeded.message(),
        "PowerShell hosts sign in with a password."
    );
    f.set_protocol(Protocol::Ssh);
    assert!(f.validate().is_empty());
    f.set_protocol(Protocol::Unknown);
    assert_eq!(f.validate(), [FieldError::ProtocolNotAvailable]);
}
