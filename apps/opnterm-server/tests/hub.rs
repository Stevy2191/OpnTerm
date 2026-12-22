// SPDX-License-Identifier: AGPL-3.0-or-later
//! The server as the hub (#131): handing workspace keys over, moving an
//! account step by step, and what happens when the sessions key changes.
mod common;

use common::*;
use opnterm_core::ids::WorkspaceId;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::workspace_key::workspace_key_id;
use opnterm_proto::hub::seal_workspace_key;
use opnterm_proto::server_sessions::public_key;
use opnterm_vault::WorkspaceKey;
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

const ITEMS: &str = "/v1/sync/items";
const WORKSPACES: &str = "/v1/workspaces";
const W: Uuid = Uuid::from_u128(0xa1);

fn code(v: &Value) -> &str {
    v["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no error code in {v}"))
}

/// A server with one account signed in.
struct Hub {
    s: Server,
    admin: Account,
    at: String,
    user: Uuid,
}

fn hub(dir: &Path, secret: &str) -> Hub {
    let s = Server::start(dir, secret);
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().expect("setup link printed");
    let (st, v) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    assert_eq!(st, 200, "{v}");
    Hub {
        at: access(&v),
        user: v["user"]["id"].as_str().unwrap().parse().unwrap(),
        s,
        admin,
    }
}

impl Hub {
    /// Restarts it with more environment variables.
    fn restart(self, dir: &Path, secret: &str, env: &[(&str, &str)]) -> Hub {
        self.s.stop();
        let s = Server::start_with(dir, secret, env);
        let (st, v) = s.post("/v1/login", &self.admin.login_body());
        assert_eq!(st, 200, "{v}");
        Hub {
            at: access(&v),
            s,
            ..self
        }
    }

    fn list(&self) -> Value {
        let (st, v) = self.s.get_auth(WORKSPACES, &self.at);
        assert_eq!(st, 200, "{v}");
        v
    }

    fn sessions_key(&self) -> [u8; 32] {
        unb64(&self.list()["sessions_key"]).try_into().unwrap()
    }

    fn put(&self, ws: Uuid, body: &Value) -> (u16, Value) {
        self.s
            .put_auth(&format!("{WORKSPACES}/{ws}"), &self.at, body)
    }

    fn register(&self, ws: Uuid, k: &WorkspaceKey) -> (u16, Value) {
        let sealed = seal_workspace_key(&self.sessions_key(), self.user, ws, k.as_bytes()).unwrap();
        self.put(ws, &json!({"key_fp": k.fingerprint(), "sealed": sealed}))
    }

    fn done(&self, ws: Uuid) -> Value {
        let (st, v) = self
            .s
            .post_auth(&format!("{WORKSPACES}/{ws}/done"), &self.at, &json!({}));
        assert_eq!(st, 200, "{v}");
        v
    }

    fn push(&self, items: Vec<Value>) {
        let n = items.len();
        let (st, v) = self
            .s
            .post_auth(ITEMS, &self.at, &json!({ "items": items }));
        assert_eq!(st, 200, "{v}");
        for r in v["results"].as_array().unwrap() {
            assert_eq!(r["status"], "accepted", "{v}");
        }
        assert_eq!(v["results"].as_array().unwrap().len(), n);
    }

    fn pull(&self) -> Vec<Value> {
        let (st, v) = self.s.get_auth(&format!("{ITEMS}?since=0"), &self.at);
        assert_eq!(st, 200, "{v}");
        v["items"].as_array().unwrap().clone()
    }

    fn delete(&self, ws: Uuid) -> (u16, Value) {
        self.s.delete_auth(&format!("{WORKSPACES}/{ws}"), &self.at)
    }
}

fn item(id: Uuid, ws: Uuid, seal: &str, base: u64) -> Value {
    json!({"id": id, "base_version": base, "version": base + 1, "deleted": false,
           "ciphertext": b64(b"sealed"), "workspace": ws, "seal": seal})
}

fn key_item(ws: Uuid) -> Value {
    item(workspace_key_id(WorkspaceId(ws)), ws, "account", 0)
}

fn marker(ws: Uuid) -> Value {
    let mut m = item(workspace_info_id(WorkspaceId(ws)), ws, "account", 0);
    m["deleted"] = json!(true);
    m
}

fn n(i: u128) -> Uuid {
    Uuid::from_u128(i)
}

#[test]
fn register_then_done_moves_the_account() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    assert_eq!(h.list()["moved"], false);
    assert_eq!(h.list()["workspaces"], json!([]));
    let k = WorkspaceKey::generate();
    let (st, row) = h.register(W, &k);
    let want = json!({"id": W, "state": "moving", "key_fp": k.fingerprint(),
                      "server_can_open": true});
    assert_eq!((st, &row), (200, &want));
    // Without its key item no other device could open the workspace.
    let (st, v) =
        h.s.post_auth(&format!("{WORKSPACES}/{W}/done"), &h.at, &json!({}));
    assert_eq!((st, code(&v)), (400, "bad_request"));
    h.push(vec![key_item(W)]);
    h.push(vec![
        item(n(1), W, "workspace", 0),
        item(n(2), W, "workspace", 0),
    ]);
    assert_eq!(
        h.done(W),
        json!({"workspace_moved": true, "account_moved": true, "left": 0})
    );
    let v = h.list();
    assert_eq!(v["moved"], true);
    assert_eq!(v["workspaces"][0]["state"], "moved");
    // The database holds the key sealed only.
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    let kept: String = c
        .query_row("SELECT sealed FROM workspaces", [], |r| r.get(0))
        .unwrap();
    assert!(!kept.contains(&b64(k.as_bytes())));
    // A new workspace of a moved account starts moving, and says done at once.
    let (st, row) = h.register(n(0xa2), &WorkspaceKey::generate());
    assert_eq!((st, &row["state"]), (200, &json!("moving")));
    h.push(vec![key_item(n(0xa2))]);
    assert_eq!(h.done(n(0xa2))["workspace_moved"], true);
}

#[test]
fn done_waits_for_items_still_sealed_the_old_way() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    assert_eq!(h.register(W, &WorkspaceKey::generate()).0, 200);
    h.push(vec![key_item(W), item(n(1), W, "account", 0)]);
    assert_eq!(
        h.done(W),
        json!({"workspace_moved": false, "account_moved": false, "left": 1})
    );
    assert_eq!(h.list()["workspaces"][0]["state"], "moving");
    h.push(vec![item(n(1), W, "workspace", 1)]);
    // The name counts too, or the server could not read it.
    h.push(vec![item(
        workspace_info_id(WorkspaceId(W)),
        W,
        "account",
        0,
    )]);
    assert_eq!(h.done(W)["left"], 1);
    h.push(vec![item(
        workspace_info_id(WorkspaceId(W)),
        W,
        "workspace",
        1,
    )]);
    assert_eq!(h.done(W)["account_moved"], true);
    // A workspace nobody registered.
    let (st, v) =
        h.s.post_auth(&format!("{WORKSPACES}/{}/done", n(9)), &h.at, &json!({}));
    assert_eq!((st, code(&v)), (404, "not_found"));
}

#[test]
fn old_rows_hold_every_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    // As an app before the move stored it: no workspace named.
    h.push(vec![
        json!({"id": n(1), "base_version": 0, "version": 1, "deleted": false,
                       "ciphertext": b64(b"old")}),
    ]);
    assert_eq!(h.register(W, &WorkspaceKey::generate()).0, 200);
    h.push(vec![key_item(W)]);
    assert_eq!(
        h.done(W),
        json!({"workspace_moved": false, "account_moved": false, "left": 1})
    );
}

#[test]
fn the_account_moves_with_its_last_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let w2 = n(0xa2);
    for ws in [W, w2] {
        assert_eq!(h.register(ws, &WorkspaceKey::generate()).0, 200);
        h.push(vec![key_item(ws)]);
    }
    let v = h.done(W);
    assert_eq!(
        (&v["workspace_moved"], &v["account_moved"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(h.done(w2)["account_moved"], true);
}

#[test]
fn the_first_device_wins() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let (a, b) = (WorkspaceKey::generate(), WorkspaceKey::generate());
    assert_eq!(h.register(W, &a).0, 200);
    let (st, v) = h.register(W, &b);
    assert_eq!((st, code(&v)), (409, "workspace_taken"));
    assert_eq!(v["key_fp"], a.fingerprint());
    assert_eq!(h.register(W, &a).0, 200);
    assert_eq!(h.list()["workspaces"][0]["key_fp"], a.fingerprint());
}

#[test]
fn a_lost_key_file_needs_one_hand_over() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let h = hub(dir.path(), &secret);
    let k = WorkspaceKey::generate();
    assert_eq!(h.register(W, &k).0, 200);
    h.push(vec![key_item(W), item(n(1), W, "workspace", 0)]);
    assert_eq!(h.done(W)["account_moved"], true);
    let before = h.pull();
    let new = b64(&[7; 32]);
    let h = h.restart(dir.path(), &secret, &[("OPNTERM_SESSIONS_KEY", &new)]);
    let row = h.list()["workspaces"][0].clone();
    assert_eq!(row["server_can_open"], false);
    let (st, row) = h.register(W, &k);
    assert_eq!((st, &row["server_can_open"]), (200, &json!(true)));
    // Still moved, and no item was sealed again.
    assert_eq!(row["state"], "moved");
    assert_eq!(h.pull(), before);
}

#[test]
fn rotation_reseals_workspace_keys() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let h = hub(dir.path(), &secret);
    let k = WorkspaceKey::generate();
    assert_eq!(h.register(W, &k).0, 200);
    let (old, new) = (sessions_key(&secret), b64(&[7; 32]));
    let h = h.restart(
        dir.path(),
        &secret,
        &[
            ("OPNTERM_SESSIONS_KEY", &new),
            ("OPNTERM_SESSIONS_KEY_PREVIOUS", &old),
        ],
    );
    assert_eq!(h.sessions_key(), public_key(&[7; 32]));
    let v = h.list();
    assert_eq!(v["workspaces"][0]["server_can_open"], true);
    assert_eq!(v["workspaces"][0]["key_fp"], k.fingerprint());
    // The old key is not needed any more.
    let h = h.restart(dir.path(), &secret, &[("OPNTERM_SESSIONS_KEY", &new)]);
    assert_eq!(h.list()["workspaces"][0]["server_can_open"], true);
}

#[test]
fn a_key_sealed_to_another_server_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let k = WorkspaceKey::generate();
    let sealed = seal_workspace_key(&public_key(&[7; 32]), h.user, W, k.as_bytes()).unwrap();
    let (st, v) = h.put(W, &json!({"key_fp": k.fingerprint(), "sealed": sealed}));
    assert_eq!((st, code(&v)), (409, "sessions_key_changed"));
}

#[test]
fn a_key_that_is_not_what_it_says_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let k = WorkspaceKey::generate();
    let sealed = seal_workspace_key(&h.sessions_key(), h.user, W, k.as_bytes()).unwrap();
    let other = WorkspaceKey::generate().fingerprint();
    let (st, v) = h.put(W, &json!({"key_fp": other, "sealed": sealed}));
    assert_eq!((st, code(&v)), (400, "bad_request"));
    let mut broken = serde_json::to_value(&sealed).unwrap();
    broken["sealed"] = json!(b64(&[0; 72]));
    let (st, v) = h.put(W, &json!({"key_fp": k.fingerprint(), "sealed": broken}));
    assert_eq!((st, code(&v)), (400, "bad_request"));
    // The account's look is not a workspace to hand over.
    let look = opnterm_core::look::account_look_workspace(opnterm_core::ids::AccountId(h.user));
    let (st, v) = h.register(look.0, &k);
    assert_eq!((st, code(&v)), (400, "bad_request"));
    assert_eq!(h.list()["workspaces"], json!([]));
}

#[test]
fn someone_elses_workspace_key_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let k = WorkspaceKey::generate();
    for (user, ws) in [(n(5), W), (h.user, n(6))] {
        let sealed = seal_workspace_key(&h.sessions_key(), user, ws, k.as_bytes()).unwrap();
        let (st, v) = h.put(W, &json!({"key_fp": k.fingerprint(), "sealed": sealed}));
        assert_eq!((st, code(&v)), (403, "forbidden"));
    }
    // Each account sees only its own.
    assert_eq!(h.register(W, &k).0, 200);
    set_setting(dir.path(), "registration_open", "true");
    let b = Account::new("b@example.com");
    let (_, v) = h.s.post("/v1/register", &b.register_body(None, None));
    let (st, v) = h.s.get_auth(WORKSPACES, &access(&v));
    assert_eq!((st, &v["workspaces"]), (200, &json!([])));
    assert_eq!(h.s.get_auth(WORKSPACES, "").0, 401);
}

#[test]
fn deleting_a_workspace_keeps_only_its_marker() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let w2 = n(0xa2);
    for ws in [W, w2] {
        assert_eq!(h.register(ws, &WorkspaceKey::generate()).0, 200);
        h.push(vec![key_item(ws)]);
    }
    h.push(vec![
        item(n(1), W, "workspace", 0),
        item(n(2), W, "workspace", 0),
        item(n(3), W, "workspace", 0),
        item(n(4), w2, "workspace", 0),
    ]);
    assert_eq!(h.delete(W).0, 409);
    assert_eq!(h.pull().len(), 6);
    h.push(vec![marker(W)]);
    assert_eq!(h.delete(W).0, 200);
    let left = h.pull();
    let of_w: Vec<&Value> = left.iter().filter(|i| i["workspace"] == json!(W)).collect();
    assert_eq!(of_w.len(), 1);
    assert_eq!(of_w[0]["id"], json!(workspace_info_id(WorkspaceId(W))));
    assert_eq!(left.len(), 3);
    let rows = h.list()["workspaces"].clone();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["id"], json!(w2));
    // A retry after a lost answer is fine; an unknown workspace is not.
    assert_eq!(h.delete(W).0, 200);
    assert_eq!(h.delete(n(9)).0, 404);
}

#[test]
fn the_admin_list_shows_who_is_moved() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let moved = || {
        let (st, v) = h.s.get_auth("/v1/admin/users", &h.at);
        assert_eq!(st, 200, "{v}");
        v["users"][0]["moved"].clone()
    };
    assert_eq!(moved(), false);
    assert_eq!(h.register(W, &WorkspaceKey::generate()).0, 200);
    h.push(vec![key_item(W)]);
    h.done(W);
    assert_eq!(moved(), true);
}

#[test]
fn an_unlocked_app_moves_an_account_end_to_end() {
    use opnterm_core::store::RECORD_FORMAT;
    use opnterm_sync::envelope::{ItemKey, open_with, seal};
    use opnterm_sync::hub_move::{HubNet, Move, MoveInput, MoveNet, MoveState, delete_workspace};
    use opnterm_sync::*;
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let ws = WorkspaceId(W);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let addr = ServerAddress::parse(&h.s.base).unwrap();
    let client =
        ServerClient::new(HttpTransport::new(&addr, false).unwrap()).with_kdf_floor(client_kdf());
    let me = match rt
        .block_on(sign_in(&client, &h.admin.email, PASSWORD, "Mac"))
        .unwrap()
    {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("{other:?}"),
    };
    let (vault, shared) = (me.vault, SharedSession::new(me.session));
    // What an app from before the move stored.
    let env = |kind: &str, payload: Value| Envelope {
        workspace: W,
        kind: kind.into(),
        format: RECORD_FORMAT,
        deleted: false,
        updated_at_ms: 1,
        payload: Some(payload),
    };
    let old = |id: Uuid, e: &Envelope| {
        json!({"id": id, "base_version": 0, "version": 1, "deleted": false,
                   "ciphertext": b64(&seal(&vault, id, 1, e))})
    };
    let info = env("workspace_info", json!({"name": "Lab"}));
    let host = env("host", json!({"name": "web"}));
    h.push(vec![old(workspace_info_id(ws), &info), old(n(1), &host)]);

    let mut m = Move::new(MoveInput {
        user: h.user,
        pinned: None,
        server_workspaces: vec![ws],
        keys: Default::default(),
    });
    let net = HubNet {
        client: &client,
        shared: &shared,
    };
    let report = loop {
        match m.next(&vault).unwrap() {
            MoveState::Send(r) => {
                let resp = rt.block_on(net.send(r)).unwrap();
                m.handle(&vault, resp).unwrap();
            }
            MoveState::NeedsConfirm { fingerprint } => {
                assert_eq!(fingerprint, pin::fingerprint(&h.sessions_key()));
                m.confirm(true);
            }
            MoveState::Finished(r) => break r,
        }
    };
    assert!(report.moved, "{report:?}");
    let v = h.list();
    assert_eq!(v["moved"], true);
    assert_eq!(v["workspaces"][0]["state"], "moved");
    let (_, key, _) = &report.new_keys[0];
    let got = h
        .pull()
        .into_iter()
        .find(|i| i["id"] == json!(n(1)))
        .unwrap();
    assert_eq!(
        (&got["seal"], &got["version"]),
        (&json!("workspace"), &json!(2))
    );
    let k = ItemKey::Workspace(W, key);
    let opened = open_with(k, n(1), 2, &unb64(&got["ciphertext"])).unwrap();
    assert_eq!(opened, host);

    // Its deletion, once the marker is there.
    let e = rt
        .block_on(delete_workspace(&client, &shared, W))
        .unwrap_err();
    assert!(matches!(e, SyncError::Api(_)), "{e:?}");
    let mut m = item(workspace_info_id(ws), W, "account", 2);
    m["deleted"] = json!(true);
    h.push(vec![m]);
    rt.block_on(delete_workspace(&client, &shared, W)).unwrap();
    assert_eq!(h.list()["workspaces"], json!([]));
    assert_eq!(h.pull().len(), 1);
}

/// Hands `ws` over and files `envs` in it, sealed with its key. The server
/// is told each belongs to `ws`, whatever it says inside.
fn moved_with(h: &Hub, ws: Uuid, envs: &[(Uuid, opnterm_sync::Envelope)]) {
    let k = WorkspaceKey::generate();
    assert_eq!(h.register(ws, &k).0, 200);
    let mut items = vec![key_item(ws)];
    items.extend(envs.iter().map(|(id, e)| {
        let ct = k.encrypt_item(*id, 1, ws, &serde_json::to_vec(e).unwrap());
        json!({"id": id, "base_version": 0, "version": 1, "deleted": false,
               "ciphertext": b64(&ct), "workspace": ws, "seal": "workspace"})
    }));
    h.push(items);
    h.done(ws);
}

fn env(ws: Uuid, kind: &str, payload: impl serde::Serialize) -> opnterm_sync::Envelope {
    opnterm_sync::Envelope {
        workspace: ws,
        kind: kind.into(),
        format: opnterm_core::store::RECORD_FORMAT,
        deleted: false,
        updated_at_ms: 1,
        payload: Some(serde_json::to_value(payload).unwrap()),
    }
}

/// A workspace "Lab" with one SSH host, 127.0.0.1, that signs in as `ops`.
/// The relay's policy refuses that address by default, so a start on it
/// connects nowhere.
fn lab(ws: Uuid) -> (Uuid, Vec<(Uuid, opnterm_sync::Envelope)>) {
    use opnterm_core::model::*;
    let w = WorkspaceId(ws);
    let cred = Credential {
        id: opnterm_core::ids::CredentialId::new(),
        workspace: w,
        name: "ops login".into(),
        username: "ops".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: "pw-made-up-1".into(),
        },
        notes: String::new(),
    };
    let mut host = Host {
        id: opnterm_core::ids::HostId::new(),
        workspace: w,
        folder: None,
        name: "web".into(),
        protocol: Protocol::Ssh,
        address: "127.0.0.1".into(),
        port: None,
        order_key: opnterm_core::order::OrderKey::first(),
        settings: HostSettings::default(),
    };
    host.settings.credential = CredentialChoice::Saved(cred.id);
    let envs = vec![
        (
            workspace_info_id(w),
            env(ws, "workspace_info", json!({"name": "Lab"})),
        ),
        (cred.id.0, env(ws, "credential", &cred)),
        (host.id.0, env(ws, "host", &host)),
    ];
    (host.id.0, envs)
}

/// A start that got as far as the host's address, which is refused.
const READ: (u16, &str) = (403, "relay_refused");

/// Starts a session on `host`: how far it gets shows what the server read.
fn start(h: &Hub, at: &str, host: Uuid) -> (u16, Value) {
    let body = json!({"host": host, "kind": "terminal"});
    h.s.post_auth("/v1/server-sessions/start", at, &body)
}

#[test]
fn the_server_reads_a_moved_host() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let h = hub(dir.path(), &secret);
    let (host, envs) = lab(W);
    moved_with(&h, W, &envs);
    let (st, v) = start(&h, &h.at, host);
    assert_eq!((st, code(&v)), READ, "{v}");
    let (st, v) = start(&h, &h.at, n(9));
    assert_eq!((st, code(&v)), (404, "not_found"));

    // What is kept in memory follows the account's changes.
    let mut gone = item(host, W, "workspace", 1);
    gone["deleted"] = json!(true);
    let h = h.restart(dir.path(), &secret, &[]);
    let (st, v) = start(&h, &h.at, host);
    assert_eq!((st, code(&v)), READ, "{v}");
    h.push(vec![gone]);
    assert_eq!(start(&h, &h.at, host).0, 404);
}

#[test]
fn another_accounts_host_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let (host, envs) = lab(W);
    moved_with(&h, W, &envs);
    set_setting(dir.path(), "registration_open", "true");
    let b = Account::new("b@example.com");
    let (_, v) = h.s.post("/v1/register", &b.register_body(None, None));
    let (st, v) = start(&h, &access(&v), host);
    assert_eq!((st, code(&v)), (403, "not_moved"));
}

#[test]
fn an_item_filed_under_another_workspace_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let (host, mut envs) = lab(W);
    let (stray, other) = lab(n(0xa2));
    envs.extend(other);
    moved_with(&h, W, &envs);
    let (st, v) = start(&h, &h.at, host);
    assert_eq!((st, code(&v)), READ, "{v}");
    let (st, v) = start(&h, &h.at, stray);
    assert_eq!((st, code(&v)), (404, "not_found"));
}

#[test]
fn an_unmoved_account_is_told_to_unlock() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let (st, v) = start(&h, &h.at, n(1));
    assert_eq!((st, code(&v)), (403, "not_moved"));
    assert_eq!(v["message"], opnterm_proto::hub::NOT_MOVED);
}

#[test]
fn a_host_the_server_cant_run_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let (host, mut envs) = lab(W);
    // Its credential is gone.
    envs.remove(1);
    moved_with(&h, W, &envs);
    let (st, v) = start(&h, &h.at, host);
    assert_eq!((st, code(&v)), (403, "forbidden"));
    assert_eq!(v["message"], "the saved credential of web is missing");
}

#[test]
fn nothing_readable_reaches_disk_or_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), &random_secret());
    let (host, envs) = lab(W);
    moved_with(&h, W, &envs);
    let (st, v) = start(&h, &h.at, host);
    assert_eq!((st, code(&v)), READ, "{v}");
    let lines = h.s.lines.clone();
    assert_eq!(h.s.stop().code(), Some(0));
    let log = lines.lock().unwrap().join("\n");
    assert!(log.contains("moved"), "the log is the server's: {log}");
    for needle in ["pw-made-up-1", "ops login"] {
        assert!(!log.contains(needle), "{needle} is in the log");
        for f in std::fs::read_dir(dir.path()).unwrap() {
            let f = f.unwrap().path();
            if f.is_dir() {
                continue;
            }
            let data = std::fs::read(&f).unwrap();
            assert!(
                !data.windows(needle.len()).any(|w| w == needle.as_bytes()),
                "{needle} found in clear in {}",
                f.display()
            );
        }
    }
}
