// SPDX-License-Identifier: GPL-3.0-or-later
//! The sync engine against an in-memory server that follows the real
//! server's rules (one account), with two devices that share the account.

mod fake_hub;

use fake_hub::{ACCESS, SyncServer};
use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{KnownHostEntry, WorkspaceRepo, WorkspaceSnapshot};
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::store::Store;
use opnterm_proto::{
    B64, ErrorCode, PullResponse, PushItem, PushRequest, Seal, SyncItem, UserInfo,
    sync_limits::MAX_ITEM_BYTES,
};
use opnterm_sync::testing::{Recorded, assert_nothing_secret};
use opnterm_sync::{
    AccountStore, Method, NetRequest, NetResponse, Round, RoundReport, ServerClient, Session,
    SharedSession, SyncError, follow_round, sync_round,
};
use opnterm_vault::{KdfParams, UnlockedVault, VaultHeader, WorkspaceKey, create_server_vault};
use serde_json::json;
use uuid::Uuid;

const PASSWORD: &str = "correct-horse-battery-staple-42";

fn kdf() -> KdfParams {
    KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    }
}

// ----- devices -----

fn session() -> SharedSession {
    SharedSession::new(Session {
        user: UserInfo {
            id: Uuid::nil(),
            email: "me@example.com".into(),
            is_admin: false,
            totp_enabled: false,
            recovery_enrolled: None,
            username: None,
        },
        access_token: Secret::from(ACCESS),
        access_expires_at: u64::MAX / 2,
        refresh_token: Secret::from("refresh-token-of-the-test-account"),
    })
}

struct Device {
    store: Store,
    vault: UnlockedVault,
    account: AccountId,
    workspaces: Vec<WorkspaceId>,
}

impl Device {
    fn new(header: &VaultHeader, account: AccountId, workspaces: &[WorkspaceId]) -> Device {
        let store = Store::open_in_memory().unwrap();
        for ws in workspaces {
            add_workspace(&store, header, account, *ws);
        }
        Device {
            store,
            vault: header.unlock(PASSWORD).unwrap(),
            account,
            workspaces: workspaces.to_vec(),
        }
    }

    fn repo(&self, ws: WorkspaceId) -> WorkspaceRepo<'_> {
        WorkspaceRepo {
            store: &self.store,
            vault: &self.vault,
            workspace: ws,
        }
    }

    fn adapter(&self) -> AccountStore<'_> {
        AccountStore {
            store: &self.store,
            vault: &self.vault,
            account: self.account,
            workspaces: self.workspaces.clone(),
            shared: vec![],
        }
    }

    async fn round(&self, server: &SyncServer) -> Result<RoundReport, SyncError> {
        let client = ServerClient::new(server);
        sync_round(&client, &session(), &self.vault, &mut self.adapter()).await
    }

    fn snap(&self, ws: WorkspaceId) -> WorkspaceSnapshot {
        self.repo(ws).snapshot().unwrap()
    }
}

fn add_workspace(store: &Store, header: &VaultHeader, account: AccountId, ws: WorkspaceId) {
    store
        .create_workspace(
            &Workspace {
                id: ws,
                name: "w".into(),
                kind: WorkspaceKind::Server {
                    url: "https://opnterm.example.net".into(),
                },
                defaults: HostSettings::default(),
            },
            header,
        )
        .unwrap();
    store.set_workspace_account(ws, Some(account.0)).unwrap();
}

/// An account with one workspace, and two devices on it.
fn setup() -> (SyncServer, Device, Device, WorkspaceId, String) {
    let (_v, header, recovery, _a) = create_server_vault(PASSWORD, kdf()).unwrap();
    let account = AccountId(Uuid::new_v4());
    let ws = WorkspaceId::new();
    let a = Device::new(&header, account, &[ws]);
    let b = Device::new(&header, account, &[ws]);
    (SyncServer::new(account.0), a, b, ws, recovery.to_display())
}

fn host(ws: WorkspaceId, name: &str, address: &str) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder: None,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: address.into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

/// A workspace with one of everything that syncs, secrets included.
fn fill(d: &Device, ws: WorkspaceId) {
    let r = d.repo(ws);
    let folder = Folder {
        id: FolderId::new(),
        workspace: ws,
        parent: None,
        name: "datacenter-north-folder".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    };
    r.save_folder(&folder).unwrap();
    let mut h = host(ws, "core-router-primary", "router.internal.example.net");
    h.folder = Some(folder.id);
    h.settings.credential = CredentialChoice::Own(Box::new(Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: ws,
        name: "router-login".into(),
        username: "administrator-on-router".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: Secret::from("hunter2-hunter2-router-password"),
        },
    }));
    r.save_host(&h).unwrap();
    r.save_credential(&Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: ws,
        name: "deploy-key-credential".into(),
        username: "deploy-automation-user".into(),
        domain: None,
        kind: CredentialKind::VaultKey {
            private_key: Secret::from("-----BEGIN OPENSSH PRIVATE KEY-----abcdefSECRETKEY"),
            passphrase: Some(Secret::from("key-passphrase-very-secret")),
        },
    })
    .unwrap();
    r.save_snippet(&Snippet {
        save_output: false,
        hosts: Vec::new(),
        id: SnippetId::new(),
        workspace: ws,
        name: "show-interfaces-snippet".into(),
        body: "show ip interface brief detail".into(),
        profile: None,
        order_key: OrderKey::first(),
        folder: String::new(),
    })
    .unwrap();
    r.save_known_host(&KnownHostEntry {
        host: "router.internal.example.net".into(),
        port: 22,
        algorithm: "ssh-ed25519".into(),
        fingerprint_sha256: "SHA256:fingerprintfingerprintfingerprint".into(),
    })
    .unwrap();
    r.save_workspace_defaults(&HostSettings {
        keepalive_secs: Inheritable::Value(45),
        ..Default::default()
    })
    .unwrap();
}

fn requests(s: &SyncServer) -> Vec<Recorded> {
    s.state().requests.clone()
}

// ----- tests -----

#[tokio::test]
async fn first_sync_uploads_everything_and_nothing_secret_leaves() {
    let (server, a, _b, ws, recovery) = setup();
    fill(&a, ws);
    // Every record's plaintext JSON, as stored here.
    let mut plain: Vec<Vec<u8>> = a
        .store
        .dirty_records(&a.vault, &[ws])
        .unwrap()
        .into_iter()
        .map(|r| r.payload)
        .collect();
    let r = a.round(&server).await.unwrap();
    assert_eq!(r.pushed, 6);
    assert_eq!(server.state().items.len(), 6);
    assert!(a.repo(ws).dirty_records().unwrap().is_empty());

    let mut secrets: Vec<(&str, Vec<u8>)> = vec![
        ("password", PASSWORD.into()),
        ("recovery key", recovery.clone().into_bytes()),
        (
            "refresh token",
            b"refresh-token-of-the-test-account".to_vec(),
        ),
    ];
    // And the readable strings in them.
    let words = [
        "datacenter-north-folder",
        "core-router-primary",
        "router.internal.example.net",
        "administrator-on-router",
        "hunter2-hunter2-router-password",
        "deploy-key-credential",
        "deploy-automation-user",
        "-----BEGIN OPENSSH PRIVATE KEY-----abcdefSECRETKEY",
        "key-passphrase-very-secret",
        "show-interfaces-snippet",
        "show ip interface brief detail",
        "SHA256:fingerprintfingerprintfingerprint",
        "workspace_defaults",
    ];
    for w in words {
        secrets.push((w, w.as_bytes().to_vec()));
    }
    for rec in a.repo(ws).snapshot().unwrap().hosts {
        let json = serde_json::to_vec(&rec).unwrap();
        plain.push(json);
    }
    for (i, p) in plain.iter().enumerate() {
        let name: &'static str = Box::leak(format!("record {i}").into_boxed_str());
        secrets.push((name, p.clone()));
    }
    let reqs = requests(&server);
    assert_nothing_secret(&reqs, &secrets);
    // Short words (kinds, field names) do not appear either.
    for r in &reqs {
        let text = r.body.as_ref().map(|b| b.to_string()).unwrap_or_default();
        for w in [
            "known_host",
            "snippet",
            "\"host\"",
            "folder",
            "credential",
            "address",
            "\"k\"",
        ] {
            assert!(!text.contains(w), "{w} in {}", r.path);
        }
    }
}

#[tokio::test]
async fn second_device_downloads_everything() {
    let (server, a, b, ws, _) = setup();
    fill(&a, ws);
    a.round(&server).await.unwrap();
    let r = b.round(&server).await.unwrap();
    assert_eq!(r.pulled, 6);
    assert_eq!(r.pushed, 0);
    assert_eq!(b.snap(ws), a.snap(ws));
    assert_eq!(
        b.repo(ws).workspace_defaults().unwrap(),
        a.repo(ws).workspace_defaults().unwrap()
    );
    assert!(b.repo(ws).dirty_records().unwrap().is_empty());
    // Nothing more to do on either side.
    let again = a.round(&server).await.unwrap();
    assert_eq!((again.pulled, again.pushed), (0, 0));
}

#[tokio::test]
async fn edit_on_a_pushes_and_b_pulls() {
    let (server, a, b, ws, _) = setup();
    let mut h = host(ws, "web", "10.0.0.1");
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    h.address = "10.0.0.2".into();
    a.repo(ws).save_host(&h).unwrap();
    assert_eq!(a.round(&server).await.unwrap().pushed, 1);
    let r = b.round(&server).await.unwrap();
    assert_eq!(r.pulled, 1);
    assert_eq!(r.changed, vec![ws]);
    assert_eq!(b.snap(ws).hosts[0].address, "10.0.0.2");
}

#[tokio::test]
async fn delete_propagates() {
    let (server, a, b, ws, _) = setup();
    let h = host(ws, "web", "10.0.0.1");
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    assert_eq!(b.snap(ws).hosts.len(), 1);
    b.repo(ws).delete(h.id.0).unwrap();
    b.round(&server).await.unwrap();
    a.round(&server).await.unwrap();
    assert!(a.snap(ws).hosts.is_empty());
    assert!(a.repo(ws).dirty_records().unwrap().is_empty());
}

#[tokio::test]
async fn push_conflict_merges_and_retries() {
    let (server, a, b, ws, _) = setup();
    let mut h = host(ws, "web", "10.0.0.1");
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();

    // B changes the address and starts a round: it pulls (nothing new)...
    let mut hb = h.clone();
    hb.address = "10.0.0.9".into();
    b.repo(ws).save_host(&hb).unwrap();
    let client = ServerClient::new(&server);
    let sess = session();
    let mut store = b.adapter();
    let mut round = Round::new();
    let req = round.next(&mut store, &b.vault).unwrap().unwrap();
    let NetRequest::Pull { since } = req else {
        panic!()
    };
    let page = opnterm_sync::pull_items(&client, &sess, since)
        .await
        .unwrap();
    round
        .handle(&mut store, &b.vault, NetResponse::Pull(page))
        .unwrap();
    // ...meanwhile A renames the host and pushes first.
    h.name = "web-renamed".into();
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    // B's push conflicts, merges, and is pushed again in the same round.
    while let Some(req) = round.next(&mut store, &b.vault).unwrap() {
        let NetRequest::Push(p) = req else { panic!() };
        let resp = opnterm_sync::push_items(&client, &sess, &p).await.unwrap();
        round
            .handle(&mut store, &b.vault, NetResponse::Push(resp))
            .unwrap();
    }
    let r = round.into_report();
    assert_eq!(r.pushed, 1);
    assert_eq!(r.conflicts, 0, "different fields: no notice");
    let got = &b.snap(ws).hosts[0];
    assert_eq!(
        (got.name.as_str(), got.address.as_str()),
        ("web-renamed", "10.0.0.9")
    );
    assert!(b.repo(ws).dirty_records().unwrap().is_empty());
    a.round(&server).await.unwrap();
    assert_eq!(a.snap(ws).hosts[0], *got);
}

#[tokio::test]
async fn same_field_clash_saves_notice() {
    let (server, a, b, ws, _) = setup();
    let mut h = host(ws, "web", "10.0.0.1");
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    // Both rename it offline; B's edit is the later one.
    h.name = "from-a".into();
    a.repo(ws).save_host(&h).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let mut hb = h.clone();
    hb.name = "from-b".into();
    b.repo(ws).save_host(&hb).unwrap();
    a.round(&server).await.unwrap();
    let r = b.round(&server).await.unwrap();
    assert_eq!(r.conflicts, 1);
    assert_eq!(b.snap(ws).hosts[0].name, "from-b");
    let notices = b.repo(ws).conflicts().unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].1.lost_payload["name"], "from-a");
    assert_eq!(notices[0].1.label, "from-a");
    // A takes the result; the notice never leaves B.
    a.round(&server).await.unwrap();
    assert_eq!(a.snap(ws).hosts[0].name, "from-b");
    assert_eq!(server.state().items.len(), 1);
}

#[tokio::test]
async fn rejects_rollback() {
    let (server, a, b, ws, _) = setup();
    let mut h = host(ws, "web", "10.0.0.1");
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    let v1 = server.state().items[&h.id.0].ciphertext.clone();
    h.address = "10.0.0.2".into();
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    // The server hands out the authentic but older version 1 again.
    server.put_raw(h.id.0, 1, v1);
    let err = b.round(&server).await.unwrap_err();
    assert!(matches!(err, SyncError::Protocol(_)), "{err:?}");
    assert_eq!(b.snap(ws).hosts[0].address, "10.0.0.2");
}

// ----- a server that went back to before an update -----

const LATER: i64 = 4_000_000_000;

/// Both devices know "web" at 10.0.0.1; then the server is backed up; then
/// A changes it, adds "new" and deletes "old", and B pulls that.
async fn changed_since_backup() -> (SyncServer, Device, Device, WorkspaceId, fake_hub::Backup) {
    let (server, a, b, ws, _) = setup();
    let mut h = host(ws, "web", "10.0.0.1");
    let old = host(ws, "old", "10.0.0.9");
    a.repo(ws).save_host(&h).unwrap();
    a.repo(ws).save_host(&old).unwrap();
    a.round(&server).await.unwrap();
    let backup = server.backup();
    h.address = "10.0.0.2".into();
    a.repo(ws).save_host(&h).unwrap();
    a.repo(ws).save_host(&host(ws, "new", "10.0.0.3")).unwrap();
    a.repo(ws).delete(old.id.0).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    (server, a, b, ws, backup)
}

fn addresses(d: &Device, ws: WorkspaceId) -> Vec<(String, String)> {
    let mut v: Vec<_> = d
        .snap(ws)
        .hosts
        .iter()
        .map(|h| (h.name.clone(), h.address.clone()))
        .collect();
    v.sort();
    v
}

async fn follow(d: &Device, server: &SyncServer) -> Result<RoundReport, SyncError> {
    let client = ServerClient::new(server);
    follow_round(&client, &session(), &d.vault, &mut d.adapter()).await
}

#[tokio::test]
async fn a_server_that_went_back_is_noticed_and_nothing_changes() {
    for id in [None, Some("r1")] {
        let (server, a, b, ws, backup) = changed_since_backup().await;
        let before = addresses(&a, ws);
        server.go_back(&backup, id, LATER);
        for d in [&a, &b] {
            let err = d.round(&server).await.unwrap_err();
            assert!(matches!(err, SyncError::ServerWentBack { .. }), "{err:?}");
            // Asked again until the person chose.
            let err = d.round(&server).await.unwrap_err();
            assert!(matches!(err, SyncError::ServerWentBack { .. }), "{err:?}");
            assert_eq!(addresses(d, ws), before);
        }
        assert_eq!(server.state().revision, backup_revision(&backup));
    }
}

fn backup_revision(b: &fake_hub::Backup) -> u64 {
    b.revision()
}

#[tokio::test]
async fn a_server_that_went_back_is_noticed_once_it_has_new_items_too() {
    // Its revision may have passed the device's: only the id tells then.
    let (server, a, _b, ws, backup) = changed_since_backup().await;
    server.go_back(&backup, Some("r1"), LATER);
    server.state().revision += 50;
    let err = a.round(&server).await.unwrap_err();
    assert!(
        matches!(err, SyncError::ServerWentBack { at: Some(LATER) }),
        "{err:?}"
    );
    assert_eq!(addresses(&a, ws).len(), 2);
}

#[tokio::test]
async fn following_the_server_undoes_everything_since() {
    let (server, a, b, ws, backup) = changed_since_backup().await;
    // Not even uploaded yet: undone as well.
    a.repo(ws)
        .save_host(&host(ws, "offline", "10.0.0.4"))
        .unwrap();
    server.go_back(&backup, Some("r1"), LATER);
    server.state().page_size = 1;
    let was = [
        ("old".to_string(), "10.0.0.9".to_string()),
        ("web".to_string(), "10.0.0.1".to_string()),
    ];
    for d in [&a, &b] {
        assert!(d.round(&server).await.is_err());
        let r = follow(d, &server).await.unwrap();
        assert!(r.vanished.is_empty(), "{r:?}");
        assert_eq!(addresses(d, ws), was);
        // Settled: it syncs as ever, and pushes nothing back by itself.
        d.round(&server).await.unwrap();
        assert_eq!(addresses(d, ws), was);
    }
    assert_eq!(server.state().revision, backup_revision(&backup));
    // And a change after that reaches the other device.
    a.repo(ws)
        .save_host(&host(ws, "after", "10.0.0.5"))
        .unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    assert_eq!(addresses(&b, ws), addresses(&a, ws));
    assert_eq!(addresses(&b, ws).len(), 3);
}

#[tokio::test]
async fn a_follow_that_breaks_off_changes_nothing() {
    let (server, a, _b, ws, backup) = changed_since_backup().await;
    let before = addresses(&a, ws);
    server.go_back(&backup, Some("r1"), LATER);
    server.state().page_size = 1;
    server.state().revoke_after = Some(1);
    assert!(follow(&a, &server).await.is_err());
    assert_eq!(addresses(&a, ws), before);
    server.state().revoke_after = None;
    // Still asked for.
    let err = a.round(&server).await.unwrap_err();
    assert!(matches!(err, SyncError::ServerWentBack { .. }), "{err:?}");
}

#[tokio::test]
async fn a_workspace_made_since_vanishes_and_a_local_one_is_not_touched() {
    let (server, mut a, _b, ws, backup) = changed_since_backup().await;
    let header = a.store.workspaces().unwrap()[0].1.clone();
    let (made, local) = (WorkspaceId::new(), WorkspaceId::new());
    add_workspace(&a.store, &header, a.account, made);
    add_workspace(&a.store, &header, a.account, local);
    a.store.set_workspace_account(local, None).unwrap();
    a.workspaces.push(made);
    a.repo(made)
        .save_host(&host(made, "m", "10.0.1.1"))
        .unwrap();
    a.repo(local)
        .save_host(&host(local, "l", "10.0.2.1"))
        .unwrap();
    a.round(&server).await.unwrap();
    server.go_back(&backup, Some("r1"), LATER);
    let r = follow(&a, &server).await.unwrap();
    assert_eq!(r.vanished, [made]);
    assert_eq!(addresses(&a, ws).len(), 2);
    assert_eq!(addresses(&a, made), []);
    assert_eq!(addresses(&a, local).len(), 1);
}

#[tokio::test]
async fn a_new_device_and_a_known_rollback_are_not_asked_about() {
    let (server, _a, _b, ws, backup) = changed_since_backup().await;
    server.go_back(&backup, Some("r1"), 1_000);
    let header = _a.store.workspaces().unwrap()[0].1.clone();
    let c = Device::new(&header, _a.account, &[ws]);
    c.round(&server).await.unwrap();
    c.round(&server).await.unwrap();
    assert_eq!(addresses(&c, ws).len(), 2);
    // The next one is asked about again.
    server.state().rolled_back = Some(opnterm_proto::RolledBack {
        id: "r2".into(),
        at: LATER,
    });
    let err = c.round(&server).await.unwrap_err();
    assert!(matches!(err, SyncError::ServerWentBack { .. }), "{err:?}");
}

#[tokio::test]
async fn followed_while_the_server_did_not_tell_is_not_asked_again() {
    // Back to a version before 0.7.1 (no id), followed, then the server is
    // updated and tells of that same rollback.
    let (server, a, _b, ws, backup) = changed_since_backup().await;
    server.go_back(&backup, None, 0);
    follow(&a, &server).await.unwrap();
    server.state().rolled_back = Some(opnterm_proto::RolledBack {
        id: "r1".into(),
        at: 1_000,
    });
    a.round(&server).await.unwrap();
    assert_eq!(addresses(&a, ws).len(), 2);
}

#[tokio::test]
async fn rejects_swapped_item() {
    let (server, a, b, ws, _) = setup();
    let h1 = host(ws, "one", "10.0.0.1");
    let h2 = host(ws, "two", "10.0.0.2");
    a.repo(ws).save_host(&h1).unwrap();
    a.repo(ws).save_host(&h2).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    let before = b.snap(ws);
    let rev_before = b.store.server_revision(b.account.0).unwrap();
    // Item one's ciphertext served under item two's id.
    let ct1 = server.state().items[&h1.id.0].ciphertext.clone();
    server.put_raw(h2.id.0, 2, ct1);
    assert!(matches!(
        b.round(&server).await,
        Err(SyncError::Protocol(_))
    ));
    assert_eq!(b.snap(ws), before);
    assert_eq!(b.store.server_revision(b.account.0).unwrap(), rev_before);
}

#[tokio::test]
async fn pull_page_is_atomic() {
    let (server, a, b, ws, _) = setup();
    for i in 0..5 {
        a.repo(ws)
            .save_host(&host(ws, &format!("h{i}"), "10.0.0.1"))
            .unwrap();
    }
    a.round(&server).await.unwrap();
    server.state().page_size = 3;
    // The fifth item (second page) is garbage.
    let last = *server
        .state()
        .items
        .iter()
        .max_by_key(|(_, s)| s.revision)
        .unwrap()
        .0;
    server.put_raw(last, 2, b"not an envelope at all".to_vec());
    assert!(b.round(&server).await.is_err());
    // Page one is in, page two not at all.
    assert_eq!(b.snap(ws).hosts.len(), 3);
    assert_eq!(b.store.server_revision(b.account.0).unwrap(), 3);
}

#[tokio::test]
async fn oversize_item_stays_local() {
    let (server, a, _b, ws, _) = setup();
    let big = Snippet {
        save_output: false,
        hosts: Vec::new(),
        id: SnippetId::new(),
        workspace: ws,
        name: "huge".into(),
        body: "x".repeat(300 * 1024),
        profile: None,
        order_key: OrderKey::first(),
        folder: String::new(),
    };
    a.repo(ws).save_snippet(&big).unwrap();
    a.repo(ws).save_host(&host(ws, "web", "10.0.0.1")).unwrap();
    let r = a.round(&server).await.unwrap();
    assert_eq!(r.pushed, 1);
    assert_eq!(r.rejected, vec![(big.id.0, ErrorCode::PayloadTooLarge)]);
    let dirty = a.repo(ws).dirty_records().unwrap();
    assert_eq!(dirty.len(), 1);
    assert_eq!(dirty[0].id, big.id.0);
    assert_eq!(a.repo(ws).snippets().unwrap().len(), 1);
}

#[tokio::test]
async fn server_session_never_uploaded() {
    let (server, a, _b, ws, _) = setup();
    a.repo(ws)
        .save_server_session(&ServerSessionRecord {
            email: "me@example.com".into(),
            user_id: Uuid::new_v4(),
            refresh_token: Secret::from("stored-refresh-token-SECRET-1"),
            device_name: "Mac".into(),
            sessions_key: None,
        })
        .unwrap();
    a.repo(ws).save_host(&host(ws, "web", "10.0.0.1")).unwrap();
    let r = a.round(&server).await.unwrap();
    assert_eq!(r.pushed, 1);
    assert_eq!(server.state().items.len(), 1);
    assert_nothing_secret(
        &requests(&server),
        &[("session", b"stored-refresh-token-SECRET-1".to_vec())],
    );
}

#[tokio::test]
async fn signed_out_mid_round_applies_nothing_partial() {
    let (server, a, b, ws, _) = setup();
    for i in 0..4 {
        a.repo(ws)
            .save_host(&host(ws, &format!("h{i}"), "10.0.0.1"))
            .unwrap();
    }
    a.round(&server).await.unwrap();
    server.state().page_size = 2;
    server.state().revoke_after = Some(1);
    let client = ServerClient::new(&server);
    let sess = session();
    let err = sync_round(&client, &sess, &b.vault, &mut b.adapter())
        .await
        .unwrap_err();
    assert!(err.is_signed_out(), "{err:?}");
    assert!(sess.is_signed_out());
    // The first page is in, whole; nothing of the second.
    assert_eq!(b.snap(ws).hosts.len(), 2);
    assert_eq!(b.store.server_revision(b.account.0).unwrap(), 2);
    // Signed in again: the round picks up where it stopped.
    server.state().revoke_after = None;
    b.round(&server).await.unwrap();
    assert_eq!(b.snap(ws).hosts.len(), 4);
}

#[tokio::test]
async fn two_workspaces_stay_separate() {
    let (_v, header, _r, _a) = create_server_vault(PASSWORD, kdf()).unwrap();
    let account = AccountId(Uuid::new_v4());
    let (w1, w2) = (WorkspaceId::new(), WorkspaceId::new());
    let server = SyncServer::new(Uuid::nil());
    let a = Device::new(&header, account, &[w1, w2]);
    a.repo(w1)
        .save_host(&host(w1, "home-nas", "10.0.0.1"))
        .unwrap();
    a.repo(w2)
        .save_host(&host(w2, "work-jira", "10.1.0.1"))
        .unwrap();
    a.round(&server).await.unwrap();
    // A new device that has neither workspace yet keeps each item in its
    // own workspace until the app adds them.
    let mut b = Device::new(&header, account, &[]);
    b.round(&server).await.unwrap();
    add_workspace(&b.store, &header, account, w1);
    add_workspace(&b.store, &header, account, w2);
    b.workspaces = vec![w1, w2];
    assert_eq!(b.snap(w1).hosts[0].name, "home-nas");
    assert_eq!(b.snap(w2).hosts[0].name, "work-jira");
    assert_eq!(b.snap(w1).hosts.len(), 1);
    assert_eq!(b.snap(w2).hosts.len(), 1);
}

#[tokio::test]
async fn item_for_a_local_workspace_is_refused() {
    let (server, a, b, ws, _) = setup();
    a.repo(ws).save_host(&host(ws, "web", "10.0.0.1")).unwrap();
    a.round(&server).await.unwrap();
    // On B, that workspace id is a Local workspace (not the account's).
    let (_v, header, _r, _a) = create_server_vault(PASSWORD, kdf()).unwrap();
    let c = Device {
        store: Store::open_in_memory().unwrap(),
        vault: b.vault,
        account: b.account,
        workspaces: vec![],
    };
    c.store
        .create_workspace(
            &Workspace {
                id: ws,
                name: "Local".into(),
                kind: WorkspaceKind::Local,
                defaults: HostSettings::default(),
            },
            &header,
        )
        .unwrap();
    assert!(matches!(
        c.round(&server).await,
        Err(SyncError::Protocol(_))
    ));
}

#[tokio::test]
async fn offline_round_changes_nothing() {
    let (server, a, _b, ws, _) = setup();
    fill(&a, ws);
    server.state().offline = true;
    let err = a.round(&server).await.unwrap_err();
    assert!(matches!(err, SyncError::Network(_)));
    assert_eq!(a.repo(ws).dirty_records().unwrap().len(), 6);
    assert_eq!(a.snap(ws).hosts.len(), 1);
    server.state().offline = false;
    assert_eq!(a.round(&server).await.unwrap().pushed, 6);
}

#[tokio::test]
async fn many_items_go_in_batches() {
    let (server, a, b, ws, _) = setup();
    for i in 0..1203 {
        a.repo(ws)
            .save_host(&host(ws, &format!("h{i}"), "10.0.0.1"))
            .unwrap();
    }
    let r = a.round(&server).await.unwrap();
    assert_eq!(r.pushed, 1203);
    let posts = requests(&server)
        .into_iter()
        .filter(|r| r.method == Method::Post)
        .count();
    assert_eq!(posts, 3);
    let r = b.round(&server).await.unwrap();
    assert_eq!(r.pulled, 1203);
    assert_eq!(b.snap(ws).hosts.len(), 1203);
}

#[test]
fn a_full_page_fits_the_response_cap() {
    // 3 MiB of ciphertext as base64 inside JSON stays under the 8 MiB cap.
    let item = SyncItem {
        id: Uuid::new_v4(),
        version: 1,
        revision: 1,
        ciphertext: B64(vec![0xAB; MAX_ITEM_BYTES]),
        workspace: None,
        seal: opnterm_proto::Seal::Account,
    };
    let page = PullResponse {
        items: vec![item; opnterm_proto::sync_limits::PAGE_MAX_BYTES / MAX_ITEM_BYTES],
        server_revision: 1,
        has_more: true,
        rolled_back: None,
    };
    let len = serde_json::to_vec(&page).unwrap().len();
    assert!(len < 8 * 1024 * 1024, "{len}");
    let push = PushRequest {
        items: page
            .items
            .iter()
            .map(|i| opnterm_proto::PushItem {
                id: i.id,
                base_version: 0,
                version: 1,
                deleted: false,
                ciphertext: i.ciphertext.clone(),
                workspace: None,
                seal: opnterm_proto::Seal::Account,
            })
            .collect(),
    };
    assert!(serde_json::to_vec(&push).unwrap().len() < opnterm_proto::sync_limits::PUSH_BODY_LIMIT);
}

/// Seals an item of `kind` (a newer app's kind) as a new server revision;
/// returns that revision.
fn put_kind(server: &SyncServer, vault: &UnlockedVault, ws: WorkspaceId, kind: &str) -> u64 {
    use opnterm_sync::envelope::{Envelope, seal};
    let id = Uuid::new_v4();
    let env = Envelope {
        workspace: ws.0,
        kind: kind.into(),
        format: opnterm_core::store::RECORD_FORMAT,
        deleted: false,
        updated_at_ms: 1_700_000_000_000,
        payload: Some(json!({ "name": "home", "endpoint": "home.example.net:51820" })),
    };
    server.put_raw(id, 1, seal(vault, id, 1, &env));
    server.state().revision
}

#[tokio::test]
async fn unknown_kind_skipped() {
    let (server, a, b, ws, _) = setup();
    a.repo(ws).save_host(&host(ws, "one", "10.0.0.1")).unwrap();
    a.round(&server).await.unwrap();
    // A newer app on another device writes a kind this version lacks.
    let rev = put_kind(&server, &a.vault, ws, "future_kind");
    a.repo(ws).save_host(&host(ws, "two", "10.0.0.2")).unwrap();
    a.round(&server).await.unwrap();

    // This version keeps syncing: the other items apply, the pull moves on.
    let r = b.round(&server).await.unwrap();
    assert_eq!(r.skipped_kinds, ["future_kind"]);
    assert!(!r.repulled);
    assert_eq!(b.snap(ws).hosts.len(), 2);
    let top = server.state().revision;
    assert_eq!(b.store.server_revision(b.account.0).unwrap(), top);
    // What was left out is noted, for an updated app.
    let note = b.store.sync_skipped(b.account.0).unwrap().unwrap();
    assert_eq!(
        (note.from_revision, note.kinds.clone()),
        (rev, vec!["future_kind".to_string()])
    );

    // Later rounds go on as usual and keep the note.
    b.repo(ws)
        .save_host(&host(ws, "three", "10.0.0.3"))
        .unwrap();
    let r = b.round(&server).await.unwrap();
    assert_eq!(r.pushed, 1);
    assert!(r.skipped_kinds.is_empty());
    assert_eq!(b.store.sync_skipped(b.account.0).unwrap(), Some(note));
    // The item stays on the server, untouched.
    assert_eq!(server.state().items.len(), 4);
}

#[tokio::test]
async fn a_device_local_kind_is_still_refused() {
    let (server, a, b, ws, _) = setup();
    put_kind(&server, &a.vault, ws, "server_session");
    assert!(matches!(
        b.round(&server).await,
        Err(SyncError::Protocol(_))
    ));
    assert_eq!(b.store.sync_skipped(b.account.0).unwrap(), None);
}

#[tokio::test]
async fn an_updated_app_pulls_what_an_older_one_skipped() {
    use opnterm_core::sync_store::SkippedKinds;
    let (server, a, b, ws, _) = setup();
    for name in ["one", "two", "three"] {
        a.repo(ws).save_host(&host(ws, name, "10.0.0.1")).unwrap();
        a.round(&server).await.unwrap();
    }
    let still_unknown = put_kind(&server, &a.vault, ws, "future_kind");
    let top = server.state().revision;
    // An older version of this app pulled everything but left the hosts
    // out (it did not know them then): its pull is at the top, its note
    // says what it skipped.
    b.store
        .apply_synced(&b.vault, &[], Some((b.account.0, top)))
        .unwrap();
    let mut note = SkippedKinds::default();
    note.add(1, "host");
    note.add(still_unknown, "future_kind");
    b.store.set_sync_skipped(b.account.0, Some(&note)).unwrap();
    assert!(b.snap(ws).hosts.is_empty());

    // Updated, it knows hosts: it pulls again from the first skipped item.
    let r = b.round(&server).await.unwrap();
    assert!(r.repulled);
    assert_eq!(b.snap(ws).hosts.len(), 3);
    assert_eq!(b.store.server_revision(b.account.0).unwrap(), top);
    // What it still does not know stays noted, nothing else.
    let left = b.store.sync_skipped(b.account.0).unwrap().unwrap();
    assert_eq!(left.kinds, ["future_kind"]);
    assert_eq!(left.from_revision, still_unknown);

    // The next round does not pull again.
    let r = b.round(&server).await.unwrap();
    assert!(!r.repulled);
    assert_eq!(r.pulled, 0);
}

#[tokio::test]
async fn pulling_again_passes_over_what_is_already_here() {
    use opnterm_core::sync_store::SkippedKinds;
    let (server, a, b, ws, _) = setup();
    fill(&a, ws);
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    let before = b.snap(ws);
    // A note from an older version, now known: everything is pulled again.
    let mut note = SkippedKinds::default();
    note.add(1, "host");
    b.store.set_sync_skipped(b.account.0, Some(&note)).unwrap();
    let r = b.round(&server).await.unwrap();
    assert!(r.repulled);
    assert_eq!(r.pulled, 0, "items already here are not applied again");
    assert_eq!(r.conflicts, 0);
    assert_eq!(b.snap(ws), before);
    assert_eq!(b.store.sync_skipped(b.account.0).unwrap(), None);
}

/// Scripts (#18) reach a second device, the largest the library takes
/// included, byte-for-byte; an edit and a delete follow.
#[tokio::test]
async fn scripts_reach_a_second_device() {
    use opnterm_core::scripts::{MAX_SCRIPT_BYTES, check, encode, import};
    let (server, a, b, ws, _) = setup();
    let mut text = b"#!/bin/bash\n# @param host Where\n".to_vec();
    while text.len() < MAX_SCRIPT_BYTES - 64 {
        text.extend_from_slice(b"echo \"line\\t$1\" {host}\n");
    }
    let big = import(ws, "big.sh", &text).unwrap();
    check(&big).unwrap();
    let mut ps: Vec<u8> = vec![0xFF, 0xFE];
    ps.extend("Get-Date\r\n".encode_utf16().flat_map(u16::to_le_bytes));
    let small = import(ws, "date.ps1", &ps).unwrap();
    a.repo(ws).save_script(&big).unwrap();
    a.repo(ws).save_script(&small).unwrap();
    let r = a.round(&server).await.unwrap();
    assert_eq!((r.pushed, r.rejected.len()), (2, 0));
    b.round(&server).await.unwrap();
    let got = b.repo(ws).scripts().unwrap();
    assert_eq!(got, [big.clone(), small.clone()]);
    assert_eq!(encode(&got[0]), text);
    assert_eq!(encode(&got[1]), ps);

    let mut edited = small.clone();
    edited.body.push_str("Get-Host\r\n");
    b.repo(ws).save_script(&edited).unwrap();
    b.repo(ws).delete(big.id.0).unwrap();
    b.round(&server).await.unwrap();
    a.round(&server).await.unwrap();
    assert_eq!(a.repo(ws).scripts().unwrap(), [edited]);
}

/// Backup destinations (#21) reach a second device; an edit and a delete
/// follow.
#[tokio::test]
async fn destinations_reach_a_second_device() {
    use opnterm_core::destinations::{Keep, Place, new_destination};
    let (server, a, b, ws, _) = setup();
    let smb = new_destination(
        ws,
        "NAS",
        Place::Smb {
            server: "nas.local".into(),
            share: "backups".into(),
            path: "switches".into(),
            credential: None,
        },
    );
    let sftp = new_destination(
        ws,
        "Backup host",
        Place::Sftp {
            host: opnterm_core::ids::HostId::new(),
            path: "/srv/backups".into(),
        },
    );
    a.repo(ws).save_destination(&smb).unwrap();
    a.repo(ws).save_destination(&sftp).unwrap();
    let r = a.round(&server).await.unwrap();
    assert_eq!((r.pushed, r.rejected.len()), (2, 0));
    b.round(&server).await.unwrap();
    assert_eq!(
        b.repo(ws).destinations().unwrap(),
        [sftp.clone(), smb.clone()]
    );

    let mut edited = smb.clone();
    edited.keep = Keep::Last(30);
    edited.only_changed = true;
    b.repo(ws).save_destination(&edited).unwrap();
    b.repo(ws).delete(sftp.id.0).unwrap();
    b.round(&server).await.unwrap();
    a.round(&server).await.unwrap();
    assert_eq!(a.repo(ws).destinations().unwrap(), [edited]);
}

// ----- workspaces with a key of their own (#131) -----

/// `d` moves `ws` to a key of its own, as the finished move leaves it: the
/// key registered and stored, every item sealed again with it.
async fn move_workspace(server: &SyncServer, d: &Device, ws: WorkspaceId) -> WorkspaceKey {
    use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
    use opnterm_proto::hub::WorkspaceState;
    use opnterm_sync::envelope::{ItemKey, reseal_raw};
    let key = WorkspaceKey::generate();
    server.state().workspaces.insert(
        ws.0,
        fake_hub::Registered {
            state: WorkspaceState::Moving,
            key_fp: key.fingerprint(),
            can_open: true,
        },
    );
    d.repo(ws)
        .save_workspace_key(&WorkspaceKeyRecord::new(&key))
        .unwrap();
    d.round(server).await.unwrap();
    let old: Vec<_> = server.state().items.clone().into_iter().collect();
    for (id, s) in old {
        if id == workspace_key_id(ws) || s.seal == Seal::Workspace {
            continue;
        }
        let (ct, w) = reseal_raw(
            ItemKey::Account(&d.vault),
            ItemKey::Workspace(ws.0, &key),
            id,
            s.version,
            s.version + 1,
            &s.ciphertext,
        )
        .unwrap();
        server.put(id, s.version + 1, ct, Some(w), Seal::Workspace);
    }
    {
        let mut s = server.state();
        s.workspaces.get_mut(&ws.0).unwrap().state = WorkspaceState::Moved;
        s.moved = true;
    }
    d.round(server).await.unwrap();
    key
}

fn key_item(ws: WorkspaceId) -> Uuid {
    opnterm_core::workspace_key::workspace_key_id(ws)
}

fn names(d: &Device, ws: WorkspaceId) -> Vec<String> {
    let mut n: Vec<String> = d.snap(ws).hosts.into_iter().map(|h| h.name).collect();
    n.sort();
    n
}

#[tokio::test]
async fn a_new_device_reads_a_moved_workspace() {
    let (server, a, b, ws, _) = setup();
    for name in ["one", "two", "three"] {
        a.repo(ws).save_host(&host(ws, name, "192.0.2.1")).unwrap();
    }
    let key = move_workspace(&server, &a, ws).await;
    assert_eq!(server.state().items[&key_item(ws)].seal, Seal::Account);
    // The key arrives on a page of its own, before the hosts.
    server.state().page_size = 1;
    let r = b.round(&server).await.unwrap();
    assert_eq!(r.pulled, 4);
    assert_eq!(names(&b, ws), ["one", "three", "two"]);
    assert_eq!(b.snap(ws).hosts, a.snap(ws).hosts);
    let got = b.repo(ws).workspace_key().unwrap().unwrap();
    assert_eq!(got.fingerprint, key.fingerprint());
    assert!(b.repo(ws).dirty_records().unwrap().is_empty());
}

#[tokio::test]
async fn a_key_in_the_same_page_opens_items_after_it() {
    let (server, a, b, ws, _) = setup();
    for name in ["one", "two"] {
        a.repo(ws).save_host(&host(ws, name, "192.0.2.1")).unwrap();
    }
    move_workspace(&server, &a, ws).await;
    let r = b.round(&server).await.unwrap();
    assert_eq!(r.pulled, 3);
    assert_eq!(names(&b, ws), ["one", "two"]);
}

#[tokio::test]
async fn edits_in_a_moved_workspace_use_its_key() {
    use opnterm_core::workspace_key::WorkspaceKeyRecord;
    use opnterm_proto::hub::WorkspaceState;
    let (server, a, b, ws, _) = setup();
    // A new workspace: registered, its key and its first host not pushed yet.
    let key = WorkspaceKey::generate();
    server.state().workspaces.insert(
        ws.0,
        fake_hub::Registered {
            state: WorkspaceState::Moving,
            key_fp: key.fingerprint(),
            can_open: true,
        },
    );
    let h = host(ws, "web", "192.0.2.1");
    a.repo(ws)
        .save_workspace_key(&WorkspaceKeyRecord::new(&key))
        .unwrap();
    a.repo(ws).save_host(&h).unwrap();
    assert_eq!(a.round(&server).await.unwrap().pushed, 2);
    let pushed = server.pushed();
    assert_eq!(pushed.len(), 2, "the key goes first, in its own request");
    let filed = |i: &PushItem| (i.id, i.workspace, i.seal);
    assert_eq!(
        pushed[0].iter().map(filed).collect::<Vec<_>>(),
        [(key_item(ws), Some(ws.0), Seal::Account)]
    );
    assert_eq!(
        pushed[1].iter().map(filed).collect::<Vec<_>>(),
        [(h.id.0, Some(ws.0), Seal::Workspace)]
    );
    // The account key does not open it; the other device does.
    let s = server.state().items[&h.id.0].clone();
    assert!(b.vault.decrypt_item(h.id.0, 1, &s.ciphertext).is_err());
    b.round(&server).await.unwrap();
    // Its edit goes back the same way, and a deletion too.
    let mut hb = b.snap(ws).hosts[0].clone();
    hb.name = "web-b".into();
    b.repo(ws).save_host(&hb).unwrap();
    b.round(&server).await.unwrap();
    a.round(&server).await.unwrap();
    assert_eq!(names(&a, ws), ["web-b"]);
    a.repo(ws).delete(h.id.0).unwrap();
    a.round(&server).await.unwrap();
    let s = server.state().items[&h.id.0].clone();
    assert_eq!((s.deleted, s.seal), (true, Seal::Workspace));
    b.round(&server).await.unwrap();
    assert!(b.snap(ws).hosts.is_empty());
}

#[tokio::test]
async fn the_look_stays_on_the_account_key() {
    use opnterm_core::look::{Look, account_look_workspace, look_id};
    let (server, a, _b, ws, _) = setup();
    move_workspace(&server, &a, ws).await;
    let look = account_look_workspace(a.account);
    let (_v, header, _r, _a) = create_server_vault(PASSWORD, kdf()).unwrap();
    add_workspace(&a.store, &header, a.account, look);
    let a = Device {
        workspaces: vec![ws, look],
        ..a
    };
    a.repo(look).save_look(&Look::default()).unwrap();
    let r = a.round(&server).await.unwrap();
    assert_eq!((r.pushed, r.rejected.len()), (1, 0));
    let item = server.pushed().pop().unwrap().pop().unwrap();
    assert_eq!(
        (item.id, item.workspace, item.seal),
        (look_id(look), Some(look.0), Seal::Account)
    );
}

#[tokio::test]
async fn a_workspace_deletion_marker_uses_the_account_key() {
    let (server, a, b, ws, _) = setup();
    a.repo(ws)
        .save_workspace_info(&opnterm_core::repo::WorkspaceInfo { name: "Lab".into() })
        .unwrap();
    move_workspace(&server, &a, ws).await;
    b.round(&server).await.unwrap();
    let info = opnterm_core::repo::workspace_info_id(ws);
    a.repo(ws).delete(info).unwrap();
    let r = a.round(&server).await.unwrap();
    assert_eq!((r.pushed, r.rejected.len()), (1, 0));
    let s = server.state().items[&info].clone();
    assert_eq!((s.deleted, s.seal), (true, Seal::Account));
    let r = b.round(&server).await.unwrap();
    assert_eq!(r.workspace_infos, [(ws, None)]);
}

/// Pulls once for `d`, runs `then`, and finishes the round.
async fn round_with(
    server: &SyncServer,
    d: &Device,
    then: impl AsyncFnOnce(),
) -> Result<RoundReport, SyncError> {
    let client = ServerClient::new(server);
    let sess = session();
    let mut store = d.adapter();
    let mut round = Round::new();
    let mut then = Some(then);
    while let Some(req) = round.next(&mut store, &d.vault)? {
        let resp = match req {
            NetRequest::Pull { since } => {
                NetResponse::Pull(opnterm_sync::pull_items(&client, &sess, since).await?)
            }
            NetRequest::Push(p) => {
                NetResponse::Push(opnterm_sync::push_items(&client, &sess, &p).await?)
            }
        };
        round.handle(&mut store, &d.vault, resp)?;
        if round.pull_done()
            && let Some(f) = then.take()
        {
            f().await;
        }
    }
    Ok(round.into_report())
}

#[tokio::test]
async fn a_moved_answer_pulls_and_retries() {
    let (server, a, b, ws, _) = setup();
    let h = host(ws, "web", "192.0.2.1");
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    let mut hb = h.clone();
    hb.name = "web-b".into();
    b.repo(ws).save_host(&hb).unwrap();
    let new = host(ws, "new-on-b", "192.0.2.2");
    b.repo(ws).save_host(&new).unwrap();
    // A finishes the move after B's pull and before its push.
    let r = round_with(&server, &b, async || {
        move_workspace(&server, &a, ws).await;
    })
    .await
    .unwrap();
    assert_eq!((r.pushed, r.conflicts), (2, 0));
    assert!(r.rejected.is_empty(), "{:?}", r.rejected);
    assert!(b.repo(ws).dirty_records().unwrap().is_empty());
    for id in [h.id.0, new.id.0] {
        assert_eq!(server.state().items[&id].seal, Seal::Workspace);
    }
    a.round(&server).await.unwrap();
    assert_eq!(names(&a, ws), ["new-on-b", "web-b"]);
}

#[tokio::test]
async fn a_conflict_with_an_item_sealed_anew_pulls_and_retries() {
    use opnterm_proto::hub::WorkspaceState;
    let (server, a, b, ws, _) = setup();
    let h = host(ws, "web", "192.0.2.1");
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    let mut hb = h.clone();
    hb.name = "web-b".into();
    b.repo(ws).save_host(&hb).unwrap();
    // The move still runs, so B's push is a conflict, not refused.
    let r = round_with(&server, &b, async || {
        move_workspace(&server, &a, ws).await;
        let mut s = server.state();
        s.moved = false;
        s.workspaces.get_mut(&ws.0).unwrap().state = WorkspaceState::Moving;
    })
    .await
    .unwrap();
    assert_eq!((r.pushed, r.conflicts), (1, 0));
    assert_eq!(server.state().items[&h.id.0].seal, Seal::Workspace);
    a.round(&server).await.unwrap();
    assert_eq!(names(&a, ws), ["web-b"]);
}

#[tokio::test]
async fn a_base_from_before_the_move_still_merges() {
    let (server, a, b, ws, _) = setup();
    let mut h = host(ws, "web", "192.0.2.1");
    a.repo(ws).save_host(&h).unwrap();
    a.round(&server).await.unwrap();
    b.round(&server).await.unwrap();
    let mut hb = h.clone();
    hb.address = "192.0.2.9".into();
    b.repo(ws).save_host(&hb).unwrap();
    h.name = "web-renamed".into();
    a.repo(ws).save_host(&h).unwrap();
    move_workspace(&server, &a, ws).await;
    let r = b.round(&server).await.unwrap();
    assert_eq!((r.pushed, r.conflicts), (1, 0));
    let got = b.snap(ws).hosts[0].clone();
    assert_eq!(
        (got.name.as_str(), got.address.as_str()),
        ("web-renamed", "192.0.2.9")
    );
    a.round(&server).await.unwrap();
    assert_eq!(a.snap(ws).hosts[0], got);
}

#[tokio::test]
async fn a_missing_key_stops_the_round_unapplied() {
    let (server, a, b, ws, _) = setup();
    a.repo(ws).save_host(&host(ws, "web", "192.0.2.1")).unwrap();
    move_workspace(&server, &a, ws).await;
    server.state().items.remove(&key_item(ws));
    b.repo(ws)
        .save_host(&host(ws, "mine", "192.0.2.2"))
        .unwrap();
    let before = b.snap(ws);
    assert_eq!(
        b.round(&server).await.unwrap_err(),
        SyncError::Protocol("a workspace key is missing".into())
    );
    assert_eq!(b.snap(ws), before);
    assert_eq!(b.store.server_revision(b.account.0).unwrap(), 0);
    assert_eq!(b.repo(ws).dirty_records().unwrap().len(), 1);
}

#[tokio::test]
async fn the_servers_workspace_key_wins_over_one_made_here() {
    use opnterm_core::workspace_key::WorkspaceKeyRecord;
    let (server, a, b, ws, _) = setup();
    let key = move_workspace(&server, &a, ws).await;
    let mine = WorkspaceKey::generate();
    b.repo(ws)
        .save_workspace_key(&WorkspaceKeyRecord::new(&mine))
        .unwrap();
    let r = b.round(&server).await.unwrap();
    // Taken whole, and no notice: it would show a key.
    assert_eq!((r.pushed, r.conflicts), (0, 0));
    let got = b.repo(ws).workspace_key().unwrap().unwrap();
    assert_eq!(got, WorkspaceKeyRecord::new(&key));
    assert!(b.repo(ws).dirty_records().unwrap().is_empty());
}
