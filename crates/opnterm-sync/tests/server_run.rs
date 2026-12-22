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
