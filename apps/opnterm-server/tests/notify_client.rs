// SPDX-License-Identifier: AGPL-3.0-or-later
//! Notifications (#111) from the apps' side: `opnterm_sync::notify` against
//! the real server, two devices of one account.
mod common;

use common::*;
use opnterm_proto::notify::{Kind, NtfyAuth, PushSettings};
use opnterm_sync::notify::{self, Inbox};
use opnterm_sync::*;

type Client = ServerClient<HttpTransport>;

const PW: &str = "a long master password for the notices test";

fn connect(s: &Server) -> Client {
    let addr = ServerAddress::parse(&s.base).unwrap();
    ServerClient::new(HttpTransport::new(&addr, false).unwrap()).with_kdf_floor(client_kdf())
}

fn signed_in(o: SignInOutcome) -> SignedIn {
    match o {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("expected a session, got {other:?}"),
    }
}

#[test]
fn a_second_device_signing_in_shows_up_on_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let link = format!("http://localhost/setup/{}", s.setup_token.clone().unwrap());
        let token = parse_join_token(&link, false).unwrap();
        let c1 = connect(&s);
        check_server(&c1).await.unwrap();
        let out = create_account_with(&c1, "admin@example.com", PW, "Laptop", token, client_kdf())
            .await
            .unwrap();
        let laptop = signed_in(out.next);
        let sh = SharedSession::new(laptop.session.clone());

        // The first read fills the inbox without showing anything.
        let mut inbox = Inbox::default();
        let first = notify::notices(&c1, &sh, inbox.after()).await.unwrap();
        assert!(inbox.take(first).is_empty());

        // Settings: a topic made on first read, choices kept.
        let mut me = notify::settings(&c1, &sh).await.unwrap();
        assert!(me.topic.starts_with("opnterm-"));
        assert!(!me.push_on);
        me.kinds = vec![Kind::SignIn, Kind::HostAlert];
        me.private = true;
        let saved = notify::save_settings(&c1, &sh, &me).await.unwrap();
        assert_eq!(saved.kinds, me.kinds);
        assert!(saved.private);

        // Push is off: the test says so.
        let t = notify::test(&c1, &sh).await.unwrap();
        assert!(!t.pushed);

        // An admin's push settings round-trip without the secret.
        let p = notify::save_push_settings(
            &c1,
            &sh,
            &PushSettings {
                on: false,
                url: "https://ntfy.example.org".into(),
                auth: NtfyAuth::Token,
                has_secret: false,
                secret: Some("tk_abc123".into()),
            },
        )
        .await
        .unwrap();
        assert!(p.has_secret && p.secret.is_none());
        assert_eq!(notify::push_settings(&c1, &sh).await.unwrap(), p);

        // The phone signs in: the laptop's next read shows it once.
        let c2 = connect(&s);
        check_server(&c2).await.unwrap();
        signed_in(
            sign_in(&c2, "admin@example.com", PW, "Phone")
                .await
                .unwrap(),
        );
        let new = notify::notices(&c1, &sh, inbox.after()).await.unwrap();
        let shown = inbox.take(new);
        let kinds: Vec<Kind> = shown.iter().map(|n| n.kind).collect();
        assert!(kinds.contains(&Kind::SignIn), "{shown:?}");
        let sign_in = shown.iter().find(|n| n.kind == Kind::SignIn).unwrap();
        assert!(sign_in.title.contains("Phone"), "{}", sign_in.title);
        assert!(inbox.unread() >= 1);
        let again = notify::notices(&c1, &sh, inbox.after()).await.unwrap();
        assert!(inbox.take(again).is_empty());
    });
}
