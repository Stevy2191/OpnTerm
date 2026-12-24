// SPDX-License-Identifier: AGPL-3.0-or-later
//! The web client's engine (`opnterm-web-core`) against the real server
//! binary: sign in (with and without two-factor), pull and decrypt what a
//! desktop app stored, lock and unlock, pull only what changed, the item
//! cache, sign out; nothing secret in any request.
mod common;

use common::*;
use opnterm_core::ids::{CredentialId, HostId, WorkspaceId};
use opnterm_core::model::{
    Credential, CredentialChoice, CredentialKind, Host, HostSettings, Protocol,
};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{WorkspaceInfo, workspace_info_id};
use opnterm_core::store::{RECORD_FORMAT, RecordKind};
use opnterm_proto::{B64, PushItem, PushRequest, PushResult};
use opnterm_sync::testing::{Recording, assert_nothing_secret};
use opnterm_sync::*;
use opnterm_web_core::account::{SignInStep, WebAccount, finish_sign_in, start_sign_in};
use opnterm_web_core::cache::ItemCache;
use opnterm_web_core::view::{CopyWhat, copy_text, host_details};
use serde::Serialize;
use uuid::Uuid;

type Client = ServerClient<Recording<HttpTransport>>;

const PW: &str = "a long master password for the web test";
const URL: &str = "http://localhost";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn connect(s: &Server) -> Client {
    let addr = ServerAddress::parse(&s.base).unwrap();
    ServerClient::new(Recording::new(HttpTransport::new(&addr, false).unwrap()))
        .with_kdf_floor(client_kdf())
}

/// A desktop app: the account's owner, storing items the web reads.
struct Desktop {
    client: Client,
    shared: SharedSession,
    vault: opnterm_vault::UnlockedVault,
    header: opnterm_vault::VaultHeader,
    ws: WorkspaceId,
}

impl Desktop {
    async fn push<T: Serialize>(&self, id: Uuid, version: u64, kind: RecordKind, v: &T) {
        let env = Envelope {
            workspace: self.ws.0,
            kind: kind.as_str().into(),
            format: RECORD_FORMAT,
            deleted: false,
            updated_at_ms: 1,
            payload: Some(serde_json::to_value(v).unwrap()),
        };
        let ct = opnterm_sync::envelope::seal(&self.vault, id, version, &env);
        let res = push_items(
            &self.client,
            &self.shared,
            &PushRequest {
                items: vec![PushItem {
                    id,
                    base_version: version - 1,
                    version,
                    deleted: false,
                    ciphertext: B64(ct),
                    workspace: None,
                    seal: opnterm_proto::Seal::Account,
                }],
            },
        )
        .await
        .unwrap();
        assert!(
            matches!(res.results[0], PushResult::Accepted { .. }),
            "{res:?}"
        );
    }
}

fn host(ws: WorkspaceId, name: &str, cred: CredentialId) -> Host {
    let settings = HostSettings {
        credential: CredentialChoice::Saved(cred),
        ..Default::default()
    };
    Host {
        id: HostId(Uuid::from_u128(10)),
        workspace: ws,
        folder: None,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: "web.lan".into(),
        port: Some(2222),
        order_key: OrderKey("a0".into()),
        settings,
    }
}

async fn web_sign_in(s: &Server, c: &Client) -> SignInStep<Recording<HttpTransport>> {
    start_sign_in(c, || connect(s), "admin@example.com", PW, URL)
        .await
        .unwrap()
}

fn done(step: SignInStep<Recording<HttpTransport>>) -> Box<WebAccount<Recording<HttpTransport>>> {
    match step {
        SignInStep::Done(a) => a,
        _ => panic!("expected to be signed in"),
    }
}

fn pulls_since(a: &WebAccount<Recording<HttpTransport>>) -> Vec<String> {
    a.client()
        .transport()
        .requests()
        .into_iter()
        .filter(|r| r.path.starts_with("/v1/sync/items?"))
        .map(|r| r.path)
        .collect()
}

#[test]
fn web_engine_reads_what_the_desktop_stored() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(web_with(&s));
}

async fn web_with(s: &Server) {
    // The desktop app creates the account and stores a host with a password.
    let dc = connect(s);
    let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
    let out = create_account_with(&dc, "admin@example.com", PW, "Mac", Some(tok), client_kdf())
        .await
        .unwrap();
    let SignInOutcome::SignedIn(me) = out.next else {
        panic!("signed in")
    };
    let desk = Desktop {
        client: dc,
        shared: SharedSession::new(me.session.clone()),
        vault: me.vault,
        header: me.header,
        ws: WorkspaceId(Uuid::from_u128(0xabc)),
    };
    let cred = Credential {
        notes: String::new(),
        id: CredentialId(Uuid::from_u128(5)),
        workspace: desk.ws,
        name: "Deploy".into(),
        username: "deploy".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: "s3cret-host-password".into(),
        },
    };
    desk.push(
        workspace_info_id(desk.ws),
        1,
        RecordKind::WorkspaceInfo,
        &WorkspaceInfo {
            name: "Office".into(),
        },
    )
    .await;
    desk.push(cred.id.0, 1, RecordKind::Credential, &cred).await;
    let h = host(desk.ws, "web-1", cred.id);
    desk.push(h.id.0, 1, RecordKind::Host, &h).await;

    // The browser signs in and reads it.
    let wc = connect(s);
    let mut web = done(web_sign_in(s, &wc).await);
    assert!(!web.is_locked());
    web.sync().await.unwrap();
    let ws = &web.view().workspaces[0];
    assert_eq!(ws.name(), "Office");
    let d = host_details(ws, h.id).unwrap();
    assert_eq!((d.name.as_str(), d.port), ("web-1", Some(2222)));
    assert_eq!(d.username.as_deref(), Some("deploy"));
    assert_eq!(
        copy_text(ws, h.id, CopyWhat::Password).unwrap().as_str(),
        "s3cret-host-password"
    );

    // Lock forgets everything decrypted; unlocking needs no network.
    web.lock();
    assert!(web.is_locked() && web.view().workspaces.is_empty());
    let sent = web.client().transport().requests().len();
    assert!(web.unlock("not the password").is_err());
    assert!(web.is_locked());
    web.unlock(PW).unwrap();
    assert_eq!(web.view().workspaces.len(), 1);
    assert_eq!(web.client().transport().requests().len(), sent);

    // A change on the desktop: the browser pulls only what is new.
    desk.push(
        h.id.0,
        2,
        RecordKind::Host,
        &host(desk.ws, "web-1b", cred.id),
    )
    .await;
    let since = web.cache().revision;
    assert!(since > 0);
    web.sync().await.unwrap();
    assert!(
        pulls_since(&web)
            .last()
            .unwrap()
            .contains(&format!("since={since}&"))
    );
    assert_eq!(
        host_details(&web.view().workspaces[0], h.id).unwrap().name,
        "web-1b"
    );

    // A later visit starts from the stored ciphertext.
    let stored = web.cache().to_json();
    assert!(!stored.contains("s3cret") && !stored.contains("web-1b"));
    let user = web.user().id;
    let mut again = done(web_sign_in(s, &connect(s)).await);
    again.use_cache(ItemCache::from_json(&stored, user).unwrap());
    assert_eq!(again.view().workspaces.len(), 1);
    again.sync().await.unwrap();
    let pulls = pulls_since(&again);
    assert_eq!(pulls.len(), 1);
    assert!(pulls[0].contains(&format!("since={}&", web.cache().revision)));

    // Two-factor: a code is asked for; a wrong one can be retried.
    let setup = start_two_factor(&desk.client, &desk.shared, &desk.header, PW)
        .await
        .unwrap();
    let mut app = Authenticator::from_setup(&serde_json::to_value(&setup).unwrap());
    confirm_two_factor(&desk.client, &desk.shared, &app.code())
        .await
        .unwrap();
    let SignInStep::NeedsCode(pending) = web_sign_in(s, &connect(s)).await else {
        panic!("expected a code request")
    };
    let (_, pending) = finish_sign_in(connect(s), pending, "000000", URL)
        .await
        .err()
        .expect("wrong code refused");
    let pending = pending.expect("the sign-in can be retried");
    let mut tfa = finish_sign_in(connect(s), pending, &app.code(), URL)
        .await
        .map_err(|(e, _)| e)
        .unwrap();
    tfa.sync().await.unwrap();
    assert_eq!(tfa.view().workspaces.len(), 1);

    // Sign out ends the session on the server.
    web.sign_out().await.unwrap();
    assert!(web.is_signed_out());
    assert!(web.sync().await.is_err());

    // Nothing secret went over the wire from the browser's engine.
    let mut all = wc.transport().requests();
    for a in [&web, &again, &tfa] {
        all.extend(a.client().transport().requests());
    }
    assert_nothing_secret(
        &all,
        &[
            ("master password", PW.as_bytes().to_vec()),
            ("host password", b"s3cret-host-password".to_vec()),
        ],
    );
}

/// The browser keeps no changes of its own: it follows a server that went
/// back without asking.
#[test]
fn the_web_page_follows_a_server_that_went_back() {
    let dir = tempfile::tempdir().unwrap();
    let older = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let s = Server::start(dir.path(), &secret);
    let rt = runtime();
    let ws = WorkspaceId(Uuid::from_u128(0xabc));
    let info = |name: &str| WorkspaceInfo { name: name.into() };
    let (desk, stored, user) = rt.block_on(async {
        let dc = connect(&s);
        let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
        let out = create_account_with(&dc, "admin@example.com", PW, "Mac", Some(tok), client_kdf())
            .await
            .unwrap();
        let SignInOutcome::SignedIn(me) = out.next else {
            panic!("signed in")
        };
        let desk = Desktop {
            client: dc,
            shared: SharedSession::new(me.session.clone()),
            vault: me.vault,
            header: me.header,
            ws,
        };
        desk.push(
            workspace_info_id(ws),
            1,
            RecordKind::WorkspaceInfo,
            &info("Before"),
        )
        .await;
        let mut web = done(web_sign_in(&s, &connect(&s)).await);
        web.sync().await.unwrap();
        (desk, web.cache().to_json(), web.user().id)
    });
    let s = s.restart(dir.path(), &secret, || {
        replace_data(dir.path(), older.path())
    });
    let stored = rt.block_on(async {
        desk.push(
            workspace_info_id(ws),
            2,
            RecordKind::WorkspaceInfo,
            &info("Since"),
        )
        .await;
        let mut web = done(web_sign_in(&s, &connect(&s)).await);
        web.use_cache(ItemCache::from_json(&stored, user).unwrap());
        web.sync().await.unwrap();
        assert_eq!(web.view().workspaces[0].name(), "Since");
        web.cache().to_json()
    });
    let s = s.restart(dir.path(), &secret, || put_back(older.path(), dir.path()));
    rt.block_on(async {
        let mut web = done(web_sign_in(&s, &connect(&s)).await);
        web.use_cache(ItemCache::from_json(&stored, user).unwrap());
        web.sync().await.unwrap();
        assert_eq!(web.view().workspaces[0].name(), "Before");
    });
}
