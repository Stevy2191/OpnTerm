// SPDX-License-Identifier: AGPL-3.0-or-later
//! Seeds a fresh server for the web client's browser tests (tests/web):
//! the first admin from the setup token, the web client turned on, and a
//! "Lab" workspace whose hosts point at the Docker fixtures
//! (tests/fixtures/compose.yml).
//!
//!   cargo run -p opnterm-server --example web_e2e_seed -- \
//!     http://127.0.0.1:18742 <setup token> tests/fixtures/keys/id_ed25519
//!
//! The admin is admin@example.com with the master password in
//! [`PASSWORD`] (the tests use the same).

use opnterm_core::ids::{CredentialId, HostId, WorkspaceId};
use opnterm_core::model::{
    Credential, CredentialChoice, CredentialKind, Host, HostSettings, Inheritable, Protocol,
};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{WorkspaceInfo, workspace_info_id};
use opnterm_core::store::{RECORD_FORMAT, RecordKind};
use opnterm_proto::{AdminSettings, B64, PushItem, PushRequest};
use opnterm_sync::hub_move::{HubNet, Move, MoveInput, MoveNet, MoveState};
use opnterm_sync::{
    Envelope, HttpTransport, JoinToken, ServerAddress, ServerClient, SharedSession, SignInOutcome,
    admin_create_invite, admin_set_settings, create_account, envelope, push_items,
};
use opnterm_vault::UnlockedVault;
use serde::Serialize;
use uuid::Uuid;

const EMAIL: &str = "admin@example.com";
const PASSWORD: &str = "web test master password";

fn item<T: Serialize>(
    v: &opnterm_vault::UnlockedVault,
    ws: Uuid,
    id: Uuid,
    kind: RecordKind,
    t: &T,
) -> PushItem {
    let env = Envelope {
        workspace: ws,
        kind: kind.as_str().into(),
        format: RECORD_FORMAT,
        deleted: false,
        updated_at_ms: 1,
        payload: Some(serde_json::to_value(t).expect("a record")),
    };
    PushItem {
        id,
        base_version: 0,
        version: 1,
        deleted: false,
        ciphertext: B64(envelope::seal(v, id, 1, &env)),
        workspace: None,
        seal: opnterm_proto::Seal::Account,
    }
}

fn host(
    ws: WorkspaceId,
    name: &str,
    protocol: Protocol,
    address: &str,
    port: u16,
    order: &str,
    settings: HostSettings,
) -> Host {
    Host {
        id: HostId(Uuid::new_v4()),
        workspace: ws,
        folder: None,
        name: name.into(),
        protocol,
        address: address.into(),
        port: Some(port),
        order_key: OrderKey(order.into()),
        settings,
    }
}

fn signs_in_with(c: &Credential) -> HostSettings {
    HostSettings {
        credential: CredentialChoice::Saved(c.id),
        ..HostSettings::default()
    }
}

/// Hands `ws` to the server, as an app does once the person agreed.
async fn hand_over(
    c: &ServerClient<HttpTransport>,
    shared: &SharedSession,
    v: &UnlockedVault,
    ws: WorkspaceId,
) {
    let mut m = Move::new(MoveInput {
        user: shared.user().id,
        pinned: None,
        server_workspaces: vec![ws],
        keys: Default::default(),
    });
    let net = HubNet { client: c, shared };
    let r = loop {
        match m.next(v).expect("the next step") {
            MoveState::Send(r) => {
                let resp = net.send(r).await.expect("an answer");
                m.handle(v, resp).expect("a good answer");
            }
            MoveState::NeedsConfirm { .. } => m.confirm(true),
            MoveState::Finished(r) => break r,
        }
    };
    assert!(r.moved, "{r:?}");
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, url, token, key_file] = args.as_slice() else {
        eprintln!("usage: web_e2e_seed <server url> <setup token> <fixture private key>");
        std::process::exit(2);
    };
    let addr = ServerAddress::parse(url).expect("a server URL");
    let pem = std::fs::read_to_string(key_file).expect("the fixture key");
    let c = ServerClient::new(HttpTransport::new(&addr, false).expect("a client"));
    let out = create_account(
        &c,
        EMAIL,
        PASSWORD,
        "web e2e seed",
        Some(JoinToken::Setup(token.clone())),
    )
    .await
    .expect("the first admin");
    let SignInOutcome::SignedIn(me) = out.next else {
        panic!("the admin could not sign in");
    };
    let shared = SharedSession::new(me.session.clone());
    admin_set_settings(
        &c,
        &shared,
        &AdminSettings {
            account_unlock: None,
            history_days: None,
            session_limits: None,
            registration_open: false,
            require_2fa: false,
            web_client: Some(true),
            // A new server has them on; the tests that use them ask below.
            server_sessions: Some(opnterm_proto::server_sessions::Policy { on: false }),
            signin_animation: None,
            update_check: None,
            server_sessions_new_accounts: None,
            discovery: None,
            remember_days: None,
            monitoring: None,
            device_unlock: None,
        },
    )
    .await
    .expect("the web client turned on");
    // OPNTERM_SEED_SERVER_SESSIONS=1: server sessions on, for the
    // tests that use them.
    if std::env::var_os("OPNTERM_SEED_SERVER_SESSIONS").is_some() {
        admin_set_settings(
            &c,
            &shared,
            &AdminSettings {
                account_unlock: None,
                history_days: None,
                session_limits: None,
                registration_open: false,
                require_2fa: false,
                web_client: Some(true),
                server_sessions: Some(opnterm_proto::server_sessions::Policy { on: true }),
                signin_animation: None,
                update_check: None,
                server_sessions_new_accounts: None,
                discovery: None,
                remember_days: None,
                monitoring: None,
                device_unlock: None,
            },
        )
        .await
        .expect("server sessions turned on");
    }

    let ws = WorkspaceId(Uuid::new_v4());
    let password = Credential {
        notes: String::new(),
        id: CredentialId(Uuid::new_v4()),
        workspace: ws,
        name: "Fixture".into(),
        username: "opnterm".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: "opnterm".into(),
        },
    };
    let key = Credential {
        notes: String::new(),
        id: CredentialId(Uuid::new_v4()),
        workspace: ws,
        name: "Fixture key".into(),
        username: "opnterm".into(),
        domain: None,
        kind: CredentialKind::VaultKey {
            private_key: pem.into(),
            passphrase: Some("opnterm".into()),
        },
    };
    let modern = host(
        ws,
        "modern",
        Protocol::Ssh,
        "127.0.0.1",
        2222,
        "a0",
        signs_in_with(&password),
    );
    let keyed = host(
        ws,
        "modern-key",
        Protocol::Ssh,
        "127.0.0.1",
        2222,
        "a1",
        signs_in_with(&key),
    );
    let kbd = host(
        ws,
        "kbd-only",
        Protocol::Ssh,
        "127.0.0.1",
        2224,
        "a2",
        HostSettings {
            credential: CredentialChoice::Inherit,
            ..HostSettings::default()
        },
    );
    let telnet = host(
        ws,
        "telnet-direct",
        Protocol::Telnet,
        "127.0.0.1",
        2323,
        "a3",
        HostSettings::default(),
    );
    let telnet_via = host(
        ws,
        "telnet-via",
        Protocol::Telnet,
        "telnetd",
        2323,
        "a4",
        HostSettings {
            jump_host: Inheritable::Value(Some(modern.id)),
            ..HostSettings::default()
        },
    );
    let tmux = host(
        ws,
        "tmux-box",
        Protocol::Ssh,
        "127.0.0.1",
        2222,
        "a5",
        HostSettings {
            tmux: Inheritable::Value(true),
            ..signs_in_with(&password)
        },
    );
    let v = &me.vault;
    let mut items = vec![
        item(
            v,
            ws.0,
            workspace_info_id(ws),
            RecordKind::WorkspaceInfo,
            &WorkspaceInfo { name: "Lab".into() },
        ),
        item(v, ws.0, password.id.0, RecordKind::Credential, &password),
        item(v, ws.0, key.id.0, RecordKind::Credential, &key),
    ];
    for h in [&modern, &keyed, &kbd, &telnet, &telnet_via, &tmux] {
        items.push(item(v, ws.0, h.id.0, RecordKind::Host, h));
    }
    // OPNTERM_SEED_NEWER=1: a host whose type this version doesn't know.
    if std::env::var_os("OPNTERM_SEED_NEWER").is_some() {
        let h = host(
            ws,
            "from-the-future",
            Protocol::Ssh,
            "127.0.0.1",
            2222,
            "a6",
            HostSettings::default(),
        );
        let mut json = serde_json::to_value(&h).expect("a host");
        json["protocol"] = "hologram".into();
        items.push(item(v, ws.0, h.id.0, RecordKind::Host, &json));
    }
    let r = push_items(&c, &shared, &PushRequest { items })
        .await
        .expect("the items stored");
    println!("seeded {} items", r.results.len());
    // OPNTERM_SEED_FRIEND=1: someone else on the server, to share with
    // (#131).
    if std::env::var_os("OPNTERM_SEED_FRIEND").is_some() {
        let invite = admin_create_invite(&c, &shared).await.expect("an invite");
        create_account(
            &c,
            "friend@example.com",
            PASSWORD,
            "web e2e seed",
            Some(JoinToken::Invite(invite.token)),
        )
        .await
        .expect("the friend's account");
    }
    // OPNTERM_SEED_UNMOVED=1: the account has not handed its workspaces to
    // the server (#131), nor has a second one.
    if std::env::var_os("OPNTERM_SEED_UNMOVED").is_some() {
        let invite = admin_create_invite(&c, &shared).await.expect("an invite");
        create_account(
            &c,
            "second@example.com",
            PASSWORD,
            "web e2e seed",
            Some(JoinToken::Invite(invite.token)),
        )
        .await
        .expect("a second account");
    } else {
        hand_over(&c, &shared, v, ws).await;
    }
}
