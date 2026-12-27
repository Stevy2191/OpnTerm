// SPDX-License-Identifier: GPL-3.0-or-later
//! What the server needs to connect to a host by itself, worked out from
//! the host's workspace (#131).

use opnterm_core::algorithms::{AlgorithmPolicy, SshAlgorithm};
use opnterm_core::forward::PortForward;
use opnterm_core::hub_target::{TargetUse, effective, target_for};
use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{KnownHostEntry, WorkspaceSnapshot};
use opnterm_core::secret::Secret;
use opnterm_proto::server_sessions as ss;

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Lab".into(),
        kind: WorkspaceKind::Server {
            url: "https://opnterm.example.test".into(),
        },
        defaults: HostSettings::default(),
    }
}

fn folder(w: &Workspace) -> Folder {
    Folder {
        id: FolderId::new(),
        workspace: w.id,
        parent: None,
        name: "Rack".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    }
}

fn host(w: &Workspace, name: &str, address: &str) -> Host {
    Host {
        id: HostId::new(),
        workspace: w.id,
        folder: None,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: address.into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn credential(w: &Workspace, kind: CredentialKind) -> Credential {
    Credential {
        id: CredentialId::new(),
        workspace: w.id,
        name: "ops login".into(),
        username: "ops".into(),
        domain: None,
        kind,
        notes: String::new(),
    }
}

fn password() -> CredentialKind {
    CredentialKind::VaultPassword {
        password: Secret::from("pw-made-up-1"),
    }
}

fn known(host: &str, port: u16, print: &str) -> KnownHostEntry {
    KnownHostEntry {
        host: host.into(),
        port,
        algorithm: "ssh-ed25519".into(),
        fingerprint_sha256: print.into(),
    }
}

/// One host that signs in with the password, alone in its workspace.
fn one(w: &Workspace) -> (Host, WorkspaceSnapshot) {
    let cred = credential(w, password());
    let mut h = host(w, "web", "192.0.2.10");
    h.settings.credential = CredentialChoice::Saved(cred.id);
    let snap = WorkspaceSnapshot {
        hosts: vec![h.clone()],
        credentials: vec![cred],
        ..Default::default()
    };
    (h, snap)
}

#[test]
fn folder_and_workspace_defaults_reach_the_target() {
    let mut w = ws();
    w.defaults.algorithms = Inheritable::Value(AlgorithmPolicy {
        legacy_enabled: false,
        enabled: [SshAlgorithm::Ed25519].into(),
    });
    let cred = credential(&w, password());
    let mut f = folder(&w);
    f.defaults.credential = CredentialChoice::Saved(cred.id);
    let mut h = host(&w, "web", " 192.0.2.10 ");
    h.folder = Some(f.id);
    let snap = WorkspaceSnapshot {
        folders: vec![f],
        hosts: vec![h.clone()],
        credentials: vec![cred],
        known_hosts: vec![
            known("192.0.2.10", 22, "SHA256:mine"),
            known("192.0.2.10", 2222, "SHA256:other-port"),
            known("192.0.2.99", 22, "SHA256:other-host"),
        ],
        ..Default::default()
    };
    let t = target_for(&h, &snap, &w, TargetUse::Session).unwrap();
    assert_eq!(t.username, "ops");
    assert_eq!(
        t.secret,
        ss::Secret::Password {
            password: "pw-made-up-1".to_string().into()
        }
    );
    assert_eq!(t.algorithms, ["Ed25519"]);
    assert_eq!((t.address.as_str(), t.port), ("192.0.2.10", 22));
    assert_eq!(t.protocol, ss::Protocol::Ssh);
    assert!(t.jump.is_none());
    // Only the keys trusted for this address and port.
    assert_eq!(t.known_hosts.len(), 1);
    assert_eq!(t.known_hosts[0].fingerprint_sha256, "SHA256:mine");
    assert_eq!(
        effective(&h, &snap, &w).algorithms.value.enabled.len(),
        1,
        "the settings the target is made from"
    );
}

#[test]
fn jump_hosts_nest_first_hop_innermost() {
    let w = ws();
    let cred = credential(&w, password());
    let mut first = host(&w, "edge", "192.0.2.10");
    let mut second = host(&w, "bastion", "192.0.2.11");
    let mut last = host(&w, "web", "192.0.2.12");
    second.settings.jump_host = Inheritable::Value(Some(first.id));
    last.settings.jump_host = Inheritable::Value(Some(second.id));
    for h in [&mut first, &mut second, &mut last] {
        h.settings.credential = CredentialChoice::Saved(cred.id);
    }
    let mut snap = WorkspaceSnapshot {
        hosts: vec![first, second, last.clone()],
        credentials: vec![cred],
        known_hosts: vec![known("192.0.2.11", 22, "SHA256:b")],
        ..Default::default()
    };
    let t = target_for(&last, &snap, &w, TargetUse::Session).unwrap();
    assert_eq!(t.address, "192.0.2.12");
    let j = t.jump.as_deref().unwrap();
    assert_eq!(j.address, "192.0.2.11");
    assert_eq!(j.known_hosts[0].fingerprint_sha256, "SHA256:b");
    let jj = j.jump.as_deref().unwrap();
    assert_eq!(jj.address, "192.0.2.10");
    assert!(jj.jump.is_none());

    // A deleted or unusable jump host stops it.
    snap.hosts[1].protocol = Protocol::Telnet;
    let why = target_for(&last, &snap, &w, TargetUse::Session).unwrap_err();
    assert!(why.contains("bastion is not an SSH host"), "{why}");
    snap.hosts.remove(1);
    let why = target_for(&last, &snap, &w, TargetUse::Unattended).unwrap_err();
    assert!(why.contains("was deleted"), "{why}");
}

#[test]
fn hosts_the_server_cant_run_say_why() {
    let w = ws();
    let (h, snap) = one(&w);
    let why = |h: &Host, snap: &WorkspaceSnapshot| {
        target_for(h, snap, &w, TargetUse::Session).expect_err("refused")
    };
    let with = |kind: CredentialKind| {
        let mut s = snap.clone();
        s.credentials[0].kind = kind;
        why(&h, &s)
    };
    let asks = "web has no saved login";
    assert!(with(CredentialKind::AskEveryTime).contains(asks));
    let mut lone = h.clone();
    lone.settings.credential = CredentialChoice::Inherit;
    assert!(why(&lone, &snap).contains(asks));
    let agent = CredentialKind::Agent {
        socket: None,
        key_hint: None,
    };
    assert!(with(agent).contains("SSH agent"));
    let empty = CredentialKind::VaultPassword {
        password: Secret::from(""),
    };
    assert!(with(empty).contains("has no password or key saved"));
    let mut gone = snap.clone();
    gone.credentials.clear();
    assert!(why(&h, &gone).contains("the saved credential of web is missing"));

    let mut proxied = h.clone();
    proxied.settings.proxy_command = Inheritable::Value(Some("nc %h %p".into()));
    assert!(why(&proxied, &snap).contains("web connects through a proxy command"));

    let mut desk = h.clone();
    desk.protocol = Protocol::Rdp;
    assert!(why(&desk, &snap).contains("which the server doesn\u{2019}t run"));

    // Port forwards run on this computer; the server's own tunnels are
    // what they turn into there.
    let mut fw = h.clone();
    fw.settings.forwards = vec![PortForward::local(8080, "127.0.0.1", 80)];
    assert!(why(&fw, &snap).contains("web has port forwards, which run on this computer"));
    assert!(target_for(&fw, &snap, &w, TargetUse::Unattended).is_ok());
    // One that is off doesn't count.
    fw.settings.forwards[0].enabled = false;
    assert!(target_for(&fw, &snap, &w, TargetUse::Session).is_ok());
}

#[test]
fn a_telnet_host_needs_no_login() {
    let w = ws();
    let mut h = host(&w, "switch", "192.0.2.20");
    h.protocol = Protocol::Telnet;
    let snap = WorkspaceSnapshot {
        hosts: vec![h.clone()],
        ..Default::default()
    };
    let t = target_for(&h, &snap, &w, TargetUse::Session).unwrap();
    assert_eq!((t.protocol, t.port), (ss::Protocol::Telnet, 23));
    assert_eq!((t.username.as_str(), t.secret), ("", ss::Secret::None));
}

fn snippet(w: &Workspace, name: &str, body: &str, hosts: Vec<HostId>) -> Snippet {
    Snippet {
        id: SnippetId::new(),
        workspace: w.id,
        name: name.into(),
        body: body.into(),
        profile: None,
        order_key: OrderKey::first(),
        hosts,
        save_output: false,
        folder: String::new(),
    }
}

/// What New scheduled snippet offers: the hosts the server can sign in to,
/// each with the snippets that need nobody.
#[test]
fn the_server_is_offered_only_what_it_can_run() {
    let w = ws();
    let (mut a, mut snap) = one(&w);
    a.name = "beta".into();
    let mut b = a.clone();
    (b.id, b.name) = (HostId::new(), "Alpha".into());
    let mut telnet = a.clone();
    (telnet.id, telnet.protocol) = (HostId::new(), Protocol::Telnet);
    // No login: nobody is there to type one.
    let mut asks = a.clone();
    (asks.id, asks.name) = (HostId::new(), "asks".into());
    asks.settings.credential = CredentialChoice::Inherit;
    snap.hosts = vec![a.clone(), b.clone(), telnet, asks];
    let (up, disk) = (
        snippet(&w, "Up", "uptime", vec![]),
        snippet(&w, "disk", "df -h", vec![b.id]),
    );
    let fill = snippet(&w, "Restart", "restart {service}", vec![]);
    snap.snippets = vec![
        up.clone(),
        disk.clone(),
        fill,
        snippet(&w, "No", " ", vec![]),
    ];
    let got = opnterm_core::server_work::places(&snap, &w, true);
    let seen: Vec<_> = got.iter().map(|p| (p.host, p.name.as_str())).collect();
    assert_eq!(seen, [(b.id, "Alpha"), (a.id, "beta")]);
    assert_eq!(
        got[0].snippets,
        [(disk.id, "disk".into()), (up.id, "Up".into())]
    );
    assert_eq!(got[1].snippets, [(up.id, "Up".into())]);
}

#[test]
fn a_powershell_host_carries_its_domain_link_and_certificate() {
    let w = ws();
    let (mut h, mut snap) = one(&w);
    h.protocol = Protocol::WinRm;
    snap.credentials[0].domain = Some("CORP".into());
    let mut cert = known("192.0.2.10", 5986, "ab12");
    cert.algorithm = "x509-sha256".into();
    snap.known_hosts = vec![cert, known("192.0.2.10", 22, "SHA256:ssh")];
    let t = target_for(&h, &snap, &w, TargetUse::Session).unwrap();
    assert_eq!((t.protocol, t.port), (ss::Protocol::WinRm, 5986));
    assert_eq!(
        (t.username.as_str(), t.domain.as_deref()),
        ("ops", Some("CORP"))
    );
    assert_eq!(
        t.secret,
        ss::Secret::Password {
            password: "pw-made-up-1".to_string().into()
        }
    );
    assert!(!t.winrm_http);
    assert_eq!(t.known_hosts.len(), 1);
    assert_eq!(t.known_hosts[0].algorithm, "x509-sha256");

    h.settings.winrm = WinRmLink::Http;
    let t = target_for(&h, &snap, &w, TargetUse::Session).unwrap();
    assert_eq!((t.port, t.winrm_http), (5985, true));
}

#[test]
fn a_powershell_host_needs_a_saved_password() {
    let w = ws();
    let (mut h, mut snap) = one(&w);
    h.protocol = Protocol::WinRm;
    for kind in [
        CredentialKind::VaultKey {
            private_key: Secret::from("made up"),
            passphrase: None,
        },
        CredentialKind::Agent {
            socket: None,
            key_hint: None,
        },
        CredentialKind::AskEveryTime,
    ] {
        snap.credentials[0].kind = kind;
        let e = target_for(&h, &snap, &w, TargetUse::Session).unwrap_err();
        assert!(e.contains("web"), "{e}");
    }
}

#[test]
fn a_powershell_host_is_no_jump_host() {
    let w = ws();
    let (h, mut snap) = one(&w);
    let mut win = host(&w, "win-01", "192.0.2.20");
    win.protocol = Protocol::WinRm;
    win.settings.credential = h.settings.credential.clone();
    let mut h = h;
    h.settings.jump_host = Inheritable::Value(Some(win.id));
    snap.hosts = vec![h.clone(), win];
    let e = target_for(&h, &snap, &w, TargetUse::Session).unwrap_err();
    assert!(e.contains("win-01"), "{e}");
}
