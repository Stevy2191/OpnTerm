// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving an account's server workspaces to keys of their own (#131),
//! against the in-memory server.

mod fake_hub;

use std::collections::{BTreeMap, HashMap};

use fake_hub::{ACCESS, Registered, SyncServer};
use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::look::account_look_workspace;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::secret::Secret;
use opnterm_core::store::RECORD_FORMAT;
use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
use opnterm_proto::hub::{NOT_MOVED, WorkspaceState};
use opnterm_proto::server_sessions::public_key;
use opnterm_proto::{Seal, UserInfo};
use opnterm_sync::envelope::{Envelope, ItemKey, open, open_with, seal};
use opnterm_sync::hub_move::{
    HubNet, Move, MoveInput, MoveNet, MoveReport, MoveRequest, MoveState, NOT_FINISHED,
};
use opnterm_sync::pin::{KeyProblem, fingerprint};
use opnterm_sync::{ServerClient, Session, SharedSession, SyncError};
use opnterm_vault::{KdfParams, UnlockedVault, VaultHeader, WorkspaceKey, create_server_vault};
use serde_json::{Value, json};
use uuid::Uuid;

const PASSWORD: &str = "correct-horse-battery-staple-42";
const USER: Uuid = Uuid::from_u128(0xacc);
const W1: WorkspaceId = WorkspaceId(Uuid::from_u128(0xa1));
const W2: WorkspaceId = WorkspaceId(Uuid::from_u128(0xa2));

fn vault() -> (UnlockedVault, VaultHeader) {
    let kdf = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    let (v, header, ..) = create_server_vault(PASSWORD, kdf).unwrap();
    (v, header)
}

fn session() -> SharedSession {
    SharedSession::new(Session {
        user: UserInfo {
            id: USER,
            email: "me@example.test".into(),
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

fn env(ws: WorkspaceId, kind: &str, payload: Option<Value>) -> Envelope {
    Envelope {
        workspace: ws.0,
        kind: kind.into(),
        format: RECORD_FORMAT,
        deleted: payload.is_none(),
        updated_at_ms: 1_700_000_000_000,
        payload,
    }
}

/// Stores an item as an app from before the move did.
fn put(server: &SyncServer, v: &UnlockedVault, id: Uuid, e: &Envelope) {
    server.put_raw(id, 1, seal(v, id, 1, e));
    server.state().items.get_mut(&id).unwrap().deleted = e.deleted;
}

fn n(i: u128) -> Uuid {
    Uuid::from_u128(i)
}

/// An account with two named workspaces of three hosts each.
fn account(server: &SyncServer, v: &UnlockedVault) {
    for (w, base) in [(W1, 10), (W2, 20)] {
        let info = env(w, "workspace_info", Some(json!({"name": "Lab"})));
        put(server, v, workspace_info_id(w), &info);
        for i in 0..3 {
            let host = env(w, "host", Some(json!({"name": format!("h{}", base + i)})));
            put(server, v, n(base + i), &host);
        }
    }
}

fn input(server_workspaces: &[WorkspaceId]) -> MoveInput {
    MoveInput {
        user: USER,
        pinned: None,
        server_workspaces: server_workspaces.to_vec(),
        keys: HashMap::new(),
    }
}

fn served(server: &SyncServer) -> [u8; 32] {
    public_key(&server.state().secret)
}

/// Runs `m`, calling `before` with each request about to be sent; stops
/// before the first one it answers `false` to.
async fn drive_with(
    m: &mut Move,
    server: &SyncServer,
    v: &UnlockedVault,
    answer: bool,
    mut before: impl FnMut(&MoveRequest) -> bool,
) -> Result<Option<MoveReport>, SyncError> {
    let (client, shared) = (ServerClient::new(server), session());
    let net = HubNet {
        client: &client,
        shared: &shared,
    };
    for _ in 0..200 {
        match m.next(v)? {
            MoveState::Send(r) => {
                if !before(&r) {
                    return Ok(None);
                }
                let resp = net.send(r).await?;
                m.handle(v, resp)?;
            }
            MoveState::NeedsConfirm { fingerprint: f } => {
                assert_eq!(f, fingerprint(&served(server)));
                m.confirm(answer);
            }
            MoveState::Finished(r) => return Ok(Some(r)),
        }
    }
    panic!("the move does not end");
}

async fn drive(
    m: &mut Move,
    server: &SyncServer,
    v: &UnlockedVault,
    answer: bool,
) -> Result<MoveReport, SyncError> {
    let r = drive_with(m, server, v, answer, |_| true).await?;
    Ok(r.expect("never stopped"))
}

/// The key of a workspace as its key item carries it.
fn stored_key(server: &SyncServer, v: &UnlockedVault, w: WorkspaceId) -> WorkspaceKey {
    let id = workspace_key_id(w);
    let s = server.state().items[&id].clone();
    assert_eq!((s.seal, s.workspace), (Seal::Account, Some(w.0)));
    let e = open(v, id, s.version, &s.ciphertext).unwrap();
    serde_json::from_value::<WorkspaceKeyRecord>(e.payload.unwrap())
        .unwrap()
        .key()
        .unwrap()
}

/// Every item of `ws` is sealed with its key; returns their envelopes.
fn moved_items(server: &SyncServer, v: &UnlockedVault, w: WorkspaceId) -> BTreeMap<Uuid, Envelope> {
    let key = stored_key(server, v, w);
    let s = server.state();
    assert_eq!(s.workspaces[&w.0].key_fp, key.fingerprint());
    s.items
        .iter()
        .filter(|(id, i)| i.workspace == Some(w.0) && **id != workspace_key_id(w))
        .map(|(id, i)| {
            assert_eq!(i.seal, Seal::Workspace, "{id}");
            let k = ItemKey::Workspace(w.0, &key);
            (*id, open_with(k, *id, i.version, &i.ciphertext).unwrap())
        })
        .collect()
}

#[tokio::test]
async fn one_device_moves_everything() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    put(&server, &v, n(13), &env(W1, "host", None));
    let future = env(W1, "future_kind", Some(json!({"x": 1})));
    put(&server, &v, n(14), &future);
    // Of a newer format, with a field this version does not know.
    let newer = json!({"w": W2.0, "k": "host", "f": RECORD_FORMAT + 1, "x": false, "t": 5,
                       "d": {"name": "new"}, "later": [1, 2]});
    let newer = serde_json::to_vec(&newer).unwrap();
    server.put_raw(n(24), 1, v.encrypt_item(n(24), 1, &newer));
    let look = account_look_workspace(AccountId(USER));
    put(&server, &v, n(30), &env(look, "look", Some(json!({}))));
    // Several pages.
    server.state().page_size = 3;

    let r = drive(&mut Move::new(input(&[W1, W2])), &server, &v, true)
        .await
        .unwrap();
    assert!(r.moved && r.note.is_none() && r.dropped.is_empty(), "{r:?}");
    assert_eq!(r.pin, Some(served(&server)));
    let mut got: Vec<_> = r
        .new_keys
        .iter()
        .map(|(w, k, n)| (*w, k.fingerprint(), *n))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [W1, W2].map(|w| (w, stored_key(&server, &v, w).fingerprint(), 1))
    );
    assert!(server.state().moved);

    let one = moved_items(&server, &v, W1);
    assert_eq!(one.len(), 6);
    assert_eq!(one[&n(10)].payload.as_ref().unwrap()["name"], "h10");
    assert!(one[&n(13)].deleted && server.state().items[&n(13)].deleted);
    assert_eq!(one[&n(14)], future);
    // Byte for byte.
    let i = server.state().items[&n(24)].clone();
    assert_eq!(
        (i.version, i.seal, i.workspace),
        (2, Seal::Workspace, Some(W2.0))
    );
    let k2 = stored_key(&server, &v, W2);
    let i = server.state().items[&n(24)].clone();
    assert_eq!(
        k2.decrypt_item(n(24), 2, W2.0, &i.ciphertext).unwrap(),
        newer
    );
    let i = server.state().items[&n(30)].clone();
    assert_eq!((i.seal, i.workspace), (Seal::Account, Some(look.0)));
    assert_eq!(
        open(&v, n(30), i.version, &i.ciphertext).unwrap().kind,
        "look"
    );

    // Nothing left to do: one question to the server, none to the person.
    let before = server.state().requests.len();
    let again = MoveInput {
        keys: r.new_keys.into_iter().map(|(w, k, _)| (w, k)).collect(),
        ..input(&[W1, W2])
    };
    let r = drive(&mut Move::new(again), &server, &v, false)
        .await
        .unwrap();
    assert!(r.moved && r.pin.is_none() && r.new_keys.is_empty());
    assert_eq!(server.state().requests.len(), before + 1);
}

#[tokio::test]
async fn two_devices_at_once_keep_the_first_key() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    // B has its own keys ready when A moves everything.
    let mut b = Move::new(input(&[W1, W2]));
    let (client, shared) = (ServerClient::new(&server), session());
    let net = HubNet {
        client: &client,
        shared: &shared,
    };
    let push = loop {
        match b.next(&v).unwrap() {
            MoveState::Send(r @ MoveRequest::Push(_)) => break r,
            MoveState::Send(r) => b.handle(&v, net.send(r).await.unwrap()).unwrap(),
            MoveState::NeedsConfirm { .. } => b.confirm(true),
            MoveState::Finished(r) => panic!("{r:?}"),
        }
    };
    let a = drive(&mut Move::new(input(&[W1, W2])), &server, &v, true)
        .await
        .unwrap();
    assert!(a.moved);
    b.handle(&v, net.send(push).await.unwrap()).unwrap();
    let b = drive(&mut b, &server, &v, true).await.unwrap();
    assert!(b.moved && b.dropped.is_empty(), "{b:?}");
    let fps = |r: &MoveReport| {
        let mut f: Vec<_> = r
            .new_keys
            .iter()
            .map(|(w, k, _)| (*w, k.fingerprint()))
            .collect();
        f.sort();
        f
    };
    assert_eq!(fps(&a), fps(&b), "B took A's keys");
    assert_eq!(moved_items(&server, &v, W1).len(), 4);
}

#[tokio::test]
async fn a_key_registered_by_another_device_is_not_replaced() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    server.state().workspaces.insert(
        W1.0,
        Registered {
            state: WorkspaceState::Moving,
            key_fp: "SHA256:another".into(),
            can_open: true,
        },
    );
    let r = drive(&mut Move::new(input(&[W1, W2])), &server, &v, true)
        .await
        .unwrap();
    assert!(!r.moved);
    assert_eq!(r.dropped, [W1]);
    assert_eq!(r.note, Some(NOT_FINISHED));
    assert!(r.new_keys.iter().all(|(w, ..)| *w == W2));
    // Its items are as they were; the other workspace moved.
    assert_eq!(server.state().items[&n(10)].seal, Seal::Account);
    assert_eq!(moved_items(&server, &v, W2).len(), 4);
}

#[tokio::test]
async fn a_move_cut_off_anywhere_is_finished_by_another_device() {
    let (v, _) = vault();
    let mut steps = 0;
    loop {
        let server = SyncServer::new(USER);
        account(&server, &v);
        let mut left = steps;
        let cut = drive_with(&mut Move::new(input(&[W1, W2])), &server, &v, true, |_| {
            left -= 1;
            left >= 0
        })
        .await
        .unwrap();
        // Another device, which has only the account key and one workspace.
        let r = drive(&mut Move::new(input(&[W1])), &server, &v, true)
            .await
            .unwrap();
        assert!(r.moved, "after {steps} steps: {r:?}");
        assert!(server.state().moved);
        assert_eq!(moved_items(&server, &v, W1).len(), 4);
        assert_eq!(moved_items(&server, &v, W2).len(), 4);
        if cut.is_some() {
            break;
        }
        steps += 1;
    }
    assert!(steps >= 7, "{steps}");
}

#[tokio::test]
async fn an_edit_during_the_move_is_kept() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let edited = env(W1, "host", Some(json!({"name": "from-c"})));
    let mut once = true;
    let r = drive_with(&mut Move::new(input(&[W1, W2])), &server, &v, true, |r| {
        // Another device, without the key, changes a host just before this
        // one seals it again.
        if let MoveRequest::Push(p) = r
            && p.items.iter().any(|i| i.id == n(10))
            && std::mem::take(&mut once)
        {
            let ct = seal(&v, n(10), 2, &edited);
            server.put(n(10), 2, ct, Some(W1.0), Seal::Account);
        }
        true
    })
    .await
    .unwrap()
    .unwrap();
    assert!(r.moved && !once);
    assert_eq!(server.state().items[&n(10)].version, 3);
    assert_eq!(moved_items(&server, &v, W1)[&n(10)], edited);
}

#[tokio::test]
async fn edits_without_end_stop_the_move_with_a_note() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let edited = env(W1, "host", Some(json!({"name": "busy"})));
    let mut version = 1;
    let r = drive_with(&mut Move::new(input(&[W1, W2])), &server, &v, true, |r| {
        if let MoveRequest::Push(p) = r
            && p.items.iter().any(|i| i.id == n(10))
        {
            version += 1;
            let ct = seal(&v, n(10), version, &edited);
            server.put(n(10), version, ct, Some(W1.0), Seal::Account);
        }
        true
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!((r.moved, r.note), (false, Some(NOT_FINISHED)));
    assert_eq!(r.new_keys.len(), 2, "the keys are kept for the next time");
    // The next time asks nothing (it was agreed to) and ends it.
    let next = MoveInput {
        pinned: r.pin,
        keys: r.new_keys.into_iter().map(|(w, k, _)| (w, k)).collect(),
        ..input(&[W1, W2])
    };
    let r = drive(&mut Move::new(next), &server, &v, false)
        .await
        .unwrap();
    assert!(r.moved, "{r:?}");
}

#[tokio::test]
async fn a_lost_key_file_hands_over_without_resealing() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let r = drive(&mut Move::new(input(&[W1, W2])), &server, &v, true)
        .await
        .unwrap();
    let new_secret = *WorkspaceKey::generate().as_bytes();
    {
        let mut s = server.state();
        s.secret = new_secret;
        for w in s.workspaces.values_mut() {
            w.can_open = false;
        }
    }
    let items = server.state().items.clone();
    let kept = |r: &MoveReport| {
        let keys = r.new_keys.iter();
        keys.map(|(w, k, _)| (*w, k.duplicate()))
            .collect::<HashMap<_, _>>()
    };
    // The person trusted the new key: it is pinned.
    let next = MoveInput {
        pinned: Some(public_key(&new_secret)),
        keys: kept(&r),
        ..input(&[W1, W2])
    };
    let mut sent = Vec::new();
    let done = drive_with(&mut Move::new(next), &server, &v, false, |r| {
        sent.push(match r {
            MoveRequest::List => "list",
            MoveRequest::Register(..) => "register",
            other => panic!("{other:?}"),
        });
        true
    })
    .await
    .unwrap()
    .unwrap();
    assert!(done.moved);
    assert_eq!(sent, ["list", "register", "register"]);
    assert_eq!(server.state().items, items, "nothing was sealed again");
    assert!(server.state().workspaces.values().all(|w| w.can_open));
}

#[tokio::test]
async fn a_changed_key_is_refused_with_both_fingerprints() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let pinned = public_key(WorkspaceKey::generate().as_bytes());
    let m = MoveInput {
        pinned: Some(pinned),
        ..input(&[W1, W2])
    };
    let e = drive(&mut Move::new(m), &server, &v, true)
        .await
        .unwrap_err();
    assert_eq!(
        e,
        SyncError::SessionsKey(KeyProblem::Changed {
            pinned: fingerprint(&pinned),
            served: fingerprint(&served(&server)),
        })
    );
    assert_eq!(server.state().requests.len(), 1);
    assert!(server.state().workspaces.is_empty());
}

#[tokio::test]
async fn saying_no_moves_nothing() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    // Asked with a key pinned earlier too: nothing was handed over yet.
    for pinned in [None, Some(served(&server))] {
        let m = MoveInput {
            pinned,
            ..input(&[W1, W2])
        };
        let mut m = Move::new(m);
        let before = server.state().requests.len();
        let r = drive(&mut m, &server, &v, false).await.unwrap();
        assert_eq!((r.moved, r.note, r.pin), (false, Some(NOT_MOVED), None));
        assert_eq!(server.state().requests.len(), before + 1);
    }
    assert!(server.state().workspaces.is_empty());
}

#[tokio::test]
async fn orphans_do_not_block_the_move() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let gone = WorkspaceId(n(0xdead));
    put(
        &server,
        &v,
        workspace_info_id(gone),
        &env(gone, "workspace_info", None),
    );
    let left = env(gone, "host", Some(json!({"name": "left behind"})));
    put(&server, &v, n(40), &left);
    // This device has not heard of the deletion yet.
    let r = drive(&mut Move::new(input(&[W1, W2, gone])), &server, &v, true)
        .await
        .unwrap();
    assert!(r.moved, "{r:?}");
    assert!(!server.state().workspaces.contains_key(&gone.0));
    for id in [n(40), workspace_info_id(gone)] {
        let i = server.state().items[&id].clone();
        assert_eq!((i.seal, i.workspace), (Seal::Account, Some(gone.0)));
    }
    let i = server.state().items[&n(40)].clone();
    assert_eq!(open(&v, n(40), i.version, &i.ciphertext).unwrap(), left);
    assert!(server.state().items[&workspace_info_id(gone)].deleted);
}

#[tokio::test]
async fn a_new_device_moves_workspaces_it_has_not_pulled_yet() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let r = drive(&mut Move::new(input(&[])), &server, &v, true)
        .await
        .unwrap();
    assert!(r.moved);
    // They come with the next pull, their keys too.
    assert!(r.new_keys.is_empty());
    assert_eq!(moved_items(&server, &v, W1).len(), 4);
    assert_eq!(moved_items(&server, &v, W2).len(), 4);
}

#[tokio::test]
async fn a_workspace_made_after_the_move_is_registered() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let r = drive(&mut Move::new(input(&[W1, W2])), &server, &v, true)
        .await
        .unwrap();
    let w3 = WorkspaceId(n(0xa3));
    let next = MoveInput {
        pinned: r.pin,
        keys: r.new_keys.into_iter().map(|(w, k, _)| (w, k)).collect(),
        ..input(&[W1, W2, w3])
    };
    let r = drive(&mut Move::new(next), &server, &v, false)
        .await
        .unwrap();
    assert!(r.moved);
    assert_eq!(r.new_keys.len(), 1);
    assert_eq!(r.new_keys[0].0, w3);
    assert_eq!(
        server.state().workspaces[&w3.0].state,
        WorkspaceState::Moved
    );
}

/// The machine only knows the workspaces it is given (the app gives it no
/// Local one) and those the account's own items name.
#[tokio::test]
async fn local_workspaces_are_never_registered() {
    use opnterm_core::model::{HostSettings, Workspace, WorkspaceKind};
    use opnterm_core::store::Store;
    let (v, header) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let store = Store::open_in_memory().unwrap();
    let local = WorkspaceId(n(0x10ca1));
    let url = "https://opnterm.example.test".to_string();
    for (id, kind) in [
        (W1, WorkspaceKind::Server { url: url.clone() }),
        (W2, WorkspaceKind::Server { url }),
        (local, WorkspaceKind::Local),
    ] {
        let w = Workspace {
            id,
            name: "w".into(),
            kind,
            defaults: HostSettings::default(),
        };
        store.create_workspace(&w, &header).unwrap();
    }
    let servers: Vec<WorkspaceId> = store
        .workspaces()
        .unwrap()
        .into_iter()
        .map(|(w, _)| w)
        .filter(|w| matches!(w.kind, WorkspaceKind::Server { .. }))
        .map(|w| w.id)
        .collect();
    let r = drive(&mut Move::new(input(&servers)), &server, &v, true)
        .await
        .unwrap();
    assert!(r.moved);
    for req in &server.state().requests {
        let body = req.body.as_ref().map(Value::to_string).unwrap_or_default();
        let id = local.0.to_string();
        assert!(!req.path.contains(&id) && !body.contains(&id));
    }
}

/// The app's order for a workspace made after the move: the move, then the
/// round. Its key's item goes first (it opens the rest for other devices).
#[tokio::test]
async fn a_new_server_workspace_is_registered_before_its_first_push() {
    use opnterm_core::model::{HostSettings, Workspace, WorkspaceKind};
    use opnterm_core::repo::WorkspaceInfo;
    use opnterm_core::repo::WorkspaceRepo;
    use opnterm_core::store::{RecordKind, Store};
    use opnterm_core::sync_store::{Applied, LocalRecord};
    use opnterm_sync::{AccountStore, NetRequest, NetResponse, Round, pull_items, push_items};
    let (v, header) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let first = drive(&mut Move::new(input(&[W1, W2])), &server, &v, true)
        .await
        .unwrap();
    server.state().requests.clear();

    let w3 = WorkspaceId(n(0xa3));
    let store = Store::open_in_memory().unwrap();
    let url = "https://opnterm.example.test".to_string();
    let w = Workspace {
        id: w3,
        name: "New".into(),
        kind: WorkspaceKind::Server { url },
        defaults: HostSettings::default(),
    };
    store.create_workspace(&w, &header).unwrap();
    let repo = WorkspaceRepo {
        store: &store,
        vault: &v,
        workspace: w3,
    };
    repo.save_workspace_info(&WorkspaceInfo { name: "New".into() })
        .unwrap();
    let r = drive(
        &mut Move::new(MoveInput {
            pinned: first.pin,
            ..input(&[w3])
        }),
        &server,
        &v,
        false,
    )
    .await
    .unwrap();
    assert!(r.moved, "{r:?}");
    let (_, key, version) = &r.new_keys[0];
    let rec = LocalRecord {
        workspace: w3,
        id: workspace_key_id(w3),
        kind: RecordKind::WorkspaceKey,
        version: *version,
        deleted: false,
        payload: serde_json::to_vec(&WorkspaceKeyRecord::new(key)).unwrap(),
        updated_at_ms: 1,
    };
    store
        .apply_synced(&v, &[Applied::agreed(rec, vec![1])], None)
        .unwrap();

    let (client, shared) = (ServerClient::new(&server), session());
    let mut st = AccountStore {
        store: &store,
        vault: &v,
        account: AccountId(USER),
        workspaces: vec![w3, W1, W2],
        shared: vec![],
    };
    let mut round = Round::new();
    while let Some(req) = round.next(&mut st, &v).unwrap() {
        let resp = match req {
            NetRequest::Pull { since } => {
                NetResponse::Pull(pull_items(&client, &shared, since).await.unwrap())
            }
            NetRequest::Push(p) => {
                NetResponse::Push(push_items(&client, &shared, &p).await.unwrap())
            }
        };
        round.handle(&mut st, &v, resp).unwrap();
    }
    assert!(round.report().rejected.is_empty());
    let info = workspace_info_id(w3);
    assert_eq!(moved_items(&server, &v, w3).len(), 1);
    let s = server.state();
    let at = |f: &dyn Fn(&opnterm_sync::testing::Recorded) -> bool| {
        s.requests.iter().position(f).expect("was sent")
    };
    let register = at(&|r| r.path.ends_with(&w3.0.to_string()));
    let pushed = at(&|r| {
        let b = r.body.as_ref().map(Value::to_string).unwrap_or_default();
        b.contains(&info.to_string())
    });
    assert!(register < pushed, "{register} {pushed}");
}

/// A workspace made after the account moved: the account stays "moved" on
/// the server, so only the workspace's own state says the move did not end.
#[tokio::test]
async fn a_later_workspace_cut_off_anywhere_is_finished() {
    let (v, _) = vault();
    let mut steps = 0;
    loop {
        let server = SyncServer::new(USER);
        account(&server, &v);
        let first = drive(&mut Move::new(input(&[W1, W2])), &server, &v, true)
            .await
            .unwrap();
        assert!(first.moved);
        let w3 = WorkspaceId(Uuid::from_u128(0xa3));
        let again = || MoveInput {
            pinned: first.pin,
            ..input(&[W1, W2, w3])
        };
        let mut left = steps;
        let cut = drive_with(&mut Move::new(again()), &server, &v, true, |_| {
            left -= 1;
            left >= 0
        })
        .await
        .unwrap();
        let r = drive(&mut Move::new(again()), &server, &v, true)
            .await
            .unwrap();
        assert!(r.moved, "after {steps} steps: {r:?}");
        let state = server.state().workspaces[&w3.0].state;
        assert_eq!(state, WorkspaceState::Moved, "after {steps} steps");
        if cut.is_some() {
            break;
        }
        steps += 1;
    }
    assert!(steps >= 4, "{steps}");
}

/// The server changed its key and can still open everything
/// (`OPNTERM_SESSIONS_KEY_PREVIOUS`): the person is told all the same.
#[tokio::test]
async fn a_changed_key_is_told_when_nothing_is_left_to_hand_over() {
    let (v, _) = vault();
    let server = SyncServer::new(USER);
    account(&server, &v);
    let first = drive(&mut Move::new(input(&[W1, W2])), &server, &v, true)
        .await
        .unwrap();
    let pinned = first.pin.unwrap();
    server.state().secret = *WorkspaceKey::generate().as_bytes();
    let next = MoveInput {
        pinned: Some(pinned),
        ..input(&[W1, W2])
    };
    let e = drive(&mut Move::new(next), &server, &v, true)
        .await
        .unwrap_err();
    assert_eq!(
        e,
        SyncError::SessionsKey(KeyProblem::Changed {
            pinned: fingerprint(&pinned),
            served: fingerprint(&served(&server)),
        })
    );
}
