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
#[cfg(debug_assertions)]
/// The server asks no gateway (a test seam: the machine's own gateways are
/// never asked by a test, nothing here sends SNMP to a real router).
const NO_ROUTERS: (&str, &str) = ("OPNTERM_TEST_DISCOVERY_ROUTERS", "");

#[cfg(debug_assertions)]
/// A fake SNMP agent on loopback answering `walk` to the community
/// "public"; its port. It runs until the test ends.
fn snmp_agent(walk: &'static str) -> u16 {
    use opnterm_scan::snmp::{agent::Agent, parse_walk_text};
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_nonblocking(true).unwrap();
    let port = sock.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let sock = tokio::net::UdpSocket::from_std(sock).unwrap();
            Agent::new(parse_walk_text(walk), Some("public".into()), None)
                .serve(sock)
                .await;
        });
    });
    port
}

#[cfg(debug_assertions)]
/// A router that answers, forwards, and knows the scanned address.
const ROUTER_WALK: &str = r#"
.1.3.6.1.2.1.1.1.0 = STRING: "Test router"
.1.3.6.1.2.1.4.1.0 = INTEGER: forwarding(1)
.1.3.6.1.2.1.4.35.1.4.4.1.4.127.0.0.1 = Hex-STRING: 24 A4 3C 0D 0E 0F
"#;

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
fn all_ports_scans_at_most_sixteen_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[]);
    let a = access(&reg);
    let msg =
        |n: usize| format!("All ports scans at most 16 addresses at a time; this range has {n}.");
    // Over the limit: refused before anything starts, whatever the page checked.
    let (st, v) = start(&s, &a, "10.0.0.0/24", "1-65535");
    assert_eq!(st, 400, "{v}");
    assert_eq!(v["message"].as_str(), Some(msg(254).as_str()), "{v}");
    let (st, v) = start(&s, &a, "10.0.0.1-10.0.0.17", "1-65535");
    assert_eq!(
        (st, v["message"].as_str()),
        (400, Some(msg(17).as_str())),
        "{v}"
    );
    // Any list of more than 1024 ports is an All ports scan.
    let (st, v) = start(&s, &a, "10.0.0.0/24", "1-2000");
    assert_eq!(
        (st, v["message"].as_str()),
        (400, Some(msg(254).as_str())),
        "{v}"
    );
    // Within it, the request is read as any other (the relay refuses this machine).
    let (st, v) = start(&s, &a, "127.0.0.1", "1-65535");
    assert_eq!(
        (st, v["code"].as_str()),
        (403, Some("relay_refused")),
        "{v}"
    );
    // A list of at most 1024 ports keeps the old size limit only.
    let (st, v) = start(&s, &a, "127.0.0.0/24", "1-1024");
    assert_ne!(v["message"].as_str(), Some(msg(254).as_str()), "{v} {st}");
    // A schedule keeps the 1024-port cap: a full scan is never repeated on a timer.
    let (st, v) = s.post_auth(
        "/v1/discovery/schedules",
        &a,
        &json!({"targets": "10.0.0.1", "ports": "1-65535", "every_minutes": 60, "enabled": true}),
    );
    assert_eq!(st, 400, "{v}");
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

/// The addresses checked reach the page as ranges, with the scan.
#[test]
fn checked_addresses_reach_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE]);
    let a = access(&reg);
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port().to_string();
    let end = scan(&s, &a, &port);
    assert_eq!(end["checked"], "127.0.0.1", "{end}");
    // Loopback is no interface's network, so the server is not "on" it
    // (the page then offers the router ask).
    assert_eq!(end["info"]["attached"], false, "{end}");
}

/// Asking the router again is for the scan's owner, on a finished scan.
#[cfg(debug_assertions)]
#[test]
fn asking_the_router_is_for_the_scans_owner() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE, NO_ROUTERS]);
    let a = access(&reg);
    let (m1, id1) = member(&s, dir.path(), "one@example.com");
    let (m2, id2) = member(&s, dir.path(), "two@example.com");
    allow(&s, &a, &id1, true);
    allow(&s, &a, &id2, true);
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port().to_string();
    // A port that accepts and says nothing keeps the scan running a while.
    let (st, v) = start(&s, &m1, "127.0.0.1", &port);
    assert_eq!(st, 200, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let path = format!("/v1/discovery/scans/{id}/snmp");
    let body = json!({"snmp_community": "public"});
    let (st, v) = s.post_auth(&path, &m1, &body);
    assert_eq!(st, 400, "a running scan is refused: {v}");
    let (end, _) = follow(&s, &m1, &id);
    assert_eq!(end["info"]["state"], "finished", "{end}");
    assert!(end["result"]["router_answered"].is_null(), "{end}");

    // Another account: not found, also with Shared inventory and an admin.
    let (st, _) = s.post_auth(&path, &m2, &body);
    assert_eq!(st, 404);
    settings(&s, &a, true, true, false);
    let (st, _) = s.post_auth(&path, &m2, &body);
    assert_eq!(st, 404);
    let (st, _) = s.post_auth(&path, &a, &body);
    assert_eq!(st, 404);
    // Unknown scans and a community too long or empty.
    let nil = "00000000-0000-0000-0000-000000000000";
    let (st, _) = s.post_auth(&format!("/v1/discovery/scans/{nil}/snmp"), &m1, &body);
    assert_eq!(st, 404);
    let (st, _) = s.post_auth(&path, &m1, &json!({"snmp_community": "x".repeat(65)}));
    assert_eq!(st, 400);
    let (st, _) = s.post_auth(&path, &m1, &json!({"snmp_community": "  "}));
    assert_eq!(st, 400);

    // The owner asks: the scan runs again, then finishes. No router was
    // asked (the server's gateways are set to none), so there is no answer
    // about one; and the scan is not made new: it was seen at the same times.
    let (_, first) = s.get_auth(&format!("/v1/discovery/scans/{id}"), &m1);
    let before = first.clone();
    let (st, v) = s.post_auth(&path, &m1, &body);
    assert_eq!((st, &v), (200, &json!({})), "{v}");
    let (end, _) = follow(&s, &m1, &id);
    assert_eq!(end["info"]["state"], "finished", "{end}");
    assert!(end["result"]["router_answered"].is_null(), "{end}");
    let (_, full) = s.get_auth(&format!("/v1/discovery/scans/{id}"), &m1);
    let (before, after) = (here(&before), here(&full));
    assert!(after["last_seen_ms"].as_i64() >= before["last_seen_ms"].as_i64());
    assert_eq!(after["first_seen_ms"], before["first_seen_ms"]);
    assert_eq!(after["status"], before["status"]);
    assert_eq!(after["network"], before["network"]);
    assert_eq!(end["result"]["summary"], first["result"]["summary"]);
    // Still the owner's, once more.
    let (st, _) = s.post_auth(&path, &m1, &body);
    assert_eq!(st, 200);
    follow(&s, &m1, &id);
}

/// The server asks its own gateways when the relay allows them: the
/// router answers, so the page is told so, and its table fills in the MAC.
/// The ask is in the admin's log.
#[cfg(debug_assertions)]
#[test]
fn an_allowed_gateway_answers() {
    let dir = tempfile::tempdir().unwrap();
    let port = snmp_agent(ROUTER_WALK).to_string();
    let (s, _admin, reg) = with_admin_env(
        dir.path(),
        &[
            ALLOW_HERE,
            ("OPNTERM_TEST_DISCOVERY_ROUTERS", "127.0.0.1"),
            ("OPNTERM_TEST_DISCOVERY_SNMP_PORT", &port),
        ],
    );
    let a = access(&reg);
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let tcp = l.local_addr().unwrap().port().to_string();
    let end = scan(&s, &a, &tcp);
    let id = end["info"]["id"].as_str().unwrap().to_string();
    let (st, v) = s.post_auth(
        &format!("/v1/discovery/scans/{id}/snmp"),
        &a,
        &json!({"snmp_community": "public"}),
    );
    assert_eq!(st, 200, "{v}");
    let (end, _) = follow(&s, &a, &id);
    assert_eq!(end["info"]["state"], "finished", "{end}");
    assert_eq!(end["result"]["router_answered"], true, "{end}");
    let (_, full) = s.get_auth(&format!("/v1/discovery/scans/{id}"), &a);
    let d = here(&full);
    // Whatever this machine told about itself (Bonjour, say), the router's
    // table is the better source.
    assert_eq!(d["mac"], "24:a4:3c:0d:0e:0f", "{d}");
    assert_eq!(d["mac_source"], "from the router's ARP table", "{d}");
    let (_, log) = s.get_auth("/v1/admin/discovery/log", &a);
    let outcomes: Vec<&str> = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["outcome"].as_str())
        .collect();
    assert!(outcomes.contains(&"asked over SNMP"), "{log}");
    assert!(!log.to_string().contains("public"), "{log}");
}

/// A gateway the relay refuses is not asked, and nothing is said about a
/// router; the same silent gateway, allowed, is asked and did not answer.
#[cfg(debug_assertions)]
#[test]
fn a_refused_gateway_is_not_asked() {
    // Bound and silent: it never answers.
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port().to_string();
    let run = |routers: &str| -> Value {
        let dir = tempfile::tempdir().unwrap();
        let (s, _admin, reg) = with_admin_env(
            dir.path(),
            &[
                ALLOW_HERE,
                ("OPNTERM_TEST_DISCOVERY_ROUTERS", routers),
                ("OPNTERM_TEST_DISCOVERY_SNMP_PORT", &port),
            ],
        );
        let a = access(&reg);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = l.local_addr().unwrap().port().to_string();
        let end = scan(&s, &a, &tcp);
        let id = end["info"]["id"].as_str().unwrap().to_string();
        let (st, v) = s.post_auth(
            &format!("/v1/discovery/scans/{id}/snmp"),
            &a,
            &json!({"snmp_community": "public"}),
        );
        assert_eq!(st, 200, "{v}");
        follow(&s, &a, &id).0
    };
    // 127.0.0.2 is not in the relay's allow list.
    let refused = run("127.0.0.2");
    assert!(refused["result"]["router_answered"].is_null(), "{refused}");
    let allowed = run("127.0.0.1");
    assert_eq!(allowed["result"]["router_answered"], false, "{allowed}");
}

/// The community string is used and forgotten.
/// The scan's own router step uses the seam too: with this machine as the
/// only gateway, 127.0.0.1 is a Router; with none, it is not. So the scan
/// never reads the real gateways while the seam is set.
#[cfg(debug_assertions)]
#[test]
fn the_scan_uses_the_routers_seam() {
    let kind_with = |routers: &str| -> Value {
        let dir = tempfile::tempdir().unwrap();
        let (s, _admin, reg) = with_admin_env(
            dir.path(),
            &[ALLOW_HERE, ("OPNTERM_TEST_DISCOVERY_ROUTERS", routers)],
        );
        let a = access(&reg);
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = l.local_addr().unwrap().port().to_string();
        let (st, v) = s.post_auth(
            "/v1/discovery/scans",
            &a,
            &json!({"targets": "127.0.0.1", "ports": tcp, "snmp_community": "zz-seam"}),
        );
        assert_eq!(st, 200, "{v}");
        let (end, _) = follow(&s, &a, v["id"].as_str().unwrap());
        here(&end)["kind"].clone()
    };
    assert_eq!(kind_with("127.0.0.1"), "router");
    assert_ne!(kind_with(""), "router");
}

#[cfg(debug_assertions)]
#[test]
fn the_community_is_not_in_the_answer_or_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE, NO_ROUTERS]);
    let a = access(&reg);
    let secret = "zz-community-9f3a1c";
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port().to_string();
    let (st, v) = s.post_auth(
        "/v1/discovery/scans",
        &a,
        &json!({"targets": "127.0.0.1", "ports": port, "snmp_community": secret}),
    );
    assert_eq!(st, 200, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let mut said = vec![v.to_string()];
    let (end, seen) = follow(&s, &a, &id);
    said.push(end.to_string());
    said.extend(seen.iter().map(Value::to_string));
    let path = format!("/v1/discovery/scans/{id}/snmp");
    let (st, v) = s.post_auth(&path, &a, &json!({"snmp_community": secret}));
    assert_eq!(st, 200, "{v}");
    said.push(v.to_string());
    let (end, _) = follow(&s, &a, &id);
    said.push(end.to_string());
    let (st, v) = s.post_auth(&path, &a, &json!({"snmp_community": secret.repeat(8)}));
    assert_eq!(st, 400);
    said.push(v.to_string());
    let (_, list) = s.get_auth("/v1/discovery/scans", &a);
    said.push(list.to_string());
    let (_, log) = s.get_auth("/v1/admin/discovery/log", &a);
    said.push(log.to_string());
    said.extend(s.output());
    assert!(
        said.iter().all(|t| !t.contains(secret)),
        "the community leaked: {said:?}"
    );
}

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
    // Linux says what is missing; elsewhere there is no capture at all.
    let why = if cfg!(target_os = "linux") {
        "NET_RAW"
    } else {
        "Linux only"
    };
    assert!(
        s.output().iter().any(|l| l.contains(why)),
        "{:?}",
        s.output()
    );
}

/// A remembered device's history comes with the inventory, and Wake is
/// refused without a MAC address, for an address the relay may not reach,
/// and for someone who may not see the network.
#[test]
fn history_and_wake() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE]);
    let a = access(&reg);
    let (m, mid) = member(&s, dir.path(), "member@example.com");
    let admin_id = user_id(&reg);
    let net: i64 = {
        let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c.execute(
            "INSERT INTO discovery_networks (owner, subnet, first_seen, last_seen)
             VALUES (?1, '127.0.0.0/24', 1, 2)",
            [&admin_id],
        )
        .unwrap();
        let net = c.last_insert_rowid();
        let add = |key: &str, record: Value, detail: Value| {
            c.execute(
                "INSERT INTO discovery_devices (network, key, record, detail) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![net, key, record.to_string(), detail.to_string()],
            )
            .unwrap();
        };
        // Moved from .9 to .1, renamed, and guessed as two types.
        add(
            "mac/a4:83:e7:01:02:03",
            json!({"first_seen": 1, "last_seen": 2, "mac": "a4:83:e7:01:02:03",
                   "name": "nas", "names": ["old-nas", "nas"],
                   "kinds": ["unknown", "nas"],
                   "ips": [{"ip": "127.0.0.9", "first_seen": 1, "last_seen": 1},
                           {"ip": "127.0.0.1", "first_seen": 2, "last_seen": 2}]}),
            json!({"addr": "127.0.0.1", "mac": "a4:83:e7:01:02:03", "kind": "nas", "status": "known"}),
        );
        add(
            "ip/127.0.0.2",
            json!({"first_seen": 1, "last_seen": 2,
                   "ips": [{"ip": "127.0.0.2", "first_seen": 1, "last_seen": 2}]}),
            json!({"addr": "127.0.0.2", "status": "known"}),
        );
        add(
            "mac/a4:83:e7:0a:0b:0c",
            json!({"first_seen": 1, "last_seen": 2, "mac": "a4:83:e7:0a:0b:0c",
                   "ips": [{"ip": "10.9.9.9", "first_seen": 1, "last_seen": 2}]}),
            json!({"addr": "10.9.9.9", "mac": "a4:83:e7:0a:0b:0c", "status": "known"}),
        );
        net
    };

    let (st, v) = s.get_auth(&format!("/v1/discovery/networks/{net}"), &a);
    assert_eq!(st, 200, "{v}");
    let nas = v["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["key"] == "mac/a4:83:e7:01:02:03")
        .cloned()
        .unwrap();
    assert_eq!(nas["addresses"], json!(["127.0.0.1", "127.0.0.9"]), "{nas}");
    assert_eq!(nas["other_names"], json!(["old-nas"]), "{nas}");
    assert_eq!(nas["kinds_seen"], json!(["nas", "unknown"]), "{nas}");
    let plain = v["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["key"] == "ip/127.0.0.2")
        .cloned()
        .unwrap();
    assert!(plain.get("addresses").is_none(), "{plain}");
    // An edit's answer has it too.
    let (st, v) = s.put_auth(
        &opnterm_proto::paths::discovery_device(net, "mac/a4:83:e7:01:02:03"),
        &a,
        &json!({"notes": "in the cupboard"}),
    );
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["other_names"], json!(["old-nas"]), "{v}");

    let wake = |token: &str, key: &str| {
        s.post_auth(
            &opnterm_proto::paths::discovery_device_wake(net, key),
            token,
            &json!({}),
        )
    };
    let (st, v) = wake(&a, "ip/127.0.0.2");
    assert_eq!(st, 400, "{v}");
    assert!(v["message"].as_str().unwrap().contains("MAC"), "{v}");
    let (st, v) = wake(&a, "mac/a4:83:e7:0a:0b:0c");
    assert_eq!((st, v["code"].as_str()), (403, Some("forbidden")), "{v}");
    let (st, _) = wake(&a, "mac/ff:ff:ff:ff:ff:ff");
    assert_eq!(st, 404);
    // A member: not allowed, then allowed but not their network.
    let (st, _) = wake(&m, "mac/a4:83:e7:01:02:03");
    assert_eq!(st, 403);
    allow(&s, &a, &mid, true);
    let (st, _) = wake(&m, "mac/a4:83:e7:01:02:03");
    assert_eq!(st, 404);
}

/// A pretend switch on a free UDP port of 127.0.0.1, answering v2c from a
/// recorded walk (crates/opnterm-scan/tests/walks); it stops with the
/// runtime.
fn fake_switch(walk: &str, community: &str) -> (tokio::runtime::Runtime, u16) {
    use opnterm_scan::snmp::{agent::Agent, parse_walk_text};
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let path = format!(
        "{}/../../crates/opnterm-scan/tests/walks/{walk}.walk",
        env!("CARGO_MANIFEST_DIR")
    );
    let w = parse_walk_text(&std::fs::read_to_string(path).unwrap());
    let sock = rt
        .block_on(tokio::net::UdpSocket::bind(("127.0.0.1", 0)))
        .unwrap();
    let port = sock.local_addr().unwrap().port();
    rt.spawn(Agent::new(w, Some(community.into()), None).serve(sock));
    (rt, port)
}

fn port_of<'a>(topo: &'a Value, switch: &str, port: &str) -> &'a Value {
    let sw = topo["switches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == switch)
        .unwrap_or_else(|| panic!("no switch {switch}: {topo}"));
    sw["ports"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == port)
        .unwrap_or_else(|| panic!("no port {port} on {switch}: {sw}"))
}

#[test]
fn switches_and_the_topology() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, reg) = with_admin_env(dir.path(), &[ALLOW_HERE]);
    let a = access(&reg);
    let (m, mid) = member(&s, dir.path(), "member@example.com");
    allow(&s, &a, &mid, true);
    let (_core_rt, core_port) = fake_switch("sw-core", "lab-ro");
    let (_access_rt, access_port) = fake_switch("sw-access", "lab-ro");
    let sw = |name: &str, port: u16, community: &str| {
        json!({"name": name, "address": "127.0.0.1", "port": port, "version": "v2c",
               "community": community})
    };

    // Only admins add switches; what they type is checked.
    let (st, _) = s.post_auth(
        "/v1/discovery/switches",
        &m,
        &sw("core", core_port, "lab-ro"),
    );
    assert_eq!(st, 403);
    let (st, v) = s.post_auth(
        "/v1/discovery/switches",
        &a,
        &json!({"name": "far", "address": "10.1.2.3", "version": "v2c", "community": "x"}),
    );
    assert_eq!(st, 403, "the relay's rules: {v}");
    let bad = [
        json!({"name": "x", "address": "127.0.0.1", "version": "v2c"}),
        json!({"name": "x", "address": "switch.lan", "version": "v2c", "community": "c"}),
        json!({"name": "x", "address": "127.0.0.1", "version": "v3", "v3_user": "u",
               "privacy": "aes", "privacy_password": "12345678"}),
        json!({"name": "x", "address": "127.0.0.1", "version": "v3", "v3_user": "u",
               "auth": "sha", "auth_password": "short"}),
        json!({"name": "x", "address": "127.0.0.1", "version": "v3", "v3_user": "u",
               "auth": "md5", "auth_password": "long enough"}),
    ];
    for b in bad {
        let (st, v) = s.post_auth("/v1/discovery/switches", &a, &b);
        assert_eq!(st, 400, "{b}: {v}");
    }

    // Saved, polled; the community never comes back.
    let (st, v) = s.post_auth(
        "/v1/discovery/switches",
        &a,
        &sw("core", core_port, "lab-ro"),
    );
    assert_eq!(st, 200, "{v}");
    assert!(!v.to_string().contains("lab-ro"), "{v}");
    let core = v["id"].as_str().unwrap().to_string();
    let (st, v) = s.post_auth(
        "/v1/discovery/switches",
        &a,
        &sw("access", access_port, "lab-ro"),
    );
    assert_eq!(st, 200, "{v}");
    let acc = v["id"].as_str().unwrap().to_string();
    for (id, name) in [(&core, "sw-core"), (&acc, "sw-access.example.net")] {
        let (st, v) = s.post_auth(&format!("/v1/discovery/switches/{id}/poll"), &a, &json!({}));
        assert_eq!(st, 200, "{v}");
        assert_eq!(v["sys_name"], name, "{v}");
        assert!(v["error"].is_null(), "{v}");
        assert!(v["last_poll_ms"].is_i64(), "{v}");
    }
    // Sealed at rest.
    {
        let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        let mut st = c.prepare("SELECT secret FROM discovery_switches").unwrap();
        let secrets: Vec<Vec<u8>> = st
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(secrets.len(), 2);
        for b in secrets {
            assert!(
                !b.windows(6).any(|w| w == b"lab-ro"),
                "a community in the clear"
            );
        }
    }
    // Members see the switches, without secrets.
    let (st, v) = s.get_auth("/v1/discovery/switches", &m);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["switches"].as_array().unwrap().len(), 2, "{v}");
    assert!(!v.to_string().contains("lab-ro"), "{v}");

    // The map: one link, each address on its port; an admin sees every
    // address.
    let (st, t) = s.get_auth("/v1/discovery/topology", &a);
    assert_eq!(st, 200, "{t}");
    let links = t["links"].as_array().unwrap();
    assert_eq!(links.len(), 1, "{t}");
    let ports: Vec<&str> = [&links[0]["a_port"], &links[0]["b_port"]]
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert!(
        ports.contains(&"ge-0/0/48") && ports.contains(&"Gi0/1"),
        "{t}"
    );
    let up = port_of(&t, "sw-core", "ge-0/0/48");
    assert_eq!(up["uplink"], true);
    assert_eq!(up["neighbours"][0]["switch"], acc.as_str(), "{up}");
    assert!(up["devices"].as_array().unwrap().is_empty(), "{up}");
    let desk = port_of(&t, "sw-core", "ge-0/0/1");
    assert_eq!(
        desk["devices"],
        json!([{"mac": "52:54:00:12:34:56"}]),
        "{desk}"
    );
    let behind = port_of(&t, "sw-access.example.net", "Gi0/7");
    assert_eq!(behind["devices"].as_array().unwrap().len(), 2, "{behind}");
    assert_eq!(
        port_of(&t, "sw-core", "ge-0/0/2")["neighbours"][0]["kind"],
        "access_point"
    );

    // A member sees the devices of their own inventory, and how many
    // others there are.
    {
        let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c.execute(
            "INSERT INTO discovery_networks (owner, subnet, first_seen, last_seen)
             VALUES (?1, '10.0.0.0/24', 1, 2)",
            [&mid],
        )
        .unwrap();
        let net = c.last_insert_rowid();
        c.execute(
            "INSERT INTO discovery_devices (network, key, record, detail) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                net,
                "mac/52:54:00:12:34:56",
                json!({"first_seen": 1, "last_seen": 2, "mac": "52:54:00:12:34:56",
                       "name": "desk-pc", "user_name": "Ana's PC",
                       "ips": [{"ip": "10.0.0.12", "first_seen": 1, "last_seen": 2}]})
                .to_string(),
                json!({"addr": "10.0.0.12", "mac": "52:54:00:12:34:56", "kind": "windows_pc",
                       "status": "known"})
                .to_string()
            ],
        )
        .unwrap();
    }
    let (st, t) = s.get_auth("/v1/discovery/topology", &m);
    assert_eq!(st, 200, "{t}");
    let desk = port_of(&t, "sw-core", "ge-0/0/1");
    assert_eq!(
        desk["devices"],
        json!([{"mac": "52:54:00:12:34:56", "name": "Ana's PC", "ip": "10.0.0.12",
                "kind": "windows_pc"}]),
        "{desk}"
    );
    let ap = port_of(&t, "sw-core", "ge-0/0/2");
    assert!(ap["devices"].as_array().unwrap().is_empty(), "{ap}");
    assert_eq!(ap["hidden"], 2, "{ap}");
    // A member without discovery sees nothing.
    allow(&s, &a, &mid, false);
    let (st, _) = s.get_auth("/v1/discovery/topology", &m);
    assert_eq!(st, 403);

    // A change without a community keeps the saved one; a wrong one says
    // so on the switch.
    let (st, v) = s.put_auth(
        &format!("/v1/discovery/switches/{core}"),
        &a,
        &json!({"name": "core", "address": "127.0.0.1", "port": core_port, "version": "v2c"}),
    );
    assert_eq!(st, 200, "{v}");
    let (st, v) = s.post_auth(
        &format!("/v1/discovery/switches/{core}/poll"),
        &a,
        &json!({}),
    );
    assert_eq!(st, 200, "{v}");
    assert!(v["error"].is_null(), "{v}");
    let (st, _) = s.put_auth(
        &format!("/v1/discovery/switches/{core}"),
        &a,
        &sw("core", core_port, "not-it"),
    );
    assert_eq!(st, 200);
    let (st, v) = s.post_auth(
        &format!("/v1/discovery/switches/{core}/poll"),
        &a,
        &json!({}),
    );
    assert_eq!(st, 200, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("did not answer"),
        "{v}"
    );
    assert!(!v.to_string().contains("not-it"), "{v}");

    // Removed by an admin only.
    let (st, _) = s.delete_auth(&format!("/v1/discovery/switches/{acc}"), &m);
    assert_eq!(st, 403);
    let (st, _) = s.delete_auth(&format!("/v1/discovery/switches/{acc}"), &a);
    assert_eq!(st, 200);
    let (st, v) = s.get_auth("/v1/discovery/switches", &a);
    assert_eq!(st, 200);
    assert_eq!(v["switches"].as_array().unwrap().len(), 1, "{v}");
}
