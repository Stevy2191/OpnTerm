// SPDX-License-Identifier: GPL-3.0-or-later
//! Each flow runs Argon2 once. Alone in this file: the counter is global to
//! the test process.

mod common;

use common::*;
use opnterm_proto::paths;
use opnterm_sync::*;
use opnterm_vault::test_util::derivations;

#[tokio::test]
async fn prelogin_then_one_argon2() {
    let c = ServerClient::new(FakeServer::new()).with_kdf_floor(kdf());
    let before = derivations();
    create_account_with(
        &c,
        "me@example.com",
        PASSWORD,
        "Mac",
        Some(JoinToken::Setup(SETUP_TOKEN.into())),
        kdf(),
    )
    .await
    .unwrap();
    assert_eq!(derivations() - before, 1, "create account");

    c.transport().clear_requests();
    let before = derivations();
    let s = match sign_in(&c, "me@example.com", PASSWORD, "Laptop")
        .await
        .unwrap()
    {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("{other:?}"),
    };
    assert_eq!(derivations() - before, 1, "sign in incl. vault unlock");
    let order: Vec<String> = c
        .transport()
        .requests()
        .into_iter()
        .map(|r| r.path)
        .collect();
    assert_eq!(
        order,
        [paths::PRELOGIN, paths::LOGIN, paths::ACCOUNT_VAULT],
        "prelogin first, then login, then the vault"
    );

    // With two-factor: still one run, the code step needs none.
    c.transport().enable_totp("me@example.com");
    let before = derivations();
    let pending = match sign_in(&c, "me@example.com", PASSWORD, "Laptop")
        .await
        .unwrap()
    {
        SignInOutcome::TotpRequired(p) => p,
        other => panic!("{other:?}"),
    };
    complete_totp(&c, pending, TOTP_CODE).await.unwrap();
    assert_eq!(derivations() - before, 1, "sign in with two-factor");
    drop(s);
}
