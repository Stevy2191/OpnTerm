// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::export::*;
use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{KnownHostEntry, WorkspaceRepo, WorkspaceSnapshot};
use opnterm_core::secret::Secret;
use opnterm_core::store::Store;
use opnterm_vault::{KdfParams, UnlockedVault, create_vault};
use std::path::PathBuf;
use uuid::Uuid;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};
const PASS: &str = "correct horse battery";

fn n(i: u128) -> Uuid {
    Uuid::from_u128(i)
}

fn cred(ws: WorkspaceId, id: u128, secret: &str) -> Credential {
    Credential {
        notes: String::new(),
        id: CredentialId(n(id)),
        workspace: ws,
        name: format!("cred{id}"),
        username: "admin".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: Secret::from(secret),
        },
    }
}

fn folder(ws: WorkspaceId, id: u128, parent: Option<u128>, name: &str) -> Folder {
    Folder {
        id: FolderId(n(id)),
        workspace: ws,
        parent: parent.map(|p| FolderId(n(p))),
        name: name.into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    }
}

fn host(ws: WorkspaceId, id: u128, folder: Option<u128>, name: &str, addr: &str) -> Host {
    Host {
        id: HostId(n(id)),
        workspace: ws,
        folder: folder.map(|p| FolderId(n(p))),
        name: name.into(),
        protocol: Protocol::Ssh,
        address: addr.into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

/// root: folder 1 { folder 2 { host 12 (saved cred 20) }, host 11 }, host 10 (own cred)
fn sample(ws: WorkspaceId, secret: &str) -> WorkspaceSnapshot {
    let mut h12 = host(ws, 12, Some(2), "deep", "10.0.0.12");
    h12.settings.credential = CredentialChoice::Saved(CredentialId(n(20)));
    let mut h10 = host(ws, 10, None, "top", "10.0.0.10");
    h10.settings.credential = CredentialChoice::Own(Box::new(cred(ws, 21, secret)));
    WorkspaceSnapshot {
        networks: Vec::new(),
        snippets: Vec::new(),
        scripts: Vec::new(),
        destinations: Vec::new(),
        folders: vec![folder(ws, 1, None, "F1"), folder(ws, 2, Some(1), "F2")],
        hosts: vec![h10, host(ws, 11, Some(1), "mid", "10.0.0.11"), h12],
        credentials: vec![cred(ws, 20, secret)],
        known_hosts: vec![KnownHostEntry {
            host: "10.0.0.12".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "abc".into(),
        }],
    }
}

fn plain() -> ExportOptions {
    ExportOptions::default()
}

fn with_pass(p: &str, secrets: bool) -> ExportOptions {
    ExportOptions {
        include_secrets: secrets,
        passphrase: Some(Secret::from(p)),
    }
}

struct Env {
    store: Store,
    vault: UnlockedVault,
    ws: WorkspaceId,
}

fn env() -> Env {
    let store = Store::open_in_memory().unwrap();
    let (vault, header, _) = create_vault(PASS, KDF).unwrap();
    let ws = Workspace {
        id: WorkspaceId::new(),
        name: "W".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    };
    store.create_workspace(&ws, &header).unwrap();
    Env {
        store,
        vault,
        ws: ws.id,
    }
}

impl Env {
    fn repo(&self) -> WorkspaceRepo<'_> {
        WorkspaceRepo {
            store: &self.store,
            vault: &self.vault,
            workspace: self.ws,
        }
    }
}

fn ws0() -> WorkspaceId {
    WorkspaceId(n(999))
}

#[test]
fn export_without_secrets_strips_secret_fields() {
    let snap = sample(ws0(), "hunter2");
    let bytes = export(&snap, &Selection::default(), &plain()).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("hunter2"));
    let b = read_export(&bytes, None).unwrap();
    match &b.credentials[0].kind {
        CredentialKind::VaultPassword { password } => assert_eq!(password.expose(), ""),
        _ => panic!(),
    }
    let own = b.hosts.iter().find(|h| h.id == HostId(n(10))).unwrap();
    let CredentialChoice::Own(c) = &own.settings.credential else {
        panic!()
    };
    assert!(
        matches!(&c.kind, CredentialKind::VaultPassword { password } if password.expose().is_empty())
    );
    assert!(b.needs_secret.contains(&CredentialId(n(20))));
    assert!(b.needs_secret.contains(&CredentialId(n(21))));
    assert_eq!(b.needs_secret.len(), 2);
}

#[test]
fn export_with_secrets_requires_passphrase() {
    let snap = sample(ws0(), "hunter2");
    let o = ExportOptions {
        include_secrets: true,
        passphrase: None,
    };
    assert_eq!(
        export(&snap, &Selection::default(), &o),
        Err(ExportError::PassphraseRequired)
    );
    assert_eq!(
        export(&snap, &Selection::default(), &with_pass("short", true)),
        Err(ExportError::PassphraseTooShort)
    );
    // 12 chars is enough, counted as characters not bytes.
    assert!(
        export(
            &snap,
            &Selection::default(),
            &with_pass("ééééééééééée", true)
        )
        .is_ok()
    );
}

#[test]
fn encrypted_export_roundtrip() {
    let snap = sample(ws0(), "hunter2");
    let bytes = export(&snap, &Selection::default(), &with_pass(PASS, true)).unwrap();
    assert_eq!(bytes[10] & 1, 1);
    assert!(!String::from_utf8_lossy(&bytes).contains("hunter2"));
    assert_eq!(
        read_export(&bytes, None),
        Err(ExportError::PassphraseRequired)
    );
    let b = read_export(&bytes, Some(PASS)).unwrap();
    assert_eq!(b.credentials, snap.credentials);
    assert_eq!(b.hosts.len(), 3);
    assert!(b.needs_secret.is_empty());
}

#[test]
fn wrong_passphrase() {
    let snap = sample(ws0(), "x");
    let bytes = export(&snap, &Selection::default(), &with_pass(PASS, true)).unwrap();
    assert_eq!(
        read_export(&bytes, Some("not the passphrase")),
        Err(ExportError::WrongPassphrase)
    );
}

#[test]
fn newer_format_refused() {
    let snap = sample(ws0(), "x");
    let mut bytes = export(&snap, &Selection::default(), &plain()).unwrap();
    bytes[8..10].copy_from_slice(&3u16.to_be_bytes());
    assert_eq!(
        read_export(&bytes, None),
        Err(ExportError::NewerFormat {
            found: 3,
            supported: 2
        })
    );
}

#[test]
fn garbage_is_not_opnterm() {
    assert_eq!(read_export(b"", None), Err(ExportError::NotAnOpntermFile));
    assert_eq!(
        read_export(b"hello world, definitely not it", None),
        Err(ExportError::NotAnOpntermFile)
    );
    assert_eq!(
        read_export(b"OPNTERM\0", None),
        Err(ExportError::NotAnOpntermFile)
    );
}

#[test]
fn selection_includes_descendants() {
    let snap = sample(ws0(), "x");
    let sel = Selection {
        folders: vec![FolderId(n(1))],
        hosts: vec![],
    };
    let b = read_export(&export(&snap, &sel, &plain()).unwrap(), None).unwrap();
    assert_eq!(b.folders.len(), 2);
    let mut ids: Vec<_> = b.hosts.iter().map(|h| h.id.0).collect();
    ids.sort();
    assert_eq!(ids, vec![n(11), n(12)]);
    assert_eq!(b.credentials.len(), 1);
    assert_eq!(b.known_hosts.len(), 1);

    // A lone host is detached from its (unselected) folder.
    let sel = Selection {
        folders: vec![],
        hosts: vec![HostId(n(11))],
    };
    let b = read_export(&export(&snap, &sel, &plain()).unwrap(), None).unwrap();
    assert!(b.folders.is_empty());
    assert_eq!(b.hosts.len(), 1);
    assert_eq!(b.hosts[0].folder, None);
    assert!(b.credentials.is_empty());
    assert!(b.known_hosts.is_empty());
}

fn bundle_with_conflict(ws: WorkspaceId) -> ExportBundle {
    // incoming: "SW01"/addr A (conflicts with existing "sw01"/A), "sw02"/B (same name, other address)
    let mut a = host(ws, 1, None, "SW01", "10.1.1.1");
    a.port = Some(2222);
    ExportBundle {
        networks: Vec::new(),
        snippets: Vec::new(),
        scripts: Vec::new(),
        format: 1,
        app_version: "t".into(),
        folders: vec![],
        hosts: vec![a, host(ws, 2, None, "sw02", "10.9.9.9")],
        credentials: vec![],
        known_hosts: vec![],
        needs_secret: vec![],
    }
}

#[test]
fn import_conflicts_skip_replace_keepboth() {
    for policy in [
        ConflictPolicy::Skip,
        ConflictPolicy::Replace,
        ConflictPolicy::KeepBoth,
    ] {
        let e = env();
        let repo = e.repo();
        let existing = host(e.ws, 100, None, "sw01", "10.1.1.1");
        repo.save_host(&existing).unwrap();
        repo.save_host(&host(e.ws, 101, None, "sw02", "10.2.2.2"))
            .unwrap();
        let p = apply_import(bundle_with_conflict(ws0()), &repo, None, policy, false).unwrap();
        assert_eq!(p.conflicts.len(), 1);
        assert_eq!(p.conflicts[0].1, existing.id);
        let hosts = repo.hosts().unwrap();
        let mut names: Vec<_> = hosts.iter().map(|h| h.name.clone()).collect();
        names.sort();
        match policy {
            ConflictPolicy::Skip => {
                assert_eq!(names, vec!["sw01", "sw02", "sw02"]);
                assert_eq!(
                    hosts.iter().find(|h| h.id == existing.id).unwrap().port,
                    None
                );
            }
            ConflictPolicy::Replace => {
                assert_eq!(names, vec!["SW01", "sw02", "sw02"]);
                let r = hosts.iter().find(|h| h.id == existing.id).unwrap();
                assert_eq!(r.name, "SW01");
                assert_eq!(r.port, Some(2222));
                assert_eq!(r.order_key, existing.order_key);
            }
            ConflictPolicy::KeepBoth => {
                assert_eq!(names, vec!["SW01 (imported)", "sw01", "sw02", "sw02"]);
            }
        }
    }
}

#[test]
fn import_remaps_ids_and_workspace() {
    let e = env();
    let repo = e.repo();
    let target = folder(e.ws, 500, None, "Target");
    repo.save_folder(&target).unwrap();
    let mut existing = host(e.ws, 501, Some(500), "old", "1.1.1.1");
    existing.order_key = OrderKey::between(Some(&OrderKey::first()), None);
    repo.save_host(&existing).unwrap();

    let src = sample(ws0(), "pw");
    let bundle = read_export(
        &export(&src, &Selection::default(), &with_pass(PASS, true)).unwrap(),
        Some(PASS),
    )
    .unwrap();
    let p = apply_import(bundle, &repo, Some(target.id), ConflictPolicy::Skip, true).unwrap();
    assert_eq!((p.folders, p.hosts, p.credentials), (2, 3, 1));

    let snap = repo.snapshot().unwrap();
    let old_ids: Vec<Uuid> = [1, 2, 10, 11, 12, 20, 21].into_iter().map(n).collect();
    assert!(snap.folders.iter().all(|f| f.workspace == e.ws));
    assert!(snap.hosts.iter().all(|h| h.workspace == e.ws));
    assert!(snap.credentials.iter().all(|c| c.workspace == e.ws));
    assert!(snap.folders.iter().all(|f| !old_ids.contains(&f.id.0)));
    assert!(snap.hosts.iter().all(|h| !old_ids.contains(&h.id.0)));
    assert!(snap.credentials.iter().all(|c| !old_ids.contains(&c.id.0)));
    assert_eq!(snap.folders.len(), 3);
    assert_eq!(snap.hosts.len(), 4);

    let f1 = snap.folders.iter().find(|f| f.name == "F1").unwrap();
    let f2 = snap.folders.iter().find(|f| f.name == "F2").unwrap();
    assert_eq!(f1.parent, Some(target.id));
    assert_eq!(f2.parent, Some(f1.id));
    let deep = snap.hosts.iter().find(|h| h.name == "deep").unwrap();
    assert_eq!(deep.folder, Some(f2.id));
    assert_eq!(snap.credentials.len(), 1);
    assert_eq!(
        deep.settings.credential,
        CredentialChoice::Saved(snap.credentials[0].id)
    );
    let top = snap.hosts.iter().find(|h| h.name == "top").unwrap();
    assert_eq!(top.folder, Some(target.id));
    assert!(top.order_key > existing.order_key);
    let CredentialChoice::Own(c) = &top.settings.credential else {
        panic!()
    };
    assert_eq!(c.workspace, e.ws);
    assert_ne!(c.id.0, n(21));
    assert_eq!(snap.known_hosts_len(), 1);
}

trait KnownLen {
    fn known_hosts_len(&self) -> usize;
}
impl KnownLen for WorkspaceSnapshot {
    fn known_hosts_len(&self) -> usize {
        self.known_hosts.len()
    }
}

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/export-v1-plain.opnterm")
}

#[test]
fn v1_fixture_still_imports() {
    let path = fixture_path();
    if !path.exists() {
        let snap = sample(WorkspaceId(n(999)), "unused");
        let bytes = export(&snap, &Selection::default(), &plain()).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
    }
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..8], b"OPNTERM\0");
    assert_eq!(&bytes[8..10], &[0, 1]);
    let bundle = read_export(&bytes, None).unwrap();
    assert_eq!(bundle.format, 1);
    assert_eq!((bundle.folders.len(), bundle.hosts.len()), (2, 3));
    let e = env();
    let p = apply_import(bundle, &e.repo(), None, ConflictPolicy::Skip, false).unwrap();
    assert_eq!(p.hosts, 3);
    assert_eq!(p.needs_secret, 2);
    assert_eq!(e.repo().hosts().unwrap().len(), 3);
}

#[test]
fn import_never_overwrites_pinned_host_key() {
    let e = env();
    let repo = e.repo();
    let pin = KnownHostEntry {
        host: "10.0.0.12".into(),
        port: 22,
        algorithm: "ssh-ed25519".into(),
        fingerprint_sha256: "GOOD".into(),
    };
    repo.save_known_host(&pin).unwrap();
    let mut bundle = bundle_with_conflict(ws0());
    bundle.known_hosts = vec![
        KnownHostEntry {
            fingerprint_sha256: "EVIL".into(),
            host: "10.0.0.12".to_uppercase(),
            ..pin.clone()
        },
        KnownHostEntry {
            host: "10.0.0.99".into(),
            ..pin.clone()
        },
    ];
    let preview = preview_import(&bundle, &repo.snapshot().unwrap());
    assert_eq!(preview.known_host_mismatches_skipped, 1);
    assert_eq!(preview.new_host_keys, 1);
    let p = apply_import(bundle, &repo, None, ConflictPolicy::Skip, true).unwrap();
    assert_eq!(p.known_host_mismatches_skipped, 1);
    let known = repo.known_hosts().unwrap();
    assert_eq!(known.len(), 2);
    assert!(known.contains(&pin));
    assert!(known.iter().any(|k| k.host == "10.0.0.99"));
}

#[test]
fn import_trusts_new_host_keys_only_when_asked() {
    let pin = KnownHostEntry {
        host: "10.0.0.99".into(),
        port: 22,
        algorithm: "ssh-ed25519".into(),
        fingerprint_sha256: "NEW".into(),
    };
    let mut bundle = bundle_with_conflict(ws0());
    // The same entry twice is counted and saved once.
    bundle.known_hosts = vec![pin.clone(), pin.clone()];

    let e = env();
    let p = apply_import(bundle.clone(), &e.repo(), None, ConflictPolicy::Skip, false).unwrap();
    assert_eq!(p.new_host_keys, 1);
    assert!(e.repo().known_hosts().unwrap().is_empty());

    let e = env();
    apply_import(bundle, &e.repo(), None, ConflictPolicy::Skip, true).unwrap();
    assert_eq!(e.repo().known_hosts().unwrap(), vec![pin]);
}

#[test]
fn import_never_adds_a_new_key_type_for_a_pinned_host() {
    let e = env();
    let repo = e.repo();
    let pin = KnownHostEntry {
        host: "10.0.0.12".into(),
        port: 22,
        algorithm: "ssh-ed25519".into(),
        fingerprint_sha256: "GOOD".into(),
    };
    repo.save_known_host(&pin).unwrap();
    let mut bundle = bundle_with_conflict(ws0());
    bundle.known_hosts = vec![KnownHostEntry {
        algorithm: "ssh-rsa".into(),
        fingerprint_sha256: "EVIL".into(),
        ..pin.clone()
    }];
    let p = apply_import(bundle, &repo, None, ConflictPolicy::Skip, true).unwrap();
    assert_eq!((p.known_host_mismatches_skipped, p.new_host_keys), (1, 0));
    assert_eq!(repo.known_hosts().unwrap(), vec![pin]);
}

#[test]
fn replace_from_plain_export_keeps_existing_secret() {
    let e = env();
    let repo = e.repo();
    let mut existing = host(e.ws, 100, None, "top", "10.0.0.10");
    existing.settings.credential = CredentialChoice::Own(Box::new(cred(e.ws, 300, "real-pw")));
    repo.save_host(&existing).unwrap();

    let src = sample(ws0(), "x");
    let mut bundle = read_export(
        &export(&src, &Selection::default(), &plain()).unwrap(),
        None,
    )
    .unwrap();
    bundle.hosts.retain(|h| h.id == HostId(n(10)));
    bundle.hosts[0].port = Some(2200);
    apply_import(bundle, &repo, None, ConflictPolicy::Replace, false).unwrap();

    let hosts = repo.hosts().unwrap();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].id, existing.id);
    assert_eq!(hosts[0].port, Some(2200));
    assert_eq!(hosts[0].settings.credential, existing.settings.credential);
}

fn snip(ws: WorkspaceId, id: u128, name: &str, body: &str) -> Snippet {
    Snippet {
        save_output: false,
        hosts: Vec::new(),
        id: SnippetId(n(id)),
        workspace: ws,
        name: name.into(),
        body: body.into(),
        profile: None,
        order_key: OrderKey::first(),
        folder: String::new(),
    }
}

#[test]
fn export_includes_snippets_whole_workspace_only() {
    let ws = WorkspaceId(n(1000));
    let mut snap = sample(ws, "s");
    snap.snippets = vec![snip(ws, 50, "Status", "show ip int brief")];
    let whole = read_export(
        &export(&snap, &Selection::default(), &plain()).unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(whole.snippets.len(), 1);
    let sel = Selection {
        folders: vec![FolderId(n(1))],
        hosts: vec![],
    };
    let part = read_export(&export(&snap, &sel, &plain()).unwrap(), None).unwrap();
    assert!(part.snippets.is_empty());

    // Import remaps ids and skips a snippet that already exists.
    let e = env();
    e.repo()
        .save_snippet(&snip(e.ws, 60, "status", "show ip int brief"))
        .unwrap();
    let mut bundle = whole.clone();
    bundle
        .snippets
        .push(snip(ws, 51, "Bounce", "conf t\nint {port}\nshut\nno shut"));
    let p = apply_import(bundle, &e.repo(), None, ConflictPolicy::KeepBoth, false).unwrap();
    assert_eq!((p.snippets, p.snippet_duplicates), (2, 1));
    let got = e.repo().snippets().unwrap();
    assert_eq!(got.len(), 2);
    let bounce = got.iter().find(|s| s.name == "Bounce").unwrap();
    assert_eq!(bounce.workspace, e.ws);
    assert_ne!(bounce.id.0, n(51));
}

#[test]
fn old_export_without_snippets_imports() {
    let bytes = std::fs::read(fixture_path()).unwrap();
    let bundle = read_export(&bytes, None).unwrap();
    assert!(bundle.snippets.is_empty());
}

/// `HostSettings` as OpnTerm 0.2.3 (the last release before port forwards)
/// declares it: same field types, no `forwards`, and like every model type
/// no `deny_unknown_fields`.
#[derive(serde::Deserialize)]
#[allow(dead_code)]
struct HostSettingsV023 {
    credential: CredentialChoice,
    device_profile: Inheritable<DeviceProfile>,
    route: Inheritable<Route>,
    algorithms: Inheritable<opnterm_core::algorithms::AlgorithmPolicy>,
    keepalive_secs: Inheritable<u32>,
    scrollback: Inheritable<u32>,
    font_size: Inheritable<f32>,
    log_session: Inheritable<bool>,
    #[serde(default = "inherit")]
    tmux: Inheritable<bool>,
    #[serde(default = "inherit")]
    sudo_autofill: Inheritable<bool>,
}

fn inherit<T>() -> Inheritable<T> {
    Inheritable::Inherit
}

fn sample_with_forwards(ws: WorkspaceId) -> WorkspaceSnapshot {
    use opnterm_core::forward::PortForward;
    let mut snap = sample(ws, "pw");
    let mut open = PortForward::local(8080, "web.internal", 80);
    open.allow_others = true;
    snap.hosts[1].settings.forwards = vec![
        PortForward::local(5433, "db.internal", 5432),
        PortForward::socks(1080),
        open,
    ];
    snap
}

#[test]
fn forwards_survive_plain_export_and_import() {
    let snap = sample_with_forwards(WorkspaceId(n(999)));
    let want = snap.hosts[1].settings.forwards.clone();
    let bytes = export(&snap, &Selection::default(), &plain()).unwrap();
    let bundle = read_export(&bytes, None).unwrap();
    let mid = bundle.hosts.iter().find(|h| h.name == "mid").unwrap();
    assert_eq!(mid.settings.forwards, want);

    let e = env();
    apply_import(bundle, &e.repo(), None, ConflictPolicy::Skip, false).unwrap();
    let hosts = e.repo().hosts().unwrap();
    let mid = hosts.iter().find(|h| h.name == "mid").unwrap();
    assert_eq!(mid.settings.forwards, want);
    let top = hosts.iter().find(|h| h.name == "top").unwrap();
    assert!(top.settings.forwards.is_empty());
}

#[test]
fn older_versions_read_exports_with_forwards() {
    let snap = sample_with_forwards(WorkspaceId(n(999)));
    let bytes = export(&snap, &Selection::default(), &plain()).unwrap();
    // The header is unchanged, so 0.2.3 accepts the file...
    assert_eq!(&bytes[8..10], &1u16.to_be_bytes());
    // ...and its settings type skips the field it does not know.
    let json: serde_json::Value = serde_json::from_slice(&bytes[11..]).unwrap();
    let hosts = json["hosts"].as_array().unwrap();
    assert!(hosts.iter().any(|h| {
        h["settings"]["forwards"]
            .as_array()
            .is_some_and(|f| f.len() == 3)
    }));
    for h in hosts {
        serde_json::from_value::<HostSettingsV023>(h["settings"].clone()).unwrap();
    }
}

#[test]
fn records_without_forwards_load() {
    let mut json = serde_json::to_value(HostSettings::default()).unwrap();
    json.as_object_mut().unwrap().remove("forwards");
    let s: HostSettings = serde_json::from_value(json).unwrap();
    assert!(s.forwards.is_empty());
}

#[test]
fn importing_never_starts_tunnels() {
    let mut snap = sample_with_forwards(WorkspaceId(n(999)));
    snap.hosts[1].settings.start_tunnels = true;
    let bytes = export(&snap, &Selection::default(), &plain()).unwrap();
    // The file says so (it is part of the host's settings)...
    let bundle = read_export(&bytes, None).unwrap();
    let mid = bundle.hosts.iter().find(|h| h.name == "mid").unwrap();
    assert!(mid.settings.start_tunnels);
    // ...older versions skip it...
    let json: serde_json::Value = serde_json::from_slice(&bytes[11..]).unwrap();
    for h in json["hosts"].as_array().unwrap() {
        serde_json::from_value::<HostSettingsV023>(h["settings"].clone()).unwrap();
    }
    // ...and importing turns it off, whatever the conflict policy.
    for policy in [
        ConflictPolicy::Skip,
        ConflictPolicy::Replace,
        ConflictPolicy::KeepBoth,
    ] {
        let e = env();
        let bundle = read_export(&bytes, None).unwrap();
        apply_import(bundle, &e.repo(), None, policy, false).unwrap();
        for h in e.repo().hosts().unwrap() {
            assert!(!h.settings.start_tunnels, "{policy:?}: {}", h.name);
        }
        let mid = e.repo().hosts().unwrap();
        let mid = mid.iter().find(|h| h.name == "mid").unwrap();
        assert_eq!(mid.settings.forwards.len(), 3);
    }
}

#[test]
fn records_without_start_tunnels_load() {
    let mut json = serde_json::to_value(HostSettings::default()).unwrap();
    json.as_object_mut().unwrap().remove("start_tunnels");
    let s: HostSettings = serde_json::from_value(json).unwrap();
    assert!(!s.start_tunnels);
}

#[test]
fn connect_through_follows_the_imported_hosts() {
    let ws = WorkspaceId(n(999));
    let mut snap = sample(ws, "pw");
    // "mid" goes through "top"; folder F2 ("deep") through a host that is
    // not exported.
    snap.hosts[1].settings.jump_host = Inheritable::Value(Some(HostId(n(10))));
    snap.folders[1].defaults.jump_host = Inheritable::Value(Some(HostId(n(77))));
    let bytes = export(&snap, &Selection::default(), &plain()).unwrap();

    // Older versions skip the field.
    let json: serde_json::Value = serde_json::from_slice(&bytes[11..]).unwrap();
    for h in json["hosts"].as_array().unwrap() {
        serde_json::from_value::<HostSettingsV023>(h["settings"].clone()).unwrap();
    }

    let e = env();
    let bundle = read_export(&bytes, None).unwrap();
    apply_import(bundle, &e.repo(), None, ConflictPolicy::Skip, false).unwrap();
    let hosts = e.repo().hosts().unwrap();
    let top = hosts.iter().find(|h| h.name == "top").unwrap();
    let mid = hosts.iter().find(|h| h.name == "mid").unwrap();
    // The imported "top" has a new id; "mid" points at it.
    assert_ne!(top.id, HostId(n(10)));
    assert_eq!(mid.settings.jump_host, Inheritable::Value(Some(top.id)));
    // A jump host that did not come along is dropped: inherit again.
    let snap = e.repo().snapshot().unwrap();
    let f2 = snap.folders.iter().find(|f| f.name == "F2").unwrap();
    assert_eq!(f2.defaults.jump_host, Inheritable::Inherit);

    // Importing again, skipping the duplicates: the new hosts point at the
    // hosts already there.
    let mut snap2 = sample(ws, "pw");
    snap2.hosts[1].name = "mid2".into();
    snap2.hosts[1].address = "10.0.0.111".into();
    snap2.hosts[1].settings.jump_host = Inheritable::Value(Some(HostId(n(10))));
    let bytes = export(&snap2, &Selection::default(), &plain()).unwrap();
    let bundle = read_export(&bytes, None).unwrap();
    apply_import(bundle, &e.repo(), None, ConflictPolicy::Skip, false).unwrap();
    let hosts = e.repo().hosts().unwrap();
    let mid2 = hosts.iter().find(|h| h.name == "mid2").unwrap();
    assert_eq!(mid2.settings.jump_host, Inheritable::Value(Some(top.id)));
}

#[test]
fn records_without_connect_through_inherit() {
    let mut json = serde_json::to_value(HostSettings::default()).unwrap();
    json.as_object_mut().unwrap().remove("jump_host");
    let s: HostSettings = serde_json::from_value(json).unwrap();
    assert_eq!(s.jump_host, Inheritable::Inherit);
}

/// How 0.2.6 reads a forward: it knows local and SOCKS forwards only.
#[derive(serde::Deserialize)]
#[allow(dead_code)]
enum ForwardKindV026 {
    Local { host: String, port: u16 },
    Socks,
}

#[derive(serde::Deserialize)]
#[allow(dead_code)]
struct PortForwardV026 {
    kind: ForwardKindV026,
    local_port: u16,
    #[serde(default)]
    allow_others: bool,
}

#[derive(serde::Deserialize)]
#[allow(dead_code)]
struct HostSettingsV026 {
    #[serde(default)]
    forwards: Vec<PortForwardV026>,
}

#[test]
fn remote_forwards_and_proxy_commands_travel_and_older_versions_skip_them() {
    use opnterm_core::forward::PortForward;
    let ws = WorkspaceId(n(999));
    let mut snap = sample_with_forwards(ws);
    snap.hosts[1]
        .settings
        .forwards
        .push(PortForward::remote(8080, "localhost", 3000));
    snap.hosts[1].settings.proxy_command = Inheritable::Value(Some("nc %h %p".into()));
    snap.folders[0].defaults.proxy_command = Inheritable::Value(None);
    let bytes = export(&snap, &Selection::default(), &plain()).unwrap();

    // 0.2.6 still reads every host: the remote forward is in a key it skips.
    let json: serde_json::Value = serde_json::from_slice(&bytes[11..]).unwrap();
    for h in json["hosts"].as_array().unwrap() {
        serde_json::from_value::<HostSettingsV026>(h["settings"].clone()).unwrap();
        serde_json::from_value::<HostSettingsV023>(h["settings"].clone()).unwrap();
    }
    let mid_json = json["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == "mid")
        .unwrap();
    assert_eq!(
        mid_json["settings"]["remote_forwards"][0]["server_port"],
        8080
    );

    let e = env();
    let bundle = read_export(&bytes, None).unwrap();
    apply_import(bundle, &e.repo(), None, ConflictPolicy::Skip, false).unwrap();
    let hosts = e.repo().hosts().unwrap();
    let mid = hosts.iter().find(|h| h.name == "mid").unwrap();
    assert_eq!(
        mid.settings.forwards.last(),
        Some(&PortForward::remote(8080, "localhost", 3000))
    );
    assert_eq!(
        mid.settings.proxy_command,
        Inheritable::Value(Some("nc %h %p".into()))
    );
    let snap = e.repo().snapshot().unwrap();
    assert!(
        snap.folders
            .iter()
            .any(|f| f.defaults.proxy_command == Inheritable::Value(None))
    );
}

#[test]
fn export_includes_scripts_byte_for_byte() {
    use opnterm_core::scripts::{encode, import};
    let ws = WorkspaceId(n(1000));
    let mut snap = sample(ws, "s");
    let mut ps: Vec<u8> = vec![0xFF, 0xFE];
    ps.extend("Get-Date\r\n".encode_utf16().flat_map(u16::to_le_bytes));
    snap.scripts = vec![
        import(ws, "date.ps1", &ps).unwrap(),
        import(ws, "up.sh", b"#!/bin/sh\nuptime\n").unwrap(),
    ];
    let whole = read_export(
        &export(&snap, &Selection::default(), &plain()).unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(whole.scripts.len(), 2);
    // Through the file and back: the same bytes.
    assert_eq!(encode(&whole.scripts[0]), ps);
    let sel = Selection {
        folders: vec![FolderId(n(1))],
        hosts: vec![],
    };
    let part = read_export(&export(&snap, &sel, &plain()).unwrap(), None).unwrap();
    assert!(part.scripts.is_empty());

    // Import remaps ids and skips a script that is already there.
    let e = env();
    e.repo()
        .save_script(&import(e.ws, "UP.sh", b"#!/bin/sh\nuptime\n").unwrap())
        .unwrap();
    let old_id = whole.scripts[0].id;
    let p = apply_import(whole, &e.repo(), None, ConflictPolicy::KeepBoth, false).unwrap();
    assert_eq!((p.scripts, p.script_duplicates), (2, 1));
    let got = e.repo().scripts().unwrap();
    assert_eq!(got.len(), 2);
    let date = got.iter().find(|s| s.name == "date").unwrap();
    assert_eq!(date.workspace, e.ws);
    assert_ne!(date.id, old_id);
    assert_eq!(encode(date), ps);
}

#[test]
fn a_workspace_key_is_never_exported() {
    use opnterm_core::workspace_key::WorkspaceKeyRecord;
    use opnterm_vault::WorkspaceKey;
    let e = env();
    let repo = e.repo();
    repo.save_host(&host(e.ws, 1, None, "router", "192.0.2.1"))
        .unwrap();
    let key = WorkspaceKeyRecord::new(&WorkspaceKey::generate());
    repo.save_workspace_key(&key).unwrap();
    assert_eq!(repo.workspace_key().unwrap().as_ref(), Some(&key));
    let bytes = export(&repo.snapshot().unwrap(), &Selection::default(), &plain()).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("router"));
    for secret in ["workspace_key", &key.key, &key.fingerprint] {
        assert!(!text.contains(secret), "{secret}");
    }
}

#[test]
fn only_a_file_with_a_powershell_host_gets_the_next_format() {
    let mut snap = sample(ws0(), "hunter2");
    let format = |snap: &WorkspaceSnapshot| {
        let bytes = export(snap, &Selection::default(), &plain()).unwrap();
        let bundle = read_export(&bytes, None).unwrap();
        assert_eq!(bundle.format, u16::from_be_bytes([bytes[8], bytes[9]]));
        bundle.format
    };
    assert_eq!(format(&snap), 1);
    snap.hosts[1].protocol = Protocol::WinRm;
    assert_eq!(format(&snap), 2);
    // Without that host, today's number.
    let one = Selection {
        hosts: vec![snap.hosts[0].id],
        ..Default::default()
    };
    assert_eq!(export_bundle(&snap, &one, false).format, 1);
}

#[test]
fn hosts_of_a_newer_type_are_left_out_and_counted() {
    let mut snap = sample(ws0(), "hunter2");
    snap.hosts[1].protocol = Protocol::Unknown;
    let all = Selection::default();
    assert_eq!(export_bundle(&snap, &all, false).hosts.len(), 2);
    assert_eq!(newer_hosts(&snap, &all), 1);
    let top = Selection {
        hosts: vec![HostId(n(10))],
        ..Default::default()
    };
    assert_eq!(newer_hosts(&snap, &top), 0);
    assert_eq!(left_out_text(0), None);
    assert_eq!(
        left_out_text(1).unwrap(),
        "1 host needs a newer OpnTerm and is left out."
    );
    assert_eq!(
        left_out_text(2).unwrap(),
        "2 hosts need a newer OpnTerm and are left out."
    );
}

#[test]
fn an_import_does_not_replace_a_host_of_a_newer_type() {
    let snap = sample(ws0(), "hunter2");
    let bundle = export_bundle(&snap, &Selection::default(), true);
    let mut here = snap.clone();
    here.hosts[0].protocol = Protocol::Unknown;
    let p = preview_import(&bundle, &here);
    assert_eq!(p.conflicts.len(), 2);
    let e = env();
    let plan = plan_import(bundle, &here, e.ws, None, ConflictPolicy::Replace, false).unwrap();
    assert!(plan.hosts.iter().all(|h| h.id != here.hosts[0].id));
}
