// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared workspaces (#131, piece 2): sharing one, who may do what, and what
//! someone who left or was removed can still do.
mod common;

use common::moved::{Moved, env, snippet};
use common::*;
use opnterm_core::ids::WorkspaceId;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::workspace_key::workspace_key_id;
use opnterm_proto::hub::{SealedWorkspaceKey, open_workspace_key, seal_workspace_key};
use opnterm_proto::server_sessions::public_key;
use opnterm_proto::sharing::{LAST_OWNER, LAST_PRIVATE, READ_ONLY};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Someone signed in, with a private workspace and an identity key.
struct Person {
    at: String,
    id: Uuid,
    account: Account,
    secret: [u8; 32],
    private: Moved,
}

fn code(v: &Value) -> &str {
    v["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no error code in {v}"))
}

fn person(s: &Server, registered: Value, account: Account, secret: u8) -> Person {
    let at = access(&registered);
    let id = registered["user"]["id"].as_str().unwrap().parse().unwrap();
    let secret = [secret; 32];
    let (st, v) = s.put_auth(
        "/v1/identity",
        &at,
        &json!({"public_key": b64(&public_key(&secret)), "sealed": b64(&[1; 72])}),
    );
    assert_eq!(st, 200, "{v}");
    Person {
        private: Moved::new(s, &at, id),
        at,
        id,
        account,
        secret,
    }
}

fn member(s: &Server, dir: &Path, name: &str, secret: u8) -> Person {
    insert_invite(dir, name, now() + 3600);
    let account = Account::new(&format!("{name}@example.com"));
    let (st, v) = s.post("/v1/register", &account.register_body(None, Some(name)));
    assert_eq!(st, 200, "{v}");
    person(s, v, account, secret)
}

/// Ann with a second workspace "Lab" to share, and Ben.
struct World {
    s: Server,
    ann: Person,
    ben: Person,
    lab: Moved,
}

fn world_env(dir: &Path, extra: &[(&str, &str)]) -> World {
    let (s, account, v) = with_admin_env(dir, extra);
    let ann = person(&s, v, account, 11);
    let ben = member(&s, dir, "ben", 22);
    let lab = Moved::new(&s, &ann.at, ann.id);
    World { s, ann, ben, lab }
}

fn world(dir: &Path) -> World {
    world_env(dir, &[])
}

impl World {
    fn path(&self, rest: &str) -> String {
        format!("/v1/workspaces/{}{rest}", self.lab.ws)
    }

    fn invite(&self, by: &Person, name: &str, role: &str) -> (u16, Value) {
        self.s.post_auth(
            &self.path("/invites"),
            &by.at,
            &json!({"name": name, "role": role}),
        )
    }

    fn shared(&self, p: &Person) -> Value {
        let (st, v) = self.s.get_auth("/v1/shared", &p.at);
        assert_eq!(st, 200, "{v}");
        v
    }

    fn answer(&self, p: &Person, yes: bool) -> (u16, Value) {
        let v = self.shared(p);
        let id = v["invitations"][0]["id"].as_str().expect("an invitation");
        let what = if yes { "accept" } else { "decline" };
        self.s
            .post_auth(&format!("/v1/invitations/{id}/{what}"), &p.at, &json!({}))
    }

    fn join(&self, p: &Person, name: &str, role: &str) -> Value {
        let (st, v) = self.invite(&self.ann, name, role);
        assert_eq!(st, 200, "{v}");
        let (st, v) = self.answer(p, true);
        assert_eq!(st, 200, "{v}");
        v
    }

    fn pull(&self, p: &Person, since: u64) -> (u16, Value) {
        self.s
            .get_auth(&self.path(&format!("/items?since={since}")), &p.at)
    }

    fn push(&self, p: &Person, items: Vec<Value>) -> (u16, Value) {
        self.s.post_auth(
            &self.path("/items"),
            &p.at,
            &json!({"key_fp": self.lab.key.fingerprint(), "items": items}),
        )
    }

    fn members(&self, p: &Person) -> Value {
        let (st, v) = self.s.get_auth(&self.path("/members"), &p.at);
        assert_eq!(st, 200, "{v}");
        v
    }

    fn remove(&self, by: &Person, whom: Uuid) -> (u16, Value) {
        self.s
            .delete_auth(&self.path(&format!("/members/{whom}")), &by.at)
    }

    fn set_role(&self, by: &Person, whom: Uuid, role: &str) -> (u16, Value) {
        self.s.put_auth(
            &self.path(&format!("/members/{whom}")),
            &by.at,
            &json!({ "role": role }),
        )
    }

    fn titles(&self, p: &Person) -> String {
        self.s.get_auth("/v1/notices", &p.at).1.to_string()
    }
}

fn item(w: &Moved, id: Uuid, base: u64) -> Value {
    let e = env(w.ws, "snippet", snippet(w.ws, "uptime", "uptime"));
    let ct = w
        .key
        .encrypt_item(id, base + 1, w.ws, &serde_json::to_vec(&e).unwrap());
    json!({"id": id, "base_version": base, "version": base + 1, "deleted": false,
           "ciphertext": b64(&ct), "workspace": w.ws, "seal": "workspace"})
}

fn ids(pulled: &Value) -> Vec<Uuid> {
    pulled["page"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn a_member_gets_the_key_and_the_items_as_they_were() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    let one = w.lab.snippet(&w.s, &w.ann.at, "one", "uptime");
    let before = w.s.get_auth("/v1/sync/items?since=0", &w.ann.at).1;
    assert_eq!(w.invite(&w.ann, "Ben", "editor").0, 200);
    // Shared from the first invitation on, Ben not in it yet.
    let mine = w.shared(&w.ann);
    assert_eq!(mine["workspaces"][0]["role"], "owner");
    assert_eq!(w.pull(&w.ben, 0).0, 404);
    let asked = w.shared(&w.ben);
    assert_eq!(asked["workspaces"], json!([]));
    assert_eq!(asked["invitations"][0]["name"], "Lab");
    assert_eq!(asked["invitations"][0]["role"], "editor");
    assert!(w.titles(&w.ben).contains("invites you"));

    let (st, v) = w.answer(&w.ben, true);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["workspace"]["members"], 2);
    let sealed: SealedWorkspaceKey = serde_json::from_value(v["sealed"].clone()).unwrap();
    assert_eq!(sealed.user, w.ben.id);
    let key = open_workspace_key(&w.ben.secret, &sealed).unwrap();
    assert_eq!(key.as_slice(), w.lab.key.as_bytes());
    assert!(open_workspace_key(&w.ann.secret, &sealed).is_err());

    // The same bytes and versions as in Ann's account before.
    let (st, got) = w.pull(&w.ben, 0);
    assert_eq!(st, 200, "{got}");
    assert!(ids(&got).contains(&one));
    for i in got["page"]["items"].as_array().unwrap() {
        let was = before["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["id"] == i["id"])
            .unwrap();
        assert_eq!(
            (&was["ciphertext"], &was["version"]),
            (&i["ciphertext"], &i["version"])
        );
    }
    assert_eq!(got["changed_by"][one.to_string()], w.ann.id.to_string());
    // Of them, only the key stays in Ann's account.
    let after = w.s.get_auth("/v1/sync/items?since=0", &w.ann.at).1;
    let left: Vec<&Value> = after["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["workspace"] == w.lab.ws.to_string())
        .map(|i| &i["id"])
        .collect();
    assert_eq!(left, [&json!(workspace_key_id(WorkspaceId(w.lab.ws)))]);
}

#[test]
fn two_people_change_the_same_items() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    w.join(&w.ben, "ben@example.com", "editor");
    let at = w.pull(&w.ben, 0).1["page"]["server_revision"]
        .as_u64()
        .unwrap();
    let id = Uuid::from_u128(5);
    let (st, v) = w.push(&w.ben, vec![item(&w.lab, id, 0)]);
    assert_eq!((st, &v["results"][0]["status"]), (200, &json!("accepted")));
    let got = w.pull(&w.ann, at).1;
    assert_eq!(ids(&got), [id]);
    assert_eq!(got["changed_by"][id.to_string()], w.ben.id.to_string());
    // Ann's change on a version that is not the latest is a conflict.
    let v = w.push(&w.ann, vec![item(&w.lab, id, 7)]).1;
    assert_eq!(v["results"][0]["status"], "conflict");
    assert_eq!(v["results"][0]["current"]["version"], 1);
    let v = w.push(&w.ann, vec![item(&w.lab, id, 1)]).1;
    assert_eq!(v["results"][0]["status"], "accepted");
    // Page by page.
    let (_, v) = w.s.get_auth(&w.path("/items?since=0&limit=1"), &w.ben.at);
    assert_eq!(v["page"]["has_more"], true);
    assert_eq!(ids(&v).len(), 1);
}

#[test]
fn what_is_refused_in_a_shared_store() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    w.join(&w.ben, "ben", "editor");
    let id = Uuid::from_u128(5);
    let ws = WorkspaceId(w.lab.ws);
    let mut account = item(&w.lab, id, 0);
    account["seal"] = json!("account");
    let mut elsewhere = item(&w.lab, id, 0);
    elsewhere["workspace"] = json!(w.ben.private.ws);
    let mut name_gone = item(&w.lab, workspace_info_id(ws), 1);
    name_gone["deleted"] = json!(true);
    let bad = vec![
        account,
        elsewhere,
        name_gone,
        item(&w.lab, workspace_key_id(ws), 0),
    ];
    let v = w.push(&w.ann, bad).1;
    for r in v["results"].as_array().unwrap() {
        assert_eq!(r["code"], "bad_request", "{v}");
    }
    // Sealed with a key that is not the workspace's.
    let (st, v) = w.s.post_auth(
        &w.path("/items"),
        &w.ann.at,
        &json!({"key_fp": "wk:00", "items": []}),
    );
    assert_eq!((st, code(&v)), (409, "workspace_taken"));
    // A device of Ann's that does not know yet pushes to her account, or
    // hands the workspace over as her own.
    let v =
        w.s.post_auth(
            "/v1/sync/items",
            &w.ann.at,
            &json!({"items": [item(&w.lab, id, 0)]}),
        )
        .1;
    assert_eq!(v["results"][0]["code"], "workspace_shared", "{v}");
    assert!(w.shared(&w.ann)["gone"].as_array().unwrap().is_empty());
}

#[test]
fn a_user_reads_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    w.join(&w.ben, "ben", "user");
    assert_eq!(w.pull(&w.ben, 0).0, 200);
    let (st, v) = w.push(&w.ben, vec![item(&w.lab, Uuid::from_u128(5), 0)]);
    assert_eq!((st, code(&v)), (403, "forbidden"));
    assert_eq!(v["message"], READ_ONLY);
    assert_eq!(w.invite(&w.ben, "carl", "user").0, 403);
    assert_eq!(w.set_role(&w.ben, w.ben.id, "owner").0, 403);
    assert_eq!(w.remove(&w.ben, w.ann.id).0, 403);
    assert_eq!(w.s.delete_auth(&w.path(""), &w.ben.at).0, 403);
    assert_eq!(w.s.get_auth(&w.path("/log"), &w.ben.at).0, 403);
    // An Editor changes items, not members.
    assert_eq!(w.set_role(&w.ann, w.ben.id, "editor").0, 200);
    let (st, _) = w.push(&w.ben, vec![item(&w.lab, Uuid::from_u128(5), 0)]);
    assert_eq!(st, 200);
    assert_eq!(w.invite(&w.ben, "carl", "user").0, 403);
    assert_eq!(w.members(&w.ben)["invites"], json!([]));
}

#[test]
fn someone_who_is_not_a_member_finds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    let carl = member(&w.s, dir.path(), "carl", 33);
    w.join(&w.ben, "ben", "editor");
    for rest in ["/items?since=0", "/members", "/key", "/log"] {
        let (st, v) = w.s.get_auth(&w.path(rest), &carl.at);
        assert_eq!((st, code(&v)), (404, "not_found"), "{rest}");
    }
    assert_eq!(w.push(&carl, vec![]).0, 404);
    assert_eq!(w.invite(&carl, "ben", "user").0, 404);
    assert_eq!(w.remove(&carl, w.ben.id).0, 404);
    assert_eq!(w.s.delete_auth(&w.path(""), &carl.at).0, 404);
    // Another's invitation.
    assert_eq!(w.invite(&w.ann, "carl", "user").0, 200);
    let id = w.shared(&carl)["invitations"][0]["id"].clone();
    let path = format!("/v1/invitations/{}/accept", id.as_str().unwrap());
    assert_eq!(w.s.post_auth(&path, &w.ben.at, &json!({})).0, 404);
    // Taking the id for a workspace of their own.
    let to: [u8; 32] = unb64(&w.s.get_auth("/v1/workspaces", &carl.at).1["sessions_key"])
        .try_into()
        .unwrap();
    let k = &w.lab.key;
    let sealed = seal_workspace_key(&to, carl.id, w.lab.ws, k.as_bytes()).unwrap();
    let (st, v) = w.s.put_auth(
        &w.path(""),
        &carl.at,
        &json!({"key_fp": k.fingerprint(), "sealed": sealed}),
    );
    assert_eq!((st, code(&v)), (409, "workspace_shared"));
}

#[test]
fn an_unknown_name_looks_like_any_other() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    let known = w.invite(&w.ann, "ben", "user");
    let unknown = w.invite(&w.ann, "nobody", "user");
    assert_eq!(known, unknown);
    let list = w.members(&w.ann);
    let names: Vec<&str> = list["invites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["ben", "nobody"]);
    // Asked again with another role: one invitation, the newer.
    assert_eq!(w.invite(&w.ann, "ben", "editor").0, 200);
    let v = w.shared(&w.ben);
    assert_eq!(v["invitations"].as_array().unwrap().len(), 1);
    assert_eq!(v["invitations"][0]["role"], "editor");
    // Taken back.
    let id = w.members(&w.ann)["invites"][0]["id"].clone();
    let path = w.path(&format!("/invites/{}", id.as_str().unwrap()));
    assert_eq!(w.s.delete_auth(&path, &w.ann.at).0, 200);
    assert_eq!(w.shared(&w.ben)["invitations"], json!([]));
    // And too many of them.
    let sent: Vec<u16> = (0..40)
        .map(|_| w.invite(&w.ann, "nobody", "user").0)
        .collect();
    assert_eq!((sent[0], sent[39]), (200, 429));
}

#[test]
fn declining_joins_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    assert_eq!(w.invite(&w.ann, "ben", "user").0, 200);
    assert_eq!(w.answer(&w.ben, false).0, 200);
    let v = w.shared(&w.ben);
    assert_eq!(
        (&v["invitations"], &v["workspaces"]),
        (&json!([]), &json!([]))
    );
    assert_eq!(w.pull(&w.ben, 0).0, 404);
}

#[test]
fn the_only_private_workspace_stays_private() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    let (st, v) = w.s.post_auth(
        &format!("/v1/workspaces/{}/invites", w.ben.private.ws),
        &w.ben.at,
        &json!({"name": "carl", "role": "user"}),
    );
    assert_eq!((st, &v["message"]), (400, &json!(LAST_PRIVATE)));
    assert_eq!(w.shared(&w.ben)["workspaces"], json!([]));
}

#[test]
fn removed_means_nothing_more() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    w.join(&w.ben, "ben", "editor");
    // Ben's app keeps the key for his other devices.
    let mut kept = item(&w.lab, workspace_key_id(WorkspaceId(w.lab.ws)), 0);
    kept["seal"] = json!("account");
    moved::push(&w.s, &w.ben.at, vec![kept]);
    assert_eq!(w.remove(&w.ann, w.ben.id).0, 200);
    for rest in ["/items?since=0", "/members", "/key"] {
        assert_eq!(w.s.get_auth(&w.path(rest), &w.ben.at).0, 404, "{rest}");
    }
    let v = w.shared(&w.ben);
    assert_eq!(v["workspaces"], json!([]));
    assert_eq!(
        v["gone"],
        json!([{"workspace": w.lab.ws, "why": "removed"}])
    );
    let own = w.s.get_auth("/v1/sync/items?since=0", &w.ben.at).1;
    assert!(!own.to_string().contains(&w.lab.ws.to_string()));
    assert!(w.titles(&w.ben).contains("removed you"));
    // Invited again, it is not gone any more.
    w.join(&w.ben, "ben", "user");
    assert_eq!(w.shared(&w.ben)["gone"], json!([]));
    // Leaving says so.
    assert_eq!(w.remove(&w.ben, w.ben.id).0, 200);
    assert_eq!(w.shared(&w.ben)["gone"][0]["why"], "left");
    let log = w.s.get_auth(&w.path("/log"), &w.ann.at).1;
    let events: Vec<&str> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert_eq!(
        events,
        [
            "left", "joined", "invited", "removed", "joined", "invited", "shared"
        ]
    );
}

#[test]
fn there_is_always_an_owner() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    w.join(&w.ben, "ben", "user");
    let last = |(st, v): (u16, Value)| {
        assert_eq!((st, &v["message"]), (400, &json!(LAST_OWNER)));
    };
    last(w.remove(&w.ann, w.ann.id));
    last(w.set_role(&w.ann, w.ann.id, "editor"));
    assert_eq!(w.set_role(&w.ann, w.ben.id, "owner").0, 200);
    assert_eq!(w.remove(&w.ann, w.ann.id).0, 200);
    assert_eq!(w.members(&w.ben)["members"].as_array().unwrap().len(), 1);
}

#[test]
fn an_admin_names_an_owner_only_when_none_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    // Ann, the admin, hands the workspace to Ben and Carl and leaves.
    let carl = member(&w.s, dir.path(), "carl", 33);
    w.join(&w.ben, "ben", "owner");
    w.join(&carl, "carl", "user");
    assert_eq!(w.remove(&w.ann, w.ann.id).0, 200);
    let orphans = || w.s.get_auth("/v1/admin/orphans", &w.ann.at);
    assert_eq!(orphans().1, json!({"workspaces": []}));
    let path = format!("/v1/admin/orphans/{}", w.lab.ws);
    let name = |who: Uuid| w.s.post_auth(&path, &w.ann.at, &json!({ "user": who }));
    assert_eq!(name(carl.id).0, 404);
    assert_eq!(w.s.get_auth("/v1/admin/orphans", &carl.at).0, 403);
    let (st, v) = w.s.post_auth(
        &format!("/v1/admin/users/{}/disable", w.ben.id),
        &w.ann.at,
        &json!({"disabled": true}),
    );
    assert_eq!(st, 200, "{v}");
    let v = orphans().1;
    assert_eq!(v["workspaces"][0]["id"], w.lab.ws.to_string());
    assert!(!v.to_string().contains("Lab"));
    assert_eq!(name(w.ben.id).0, 400);
    assert_eq!(name(w.ann.id).0, 400);
    assert_eq!(name(carl.id).0, 200);
    assert_eq!(w.members(&carl)["role"], "owner");
    // The admin is no member by that.
    assert_eq!(w.pull(&w.ann, 0).0, 404);
}

#[test]
fn an_owner_deletes_it_for_everyone() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    w.join(&w.ben, "ben", "editor");
    assert_eq!(w.s.delete_auth(&w.path(""), &w.ann.at).0, 200);
    for p in [&w.ann, &w.ben] {
        let v = w.shared(p);
        assert_eq!(v["workspaces"], json!([]));
        assert_eq!(v["gone"][0]["why"], "deleted");
        assert_eq!(w.pull(p, 0).0, 404);
    }
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    for t in ["shared_items", "workspace_members", "workspace_log"] {
        let n: i64 = c
            .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "{t}");
    }
}

#[test]
fn a_member_hands_the_key_over_again() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path());
    w.join(&w.ben, "ben", "editor");
    let World {
        s,
        ann,
        mut ben,
        lab,
    } = w;
    s.stop();
    let new = b64(&[7; 32]);
    let s = Server::start_with(
        dir.path(),
        &random_secret(),
        &[("OPNTERM_SESSIONS_KEY", &new)],
    );
    let (st, v) = s.post("/v1/login", &ben.account.login_body());
    assert_eq!(st, 200, "{v}");
    ben.at = access(&v);
    let w = World { s, ann, ben, lab };
    assert_eq!(w.shared(&w.ben)["workspaces"][0]["server_can_open"], false);
    assert_eq!(w.s.get_auth(&w.path("/key"), &w.ben.at).0, 403);
    // Items still sync meanwhile.
    assert_eq!(w.pull(&w.ben, 0).0, 200);
    w.lab.register(&w.s, &w.ben.at, w.ben.id);
    assert_eq!(w.shared(&w.ben)["workspaces"][0]["server_can_open"], true);
    assert_eq!(w.s.get_auth(&w.path("/key"), &w.ben.at).0, 200);
}

#[test]
fn members_open_sessions_until_they_are_removed() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = ssh_host::SshHost::start();
    let w = world_env(dir.path(), &[("OPNTERM_RELAY_ALLOW", "127.0.0.1/32")]);
    let host = w.lab.ssh(&w.s, &w.ann.at, ssh.port);
    w.lab.trust(&w.s, &w.ann.at, ssh.port, &ssh.fingerprint);
    let start = |p: &Person| {
        w.s.post_auth(
            "/v1/server-sessions/start",
            &p.at,
            &json!({"host": host, "kind": "terminal"}),
        )
    };
    assert_eq!(start(&w.ben).0, 404);
    w.join(&w.ben, "ben", "user");
    for p in [&w.ben, &w.ann] {
        let (st, v) = start(p);
        assert_eq!((st, &v["status"]), (200, &json!("started")), "{v}");
    }
    let running = |p: &Person| {
        let v = w.s.get_auth("/v1/server-sessions/running", &p.at).1;
        v["sessions"].as_array().unwrap().len()
    };
    assert_eq!((running(&w.ben), running(&w.ann)), (1, 1));
    assert_eq!(w.remove(&w.ann, w.ben.id).0, 200);
    assert_eq!((running(&w.ben), running(&w.ann)), (0, 1));
    assert_eq!(start(&w.ben).0, 404);
}

// ----- What the server does by itself -----

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Answers every connection with what it sends.
fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut c.try_clone().unwrap(), &mut &c);
            });
        }
    });
    port
}

fn echoes(port: u16) -> bool {
    let Ok(mut c) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut back = [0u8; 5];
    c.write_all(b"hello").is_ok() && c.read_exact(&mut back).is_ok() && &back == b"hello"
}

/// Ann's Lab with a host the server signs in to, checks every second, and
/// on which every command but the check fails when it is `false`.
struct Work {
    w: World,
    host: Uuid,
    say: Uuid,
    _ssh: ssh_host::SshHost,
}

fn work_world(dir: &Path, ports: &str) -> Work {
    let ssh = ssh_host::SshHost::with_replies(|c| match c {
        "true" => ("fine\n".into(), 0),
        "false" => (String::new(), 1),
        _ => ("@@uptime\n100.0 1.0\n@@df\n@@end\n".into(), 0),
    });
    let w = world_env(
        dir,
        &[
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
            ("OPNTERM_TUNNELS_LOOPBACK_ONLY", "true"),
            ("OPNTERM_TUNNELS_PORTS", ports),
            ("OPNTERM_TEST_LEVEL2_TICK_SECS", "1"),
        ],
    );
    let (s, at) = (&w.s, &w.ann.at);
    w.lab.trust(s, at, ssh.port, &ssh.fingerprint);
    let host = w.lab.ssh(s, at, ssh.port);
    let say = w.lab.snippet(s, at, "Say", "true");
    Work {
        w,
        host,
        say,
        _ssh: ssh,
    }
}

impl Work {
    fn schedule(&self, p: &Person, snippet: Uuid) -> (u16, Value) {
        self.w.s.post_auth(
            "/v1/server-sessions/schedules",
            &p.at,
            &json!({"host": self.host, "snippet": snippet,
                    "schedule": {"every": "interval", "minutes": 60}, "enabled": true}),
        )
    }

    fn run(&self, p: &Person, id: &str) -> (u16, Value) {
        let path = format!("/v1/server-sessions/schedules/{id}/run");
        self.w.s.post_auth(&path, &p.at, &json!({}))
    }

    fn runs(&self, p: &Person, id: &str) -> usize {
        let path = format!("/v1/server-sessions/schedules/{id}/runs");
        let (st, v) = self.w.s.get_auth(&path, &p.at);
        assert_eq!(st, 200, "{v}");
        v["runs"].as_array().unwrap().len()
    }

    fn tunnel(&self, p: &Person, to: &[u16]) -> (u16, Value) {
        let to: Vec<Value> = to
            .iter()
            .map(|p| json!({"to_host": "127.0.0.1", "to_port": p}))
            .collect();
        self.w.s.put_auth(
            &format!("/v1/server-sessions/tunnels/{}", self.host),
            &p.at,
            &json!({ "forwards": to }),
        )
    }

    fn list(&self, p: &Person, what: &str) -> Vec<Value> {
        let (st, v) = self
            .w
            .s
            .get_auth(&format!("/v1/server-sessions/{what}"), &p.at);
        assert_eq!(st, 200, "{v}");
        v[what].as_array().unwrap().clone()
    }

    fn samples(&self, p: &Person) -> usize {
        let path = format!("/v1/metrics/{}?since=0", self.host);
        let (_, v) = self.w.s.get_auth(&path, &p.at);
        v["samples"].as_array().unwrap().len()
    }
}

#[test]
fn a_workspaces_work_is_everyones_and_outlives_its_maker() {
    let dir = tempfile::tempdir().unwrap();
    let k = work_world(dir.path(), "21410-21412");
    let (w, ann, ben) = (&k.w, &k.w.ann, &k.w.ben);
    let to = echo_server();
    // Made while it was still Ann's own.
    let (st, v) = k.tunnel(ann, &[to]);
    assert_eq!(st, 200, "{v}");
    let port = v["tunnels"][0]["port"].as_u64().unwrap() as u16;
    let (st, v) = k.schedule(ann, k.say);
    assert_eq!(st, 200, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    wait_for("the tunnel", || echoes(port));

    w.join(ben, "ben", "user");
    wait_for("the tunnel as the workspace's", || echoes(port));
    for p in [ann, ben] {
        assert_eq!(k.list(p, "tunnels").len(), 1);
        assert_eq!(k.list(p, "schedules")[0]["name"], "Say");
    }
    // A User runs what is there, and changes nothing.
    assert_eq!(k.run(ben, &id).0, 200);
    wait_for("the run", || k.runs(ben, &id) == 1);
    assert_eq!(k.runs(ann, &id), 1);
    let path = format!("/v1/server-sessions/schedules/{id}");
    let body = json!({"host": k.host, "snippet": k.say, "enabled": false,
                      "schedule": {"every": "interval", "minutes": 60}});
    for (st, v) in [
        k.schedule(ben, k.say),
        w.s.put_auth(&path, &ben.at, &body),
        w.s.delete_auth(&path, &ben.at),
        k.tunnel(ben, &[to, 1]),
        k.tunnel(ben, &[]),
    ] {
        assert_eq!((st, v["message"].as_str()), (403, Some(READ_ONLY)), "{v}");
    }
    // An Editor does, but only with the workspace's own snippets.
    assert_eq!(w.set_role(ann, ben.id, "editor").0, 200);
    let own = ben.private.snippet(&w.s, &ben.at, "Mine", "true");
    let (st, v) = k.schedule(ben, own);
    assert_eq!(st, 400, "{v}");
    assert_eq!(k.schedule(ben, k.say).0, 200);
    assert_eq!(k.tunnel(ben, &[to]).0, 200);

    // Ann goes: her schedule and her tunnel stay.
    assert_eq!(w.set_role(ann, ben.id, "owner").0, 200);
    assert_eq!(w.remove(ann, ann.id).0, 200);
    assert_eq!(k.list(ann, "schedules").len(), 0);
    assert_eq!(k.list(ann, "tunnels").len(), 0);
    assert_eq!(k.run(ann, &id).0, 404);
    assert_eq!(k.tunnel(ann, &[]).1["tunnels"], json!([]));
    assert_eq!(k.list(ben, "schedules").len(), 2);
    assert_eq!(k.list(ben, "tunnels").len(), 1);
    wait_for("the tunnel without Ann", || echoes(port));
    let past = "UPDATE scheduled_snippets SET next_run = 1 WHERE id = ?1";
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c.execute(past, [&id]).unwrap();
    wait_for("the due run", || k.runs(ben, &id) == 2);

    // Deleted with the workspace.
    assert_eq!(w.s.delete_auth(&w.path(""), &ben.at).0, 200);
    wait_for("the tunnel to stop", || !echoes(port));
    for t in ["server_tunnels", "scheduled_snippets", "snippet_runs"] {
        let n: i64 = c
            .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "{t}");
    }
}

#[test]
fn metrics_are_collected_once_and_seen_by_members() {
    let dir = tempfile::tempdir().unwrap();
    let k = work_world(dir.path(), "21413-21413");
    let (w, ann) = (&k.w, &k.w.ann);
    let mut h = common::moved::host(
        w.lab.ws,
        "watched",
        opnterm_core::model::Protocol::Telnet,
        "127.0.0.1",
        echo_server(),
    );
    h.settings.metrics = opnterm_core::model::Inheritable::Value(true);
    let k = Work {
        host: w.lab.put_host(&w.s, &ann.at, &h),
        ..k
    };
    let (w, ann, ben) = (&k.w, &k.w.ann, &k.w.ben);
    wait_for("a check", || k.samples(ann) > 0);
    assert_eq!(k.samples(ben), 0);
    w.join(ben, "ben", "user");
    // With what was collected before.
    assert!(k.samples(ben) > 0);
    let had = k.samples(ann);
    wait_for("the next checks", || k.samples(ann) > had);
    let (_, v) = w.s.get_auth("/v1/metrics", &ben.at);
    let hosts = v["hosts"].as_array().unwrap();
    let seen = hosts.iter().any(|h| h["latest"]["host"] == json!(k.host));
    assert!(seen, "{v}");
    let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
    let own = || -> i64 {
        let sql = "SELECT COUNT(*) FROM metrics_samples WHERE workspace IS NULL";
        c.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    // A check that ran while she shared it may still have been hers.
    let (hers, had) = (own(), k.samples(ann));
    wait_for("two more checks", || k.samples(ann) > had + 1);
    assert_eq!(own(), hers, "checked for Ann too");
    assert_eq!(w.remove(ann, ben.id).0, 200);
    assert_eq!(k.samples(ben), 0);
}

#[test]
fn owners_and_editors_are_told_unless_they_say_no() {
    let dir = tempfile::tempdir().unwrap();
    let k = work_world(dir.path(), "21414-21414");
    let (w, ann, ben) = (&k.w, &k.w.ann, &k.w.ben);
    let cleo = member(&w.s, dir.path(), "cleo", 33);
    let bad = w.lab.snippet(&w.s, &ann.at, "Bad", "false");
    w.join(ben, "ben", "editor");
    w.join(&cleo, "cleo", "user");
    let (_, v) = k.schedule(ann, bad);
    let id = v["id"].as_str().unwrap().to_string();
    let told = |p: &Person| w.titles(p).matches("Bad").count();
    assert_eq!(k.run(ann, &id).0, 200);
    wait_for("the notice", || told(ann) == 1);
    assert_eq!((told(ben), told(&cleo)), (1, 0));
    let muted = |p: &Person| w.members(p)["muted"].as_bool().unwrap_or(false);
    assert!(!muted(ann));
    let off = json!({"on": false});
    let path = w.path("/notices");
    assert_eq!(w.s.put_auth(&path, &ann.at, &off).0, 200);
    assert_eq!((muted(ann), muted(ben)), (true, false));
    wait_for("the end of the first run", || k.run(ann, &id).0 == 200);
    wait_for("Ben's second notice", || told(ben) == 2);
    assert_eq!(told(ann), 1);
    let stranger = member(&w.s, dir.path(), "dora", 44);
    assert_eq!(w.s.put_auth(&path, &stranger.at, &off).0, 404);
}

#[test]
fn a_workspaces_schedule_is_held_by_the_servers_rules_only() {
    let dir = tempfile::tempdir().unwrap();
    let k = work_world(dir.path(), "21415-21415");
    let (w, ann, ben) = (&k.w, &k.w.ann, &k.w.ben);
    w.join(ben, "ben", "editor");
    let (_, v) = k.schedule(ben, k.say);
    let id = v["id"].as_str().unwrap().to_string();
    let rule = |by: &Person, owner: Option<Uuid>| {
        let id = Uuid::new_v4();
        let (st, v) = w.s.put_auth(
            &format!("/v1/approvals/rules/{id}"),
            &by.at,
            &json!({"id": id, "name": "Hold", "on": true, "order": 0, "owner": owner,
                    "kinds": ["schedule"], "risky_only": false, "scope": {"on": "all"},
                    "applies_to": [], "approvers": {"admins": true, "people": []},
                    "count": 1, "self_ok": false, "other_device": false, "wait_secs": 3600}),
        );
        assert_eq!(st, 200, "{v}");
    };
    // Ben's own rule holds what Ben does, not what the workspace does.
    rule(ben, Some(ben.id));
    assert_eq!(k.run(ben, &id).0, 200);
    wait_for("the run", || k.runs(ann, &id) == 1);
    // The server's does. Ben made it, so Ben is who asks.
    rule(ann, None);
    wait_for("the end of the first run", || k.run(ben, &id).0 == 200);
    let waiting = |p: &Person| {
        let v = w.s.get_auth("/v1/approvals/requests", &p.at).1;
        v["requests"].as_array().unwrap().clone()
    };
    wait_for("the request", || waiting(ann).len() == 1);
    assert_eq!(k.runs(ann, &id), 1);
    let q = waiting(ann)[0]["id"].as_str().unwrap().to_string();
    let path = format!("/v1/approvals/requests/{q}/vote");
    let (st, v) = w.s.post_auth(&path, &ann.at, &json!({"yes": true}));
    assert_eq!(st, 200, "{v}");
    wait_for("the approved run", || k.runs(ann, &id) == 2);
}
