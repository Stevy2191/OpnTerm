// SPDX-License-Identifier: GPL-3.0-or-later
//! Starting a session on the server by its host's id: what keeps the
//! server from running it is "unavailable", so the apps connect directly
//! and say why.

mod common;

use common::*;
use opnterm_proto::hub::NOT_MOVED;
use opnterm_proto::server_sessions::Kind;
use opnterm_sync::server_run::{Start, StartError, fallback_note, start};
use opnterm_sync::*;
use serde_json::{Value, json};
use uuid::Uuid;

const EMAIL: &str = "me@example.com";
const START: &str = "/v1/server-sessions/start";
const HOST: Uuid = Uuid::from_u128(7);

/// Starts [`HOST`] on a server that answers `status` and `body`; returns
/// what came of it and the request's body.
async fn started(status: u16, body: Value) -> (Result<(), StartError>, Value) {
    let c = ServerClient::new(FakeServer::new()).with_kdf_floor(kdf());
    let out = create_account_with(
        &c,
        EMAIL,
        PASSWORD,
        "Test Mac",
        Some(JoinToken::Setup(SETUP_TOKEN.into())),
        kdf(),
    )
    .await
    .unwrap();
    let SignInOutcome::SignedIn(me) = out.next else {
        panic!("signed in")
    };
    c.transport().can(START, status, body);
    c.transport().clear_requests();
    let s = Start {
        host: HOST,
        no_forwards: false,
        kind: Kind::Terminal,
        size: None,
        command: None,
        approval: None,
    };
    let r = start(&c, &SharedSession::new(me.session), s).await;
    let sent = c.transport().requests();
    assert_eq!(sent.len(), 1, "one request, nothing handed over: {sent:?}");
    (r.map(|_| ()), sent[0].body.clone().unwrap())
}

fn error(code: &str, message: &str) -> Value {
    json!({"code": code, "message": message, "retry_after": null})
}

#[tokio::test]
async fn not_moved_falls_back_to_direct() {
    let (r, sent) = started(403, error("not_moved", NOT_MOVED)).await;
    assert_eq!(r, Err(StartError::Unavailable(NOT_MOVED.into())));
    assert_eq!(sent, json!({"host": HOST, "kind": "terminal"}));
}

#[tokio::test]
async fn port_forwards_connect_directly_and_say_why() {
    let why = "web has port forwards, which run on this computer";
    let (r, _) = started(403, error("forbidden", why)).await;
    assert_eq!(r, Err(StartError::Unavailable(why.into())));
    assert_eq!(
        fallback_note(why),
        "The server can\u{2019}t run this session (web has port forwards, which run on this \
         computer), so it runs from this device and ends when you close it."
    );
}

/// Hosts connect from the server unless told otherwise, so an account that
/// may not use it (or a server with it off) is no news at every terminal.
#[tokio::test]
async fn sessions_off_for_the_account_is_its_own_answer() {
    let (r, _) = started(403, error("server_sessions_off", "off")).await;
    assert_eq!(r, Err(StartError::Off));
}

#[tokio::test]
async fn a_host_the_server_does_not_have_yet_says_so() {
    let why = "the server does not have this host yet: it comes with the next sync";
    let (r, _) = started(404, error("not_found", why)).await;
    assert_eq!(r, Err(StartError::Unavailable(why.into())));
}

#[tokio::test]
async fn a_full_server_does_not_fall_back() {
    let (r, _) = started(429, error("server_sessions_busy", "enough")).await;
    assert!(matches!(r, Err(StartError::AtLimit(_))), "{r:?}");
}

#[tokio::test]
async fn a_new_key_is_the_persons_to_check() {
    let (r, _) = started(
        200,
        json!({"status": "host_key_unknown", "host": "192.0.2.10", "port": 22,
               "algorithm": "ssh-ed25519", "fingerprint": "SHA256:x"}),
    )
    .await;
    assert!(
        matches!(&r, Err(StartError::HostKeyUnknown { fingerprint, .. }) if fingerprint == "SHA256:x"),
        "{r:?}"
    );
}

/// Only what changed is sent, a host no rule holds not at all, and what
/// went through before a failure counts as sent.
#[tokio::test]
async fn the_rules_that_hold_each_host_are_sent_once() {
    use opnterm_core::ids::HostId;
    use opnterm_sync::approvals::send_held;
    let c = ServerClient::new(FakeServer::new()).with_kdf_floor(kdf());
    let out = create_account_with(
        &c,
        EMAIL,
        PASSWORD,
        "Test Mac",
        Some(JoinToken::Setup(SETUP_TOKEN.into())),
        kdf(),
    )
    .await
    .unwrap();
    let SignInOutcome::SignedIn(me) = out.next else {
        panic!("signed in")
    };
    let shared = SharedSession::new(me.session);
    let rule = Uuid::from_u128(9);
    let [held, free, same, freed] = [1, 2, 3, 4].map(|n| HostId(Uuid::from_u128(n)));
    let path = |h: HostId| format!("/v1/approvals/held/{}", h.0);
    for h in [held, freed] {
        c.transport().can(&path(h), 200, json!({"rules": []}));
    }
    let want = [
        (held, vec![rule]),
        (free, vec![]),
        (same, vec![rule]),
        (freed, vec![]),
    ]
    .into();
    let sent = [(same, vec![rule]), (freed, vec![rule])].into();
    c.transport().clear_requests();
    let mut done = Vec::new();
    send_held(&c, &shared, &want, &sent, &mut done)
        .await
        .unwrap();
    done.sort();
    assert_eq!(done, [(held, vec![rule]), (freed, vec![])]);
    assert_eq!(c.transport().requests().len(), 2);

    // A host the server refuses: the call fails, the rest stays to do.
    let refused = HostId(Uuid::from_u128(5));
    c.transport()
        .can(&path(refused), 500, error("internal", "no"));
    let want = [(refused, vec![rule])].into();
    let mut done = Vec::new();
    let r = send_held(&c, &shared, &want, &sent, &mut done).await;
    assert!(r.is_err() && done.is_empty(), "{r:?} {done:?}");
}
