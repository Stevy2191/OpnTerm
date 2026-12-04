// SPDX-License-Identifier: AGPL-3.0-or-later
//! Network discovery on the server (0.4.2, part 4): who may scan, the
//! relay's rules and the size limit, a scan of this machine followed to
//! the end and remembered (new, known, changed and gone), Shared
//! inventory, scheduled scans, the passive capture without NET_RAW, and
//! the admin's log.
mod common;

use common::*;
use serde_json::{Value, json};
use std::net::TcpListener;
use std::time::{Duration, Instant};

const ALLOW_HERE: (&str, &str) = ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32");

fn user_id(reg: &Value) -> String {
    reg["user"]["id"].as_str().unwrap().to_string()
}

/// A member who joined with an invite: (access token, id).
fn member(s: &Server, dir: &std::path::Path, email: &str) -> (String, String) {
    let token = format!("invite-{email}");
    insert_invite(dir, &token, now() + 3600);
    let (st, v) = s.post(
        "/v1/register",
        &Account::new(email).register_body(None, Some(&token)),
    );
    assert_eq!(st, 200, "{v}");
    (access(&v), user_id(&v))
}

fn allow(s: &Server, admin: &str, user: &str, allowed: bool) {
    let (st, v) = s.put_auth(
        &format!("/v1/admin/users/{user}/discovery"),
        admin,
        &json!({"allowed": allowed}),
    );
    assert_eq!(st, 200, "{v}");
}

fn settings(s: &Server, admin: &str, enabled: bool, shared: bool, scheduled: bool) {
    let (st, v) = s.put_auth(
        "/v1/admin/settings",
        admin,
        &json!({"registration_open": false, "require_2fa": false,
                "discovery": {"enabled": enabled, "shared_inventory": shared,
                              "scheduled_scans": scheduled}}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        v["discovery"],
        json!({"enabled": enabled, "shared_inventory": shared, "scheduled_scans": scheduled})
    );
}

fn start(s: &Server, token: &str, targets: &str, ports: &str) -> (u16, Value) {
    s.post_auth(
        "/v1/discovery/scans",
        token,
        &json!({"targets": targets, "ports": ports}),
    )
}

/// Follows a scan to its end; returns its last events and every device
/// seen on the way.
fn follow(s: &Server, token: &str, id: &str) -> (Value, Vec<Value>) {
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut after = 0;
    let mut seen = Vec::new();
    loop {
        let (st, v) = s.get_auth(&format!("/v1/discovery/scans/{id}?after={after}"), token);
        assert_eq!(st, 200, "{v}");
        seen.extend(v["devices"].as_array().unwrap().iter().cloned());
        after = v["next"].as_u64().unwrap();
        if v["info"]["state"] != "running" {
            assert!(v["result"].is_object(), "{v}");
            return (v, seen);
        }
        assert!(Instant::now() < deadline, "the scan did not finish: {v}");
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn scan(s: &Server, token: &str, ports: &str) -> Value {
    let (st, v) = start(s, token, "127.0.0.1", ports);
    assert_eq!(st, 200, "{v}");
    let (end, _) = follow(s, token, v["id"].as_str().unwrap());
    assert_eq!(end["info"]["state"], "finished", "{end}");
    end
}

fn here(end: &Value) -> Value {
    end["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["addr"] == "127.0.0.1")
        .cloned()
        .unwrap_or_else(|| panic!("127.0.0.1 not found: {end}"))
}

fn networks(s: &Server, token: &str) -> Vec<Value> {
    let (st, v) = s.get_auth("/v1/discovery/networks", token);
    assert_eq!(st, 200, "{v}");
    v["networks"].as_array().unwrap().clone()
}

#[test]
fn who_may_use_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin(dir.path());
    let a = access(&reg);
    let (m, mid) = member(&s, dir.path(), "member@example.com");

    let (st, v) = s.get_auth("/v1/discovery", &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["allowed"], true, "{v}");
    assert_eq!(v["network"], "bridge");
    assert_eq!(v["max_addresses"], 1024);
    assert!(v["interfaces"].is_array());

    // A member needs Allow discovery.
    let (_, v) = s.get_auth("/v1/discovery", &m);
    assert_eq!(v["allowed"], false, "{v}");
    assert!(
        v["why_not"].as_str().unwrap().contains("not allowed"),
        "{v}"
    );
    let (st, v) = start(&s, &m, "10.0.0.1", "22");
    assert_eq!((st, v["code"].as_str()), (403, Some("forbidden")), "{v}");
    let (st, _) = s.get_auth("/v1/discovery/networks", &m);
    assert_eq!(st, 403);
    let (_, users) = s.get_auth("/v1/admin/users", &a);
    let row = |id: &str| {
        users["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["id"] == id)
            .cloned()
            .unwrap()
    };
    assert_eq!(row(&mid)["discovery"], false);
    allow(&s, &a, &mid, true);
    let (_, users) = s.get_auth("/v1/admin/users", &a);
    assert_eq!(
        users["users"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["id"] == mid)
            .unwrap()["discovery"],
        true
    );
    let (_, v) = s.get_auth("/v1/discovery", &m);
    assert_eq!(v["allowed"], true, "{v}");
    // Only admins allow it.
    let (st, _) = s.put_auth(
        &format!("/v1/admin/users/{mid}/discovery"),
        &m,
        &json!({"allowed": true}),
    );
    assert_eq!(st, 403);

    // An admin turns discovery off: nobody may scan, admins included.
    let (_, v) = s.get_auth("/v1/admin/settings", &a);
    assert_eq!(
        v["discovery"],
        json!({"enabled": true, "shared_inventory": false, "scheduled_scans": false})
    );
    settings(&s, &a, false, false, false);
    for t in [&a, &m] {
        let (_, v) = s.get_auth("/v1/discovery", t);
        assert_eq!(v["allowed"], false, "{v}");
        assert!(
            v["why_not"]
                .as_str()
                .unwrap()
                .contains("turned network discovery off")
        );
        let (st, _) = start(&s, t, "10.0.0.1", "22");
        assert_eq!(st, 403);
    }
    settings(&s, &a, true, false, false);

    // A disabled account is refused before anything else.
    let (st, v) = s.post_auth(
        &format!("/v1/admin/users/{mid}/disable"),
        &a,
        &json!({"disabled": true}),
    );
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.get_auth("/v1/discovery", &m);
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("account_disabled")),
        "{v}"
    );
}

#[test]
fn the_servers_env_can_turn_discovery_off() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[("OPNTERM_DISCOVERY", "false")]);
    let a = access(&reg);
    let (_, v) = s.get_auth("/v1/discovery", &a);
    assert_eq!(v["allowed"], false, "{v}");
    assert!(
        v["why_not"].as_str().unwrap().contains("OPNTERM_DISCOVERY"),
        "{v}"
    );
    assert_eq!(v["interfaces"], json!([]));
    let (st, _) = start(&s, &a, "10.0.0.1", "22");
    assert_eq!(st, 403);
}

#[test]
fn the_relay_rules_and_the_size_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[("OPNTERM_DISCOVERY_MAX_ADDRESSES", "16")]);
    let a = access(&reg);
    // This machine itself: the relay never connects there.
    let (st, v) = start(&s, &a, "127.0.0.1", "22");
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("relay_refused")),
        "{v}"
    );
    let (st, v) = start(&s, &a, "169.254.169.254", "80");
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("relay_refused")),
        "{v}"
    );
    // Too many addresses.
    let (st, v) = start(&s, &a, "10.0.0.0/24", "22");
    assert_eq!(st, 400, "{v}");
    assert!(v["message"].as_str().unwrap().contains("at most 16"), "{v}");
    // Not addresses, not ports.
    let (st, v) = start(&s, &a, "the whole internet", "22");
    assert_eq!(st, 400, "{v}");
    let (st, v) = start(&s, &a, "10.0.0.1", "99999");
    assert_eq!(st, 400, "{v}");
    let (st, v) = s.get_auth(
        "/v1/discovery/scans/00000000-0000-0000-0000-000000000000?after=0",
        &a,
    );
    assert_eq!(st, 404, "{v}");
}

#[test]
fn ports_the_relay_refuses_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(
        dir.path(),
        &[ALLOW_HERE, ("OPNTERM_RELAY_PORTS", "2200-2299")],
    );
    let a = access(&reg);
    let (st, v) = start(&s, &a, "127.0.0.1", "80, 443");
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("relay_refused")),
        "{v}"
    );
    // Of a range, only what the relay allows.
    let (st, v) = start(&s, &a, "127.0.0.1-127.0.0.4", "2222");
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        (v["total"].as_u64(), v["left_out"].as_u64()),
        (Some(1), Some(3))
    );
    follow(&s, &a, v["id"].as_str().unwrap());
}

/// A scan of this machine, followed and remembered; then again, with a
/// port opened and one closed, and a remembered device that is gone.
#[test]
fn a_scan_is_followed_and_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE]);
    let a = access(&reg);
    let one = TcpListener::bind("127.0.0.1:0").unwrap();
    let p1 = one.local_addr().unwrap().port();

    let (st, v) = start(&s, &a, "127.0.0.1", &p1.to_string());
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        (v["total"].as_u64(), v["left_out"].as_u64()),
        (Some(1), Some(0))
    );
    let id = v["id"].as_str().unwrap().to_string();
    // One scan at a time per account.
    let (st, busy) = start(&s, &a, "127.0.0.1", &p1.to_string());
    if st != 200 {
        assert!(
            busy["message"]
                .as_str()
                .unwrap()
                .contains("already running"),
            "{busy}"
        );
    }
    let (end, seen) = follow(&s, &a, &id);
    assert!(seen.iter().any(|d| d["addr"] == "127.0.0.1"), "{seen:?}");
    assert_eq!(end["info"]["state"], "finished", "{end}");
    let d = here(&end);
    assert!(
        d["open_ports"].as_array().unwrap().contains(&json!(p1)),
        "{d}"
    );
    assert_eq!(d["status"], "new", "{d}");
    let key = d["key"].as_str().unwrap().to_string();
    let net = d["network"].as_i64().unwrap();
    assert_eq!(
        end["result"]["summary"],
        json!(["First scan of this network: 1 device remembered"])
    );
    assert_eq!(end["result"]["networks"], json!([net]));
    // Nothing new after the end.
    let (_, again) = s.get_auth(
        &format!("/v1/discovery/scans/{id}?after={}", end["next"]),
        &a,
    );
    assert_eq!(again["devices"], json!([]), "{again}");

    let nets = networks(&s, &a);
    assert_eq!(nets.len(), 1, "{nets:?}");
    assert_eq!(nets[0]["subnet"], "127.0.0.0/24");
    assert_eq!(nets[0]["devices"], 1);
    assert_eq!(nets[0]["mine"], true);

    // Again: known, nothing changed.
    let end = scan(&s, &a, &p1.to_string());
    assert_eq!(here(&end)["status"], "known", "{end}");
    assert_eq!(
        end["result"]["summary"],
        json!(["No changes since the last scan"])
    );

    // The user's name and type for it, and a name for the network.
    let path = opnterm_proto::paths::discovery_device(net, &key);
    let (st, v) = s.put_auth(
        &path,
        &a,
        &json!({"name": "This server", "kind": "linux_server", "notes": "the test"}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(
        (v["user_name"].as_str(), v["kind"].as_str()),
        (Some("This server"), Some("linux_server"))
    );
    let (st, _) = s.put_auth(&path, &a, &json!({"kind": "toaster"}));
    assert_eq!(st, 400);
    let (st, v) = s.put_auth(
        &format!("/v1/discovery/networks/{net}"),
        &a,
        &json!({"name": "Loopback"}),
    );
    assert_eq!((st, v["name"].as_str()), (200, Some("Loopback")), "{v}");

    // A device remembered at this address under its MAC: this scan, which
    // finds the address without one, leaves it gone.
    {
        let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c.execute(
            "INSERT INTO discovery_devices (network, key, record, detail) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                net,
                "mac/a4:83:e7:01:02:03",
                json!({"first_seen": 1, "last_seen": 2, "mac": "a4:83:e7:01:02:03",
                       "ips": [{"ip": "127.0.0.1", "first_seen": 1, "last_seen": 2}]})
                .to_string(),
                json!({"addr": "127.0.0.1", "mac": "a4:83:e7:01:02:03"}).to_string()
            ],
        )
        .unwrap();
    }

    // A port opened, one closed.
    let two = TcpListener::bind("127.0.0.1:0").unwrap();
    let p2 = two.local_addr().unwrap().port();
    drop(one);
    let end = scan(&s, &a, &format!("{p1}, {p2}"));
    let d = here(&end);
    assert_eq!(d["status"], "changed", "{d}");
    let changes: Vec<String> = d["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect();
    assert!(
        changes.contains(&format!("Port {p2} opened")),
        "{changes:?}"
    );
    assert!(
        changes.contains(&format!("Port {p1} closed")),
        "{changes:?}"
    );
    // The user's name stays.
    assert_eq!(d["user_name"], "This server", "{d}");
    let gone = end["result"]["gone"].as_array().unwrap();
    assert_eq!(gone.len(), 1, "{end}");
    assert_eq!(
        (gone[0]["status"].as_str(), gone[0]["answering"].as_bool()),
        (Some("gone"), Some(false))
    );
    assert_eq!(end["result"]["summary"], json!(["1 changed, 1 gone"]));
    let (st, v) = s.get_auth(&format!("/v1/discovery/networks/{net}"), &a);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["network"]["name"], "Loopback");
    let devices = v["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 2, "{v}");
    assert!(devices.iter().any(|d| d["status"] == "gone"));

    // Forget the gone one, then the network.
    let (st, _) = s.delete_auth(
        &opnterm_proto::paths::discovery_device(net, "mac/a4:83:e7:01:02:03"),
        &a,
    );
    assert_eq!(st, 200);
    let (st, _) = s.delete_auth(&format!("/v1/discovery/networks/{net}"), &a);
    assert_eq!(st, 200);
    assert!(networks(&s, &a).is_empty());

    // The log: who scanned what, and how many were found; admins only.
    let (st, log) = s.get_auth("/v1/admin/discovery/log", &a);
    assert_eq!(st, 200, "{log}");
    let entries = log["entries"].as_array().unwrap();
    assert!(entries.len() >= 3, "{log}");
    assert_eq!(entries[0]["email"], "admin@example.com");
    assert_eq!(entries[0]["targets"], "127.0.0.1");
    assert_eq!(entries[0]["found"], 1);
    assert_eq!(entries[0]["outcome"], "finished");
    assert_eq!(entries[0]["scheduled"], false);
    let text = log.to_string();
    assert!(!text.contains("This server"), "names stay out of the log");
}

/// Networks belong to their scanner; admins see everyone's; with Shared
/// inventory on, everyone allowed sees and adds to all of them.
#[test]
fn shared_inventory() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE]);
    let a = access(&reg);
    let (m1, id1) = member(&s, dir.path(), "one@example.com");
    let (m2, id2) = member(&s, dir.path(), "two@example.com");
    allow(&s, &a, &id1, true);
    allow(&s, &a, &id2, true);
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port().to_string();

    let end = scan(&s, &m1, &port);
    let net = here(&end)["network"].as_i64().unwrap();
    assert_eq!(networks(&s, &m1).len(), 1);
    assert!(networks(&s, &m2).is_empty());
    let seen_by_admin = networks(&s, &a);
    assert_eq!(seen_by_admin.len(), 1);
    assert_eq!(
        (
            seen_by_admin[0]["email"].as_str(),
            seen_by_admin[0]["mine"].as_bool()
        ),
        (Some("one@example.com"), Some(false))
    );
    let (st, _) = s.get_auth(&format!("/v1/discovery/networks/{net}"), &m2);
    assert_eq!(st, 404);
    let (st, _) = s.delete_auth(&format!("/v1/discovery/networks/{net}"), &m2);
    assert_eq!(st, 404);
    // Without Shared inventory, the second member's scan is their own.
    let end = scan(&s, &m2, &port);
    let own = here(&end)["network"].as_i64().unwrap();
    assert_ne!(own, net);
    let (st, _) = s.delete_auth(&format!("/v1/discovery/networks/{own}"), &m2);
    assert_eq!(st, 200);

    settings(&s, &a, true, true, false);
    let seen = networks(&s, &m2);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0]["email"], "one@example.com");
    // Their scan adds to the one inventory.
    let end = scan(&s, &m2, &port);
    assert_eq!(here(&end)["network"].as_i64(), Some(net));
    assert_eq!(here(&end)["status"], "known");
    assert_eq!(networks(&s, &a).len(), 1);
    // And the scans are seen by everyone allowed.
    let (_, list) = s.get_auth("/v1/discovery/scans", &m1);
    assert!(
        list["scans"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["email"] == "two@example.com"),
        "{list}"
    );
    // Taking discovery away: the member sees nothing more.
    allow(&s, &a, &id2, false);
    let (st, _) = s.get_auth("/v1/discovery/networks", &m2);
    assert_eq!(st, 403);
}

#[test]
fn scheduled_scans() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE]);
    let a = access(&reg);
    let body = json!({"targets": "127.0.0.1", "ports": "22", "every_minutes": 60, "enabled": true});
    // Off until an admin turns them on.
    let (st, v) = s.post_auth("/v1/discovery/schedules", &a, &body);
    assert_eq!(st, 403, "{v}");
    settings(&s, &a, true, false, true);
    let (st, v) = s.post_auth(
        "/v1/discovery/schedules",
        &a,
        &json!({"targets": "127.0.0.1", "every_minutes": 5, "enabled": true}),
    );
    assert_eq!(st, 400, "{v}");
    let (st, v) = s.post_auth("/v1/discovery/schedules", &a, &body);
    assert_eq!(st, 200, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    assert!(v["next_run_ms"].as_i64().unwrap() > now() * 1000);
    // Turned off: no next run.
    let (st, v) = s.put_auth(
        &format!("/v1/discovery/schedules/{id}"),
        &a,
        &json!({"targets": "127.0.0.1", "ports": "22", "every_minutes": 60, "enabled": false}),
    );
    assert_eq!(st, 200, "{v}");
    assert!(v.get("next_run_ms").is_none(), "{v}");
    let (st, v) = s.put_auth(&format!("/v1/discovery/schedules/{id}"), &a, &body);
    assert_eq!(st, 200, "{v}");

    // Due now: the scheduler starts it (it looks every 30 seconds).
    {
        let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c.execute("UPDATE discovery_schedules SET next_run = 0", [])
            .unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(90);
    let scan = loop {
        let (_, list) = s.get_auth("/v1/discovery/scans", &a);
        if let Some(x) = list["scans"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["scheduled"] == true)
        {
            break x.clone();
        }
        assert!(Instant::now() < deadline, "the schedule did not run");
        std::thread::sleep(Duration::from_millis(500));
    };
    follow(&s, &a, scan["id"].as_str().unwrap());
    let (_, list) = s.get_auth("/v1/discovery/schedules", &a);
    let sch = &list["schedules"][0];
    assert!(sch["last_run_ms"].is_i64(), "{list}");
    assert!(
        sch["next_run_ms"].as_i64().unwrap() > now() * 1000,
        "{list}"
    );
    let (_, log) = s.get_auth("/v1/admin/discovery/log", &a);
    assert_eq!(log["entries"][0]["scheduled"], true, "{log}");

    let (st, _) = s.delete_auth(&format!("/v1/discovery/schedules/{id}"), &a);
    assert_eq!(st, 200);
    let (_, list) = s.get_auth("/v1/discovery/schedules", &a);
    assert_eq!(list["schedules"], json!([]));
}

/// With host networking and capture asked for, the helper needs NET_RAW:
/// without it, capture shows as off and the server says why.
#[test]
fn capture_is_off_without_net_raw() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(
        dir.path(),
        &[
            ("OPNTERM_DISCOVERY_NETWORK", "host"),
            ("OPNTERM_DISCOVERY_CAPTURE", "true"),
        ],
    );
    let a = access(&reg);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let out = s.output();
        // Run as root (or with NET_RAW): it captures, and that is all.
        if out.iter().any(|l| l.contains("capture is running")) {
            let (_, v) = s.get_auth("/v1/discovery", &a);
            assert_eq!(v["capture"], true, "{v}");
            return;
        }
        if out.iter().any(|l| l.contains("passive capture stopped")) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no word from the capture: {:?}",
            s.output()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let (_, v) = s.get_auth("/v1/discovery", &a);
    assert_eq!(v["network"], "host");
    assert_eq!(v["capture"], false, "{v}");
    assert!(
        s.output().iter().any(|l| l.contains("NET_RAW")),
        "{:?}",
        s.output()
    );
}
