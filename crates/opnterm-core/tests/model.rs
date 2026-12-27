// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::algorithms::{AlgorithmPolicy, SshAlgorithm};
use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::secret::Secret;

#[test]
fn protocol_default_ports() {
    assert_eq!(Protocol::Ssh.default_port(), Some(22));
    assert_eq!(Protocol::Telnet.default_port(), Some(23));
    assert_eq!(Protocol::Serial.default_port(), None);
    assert_eq!(Protocol::Rdp.default_port(), Some(3389));
    assert_eq!(Protocol::Vnc.default_port(), Some(5900));
    assert!(Protocol::Ssh.available_in_this_release());
    assert!(Protocol::Telnet.available_in_this_release());
    assert!(Protocol::Serial.available_in_this_release());
    assert!(!Protocol::Rdp.available_in_this_release());
}

#[test]
fn secret_debug_redacts() {
    let s = format!("{:?}", Secret::from("hunter2"));
    assert!(!s.contains("hunter2"));
    assert_eq!(s, "Secret(***)");
    assert_eq!(Secret::from("hunter2").expose(), "hunter2");
}

#[test]
fn host_settings_roundtrip_json() {
    let mut s = HostSettings::app_defaults();
    s.credential = CredentialChoice::Own(Box::new(Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: WorkspaceId::new(),
        name: "k".into(),
        username: "root".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: Secret::from("pw"),
        },
    }));
    s.scrollback = Inheritable::Inherit;
    let json = serde_json::to_string(&s).unwrap();
    let back: HostSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(s, back);
    let d = HostSettings::default();
    let back: HostSettings = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
    assert_eq!(d, back);
}

#[test]
fn effective_port_falls_back_to_default() {
    let mut h = Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder: None,
        name: "h".into(),
        protocol: Protocol::Ssh,
        address: "example.com".into(),
        port: None,
        order_key: OrderKey("a".into()),
        settings: HostSettings::default(),
    };
    assert_eq!(h.effective_port(), Some(22));
    h.port = Some(2222);
    assert_eq!(h.effective_port(), Some(2222));
    h.protocol = Protocol::Serial;
    h.port = None;
    assert_eq!(h.effective_port(), None);
}

#[test]
fn policy_without_legacy_excludes_legacy_algs() {
    let p = AlgorithmPolicy::modern();
    assert!(!p.legacy_enabled);
    let eff = p.effective();
    assert!(!eff.is_empty());
    assert!(eff.iter().all(|a| !a.is_legacy()));
    assert!(eff.contains(&SshAlgorithm::Ed25519));

    let mut all = AlgorithmPolicy::with_legacy();
    assert!(all.effective().contains(&SshAlgorithm::SshDss));
    all.legacy_enabled = false;
    assert!(all.effective().iter().all(|a| !a.is_legacy()));
}

#[test]
fn a_powershell_host_has_the_port_of_its_connection() {
    assert_eq!(Protocol::WinRm.default_port(), Some(5986));
    assert_eq!(Protocol::WinRm.label(), "PowerShell");
    assert!(Protocol::WinRm.available_in_this_release());
    assert_eq!(Protocol::Unknown.default_port(), None);
    assert!(!Protocol::Unknown.available_in_this_release());
    let mut h = Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder: None,
        name: "win-01".into(),
        protocol: Protocol::WinRm,
        address: "win-01".into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    };
    assert_eq!(h.effective_port(), Some(5986));
    h.settings.winrm = WinRmLink::Http;
    assert_eq!(h.effective_port(), Some(5985));
    h.port = Some(443);
    assert_eq!(h.effective_port(), Some(443));
    let json = serde_json::to_value(&h).unwrap();
    assert_eq!(serde_json::from_value::<Host>(json.clone()).unwrap(), h);
    // Records from before have no such setting.
    let mut old = json;
    old["settings"].as_object_mut().unwrap().remove("winrm");
    let old: Host = serde_json::from_value(old).unwrap();
    assert_eq!(old.settings.winrm, WinRmLink::Https);
}
