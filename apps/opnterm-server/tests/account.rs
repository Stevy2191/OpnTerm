// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings → Workspaces against the real server binary: change the master
//! password, two-factor on and off, sign out, and the admin actions
//! (settings, invites, users, disable); nothing secret in any request.
mod common;

use common::*;
use opnterm_proto::{AdminSettings, ErrorCode, paths};
use opnterm_state::admin_rows;
use opnterm_sync::testing::{Recorded, Recording, assert_nothing_secret};
use opnterm_sync::*;
use opnterm_vault::test_util::{account_key_bytes, recovery_key_bytes};
use opnterm_vault::{VaultHeader, derive_key, derive_server_keys};
use uuid::Uuid;

type Client = ServerClient<Recording<HttpTransport>>;

const PW: &str = "a long master password for the e2e test";
const NEW_PW: &str = "the brand new master password, also long";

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

fn signed_in(o: SignInOutcome) -> SignedIn {
    match o {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("expected a session, got {other:?}"),
    }
}

async fn first_admin(s: &Server, c: &Client) -> (SignedIn, opnterm_vault::RecoveryKey) {
    let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
    let out = create_account_with(c, "admin@example.com", PW, "Mac", Some(tok), client_kdf())
        .await
        .unwrap();
    (signed_in(out.next), out.recovery)
}

fn secrets_of(
    who: &str,
    pw: &str,
    h: &VaultHeader,
    s: &SignedIn,
    rk: &opnterm_vault::RecoveryKey,
) -> Vec<(String, Vec<u8>)> {
    vec![
        (format!("{who} password"), pw.as_bytes().to_vec()),
        (
            format!("{who} master key"),
            derive_key(pw.as_bytes(), &h.salt, &h.kdf)
                .unwrap()
                .as_bytes()
                .to_vec(),
        ),
        (
            format!("{who} vault key"),
            derive_server_keys(pw, &h.salt, &h.kdf)
                .unwrap()
                .vault
                .as_bytes()
                .to_vec(),
        ),
        (
            format!("{who} account key"),
            account_key_bytes(&s.vault).to_vec(),
        ),
        (
            format!("{who} recovery key"),
            recovery_key_bytes(rk).to_vec(),
        ),
        (
            format!("{who} recovery key text"),
            rk.to_display().into_bytes(),
        ),
        (
            format!("{who} recovery key text (no dashes)"),
            rk.to_display().replace('-', "").into_bytes(),
        ),
    ]
}

fn check(reqs: &[Recorded], secrets: &[(String, Vec<u8>)]) {
    let s: Vec<(&str, Vec<u8>)> = secrets
        .iter()
        .map(|(n, b)| (n.as_str(), b.clone()))
        .collect();
    assert_nothing_secret(reqs, &s);
}

/// An access token that must be refreshed before use.
fn expired(s: &Session) -> SharedSession {
    SharedSession::new(Session {
        access_expires_at: 0,
        ..s.clone()
    })
}

#[test]
fn change_password_then_second_computer() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(change_password_with(&s));
}

async fn change_password_with(s: &Server) {
    let c = connect(s);
    let (me, rk) = first_admin(s, &c).await;
    let id = Uuid::new_v4();
    let sealed = me.vault.encrypt_item(id, 1, b"made before the change");
    // A second computer is signed in.
    let c2 = connect(s);
    let other = signed_in(
        sign_in(&c2, "admin@example.com", PW, "Laptop")
            .await
            .unwrap(),
    );

    // Change it from the first, with an access token that needs a refresh.
    let shared = expired(&me.session);
    let e = change_password(&c, &shared, &me.header, "not the password", NEW_PW)
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WrongPassword);
    let new_header = change_password(&c, &shared, &me.header, PW, NEW_PW)
        .await
        .unwrap();
    assert_eq!(shared.rotation(), 1, "refreshed first; store the new token");
    assert!(!shared.is_signed_out(), "this computer stays signed in");
    // This device's session still works after the change.
    admin_users(&c, &shared).await.unwrap();

    // The other computer was signed out by the server.
    let theirs = expired(&other.session);
    let e = fresh_access(&c2, &theirs).await.unwrap_err();
    assert!(e.is_signed_out());
    assert!(theirs.is_signed_out());
    // The old password no longer signs in; the new one does, gets the new
    // header and opens the same vault.
    let e = sign_in(&c2, "admin@example.com", PW, "Laptop")
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::InvalidCredentials));
    let again = signed_in(
        sign_in(&c2, "admin@example.com", NEW_PW, "Laptop")
            .await
            .unwrap(),
    );
    assert_eq!(again.header, new_header);
    assert_eq!(
        again.vault.decrypt_item(id, 1, &sealed).unwrap(),
        b"made before the change"
    );
    // The recovery key still opens it.
    assert!(new_header.unlock_with_recovery(&rk).is_ok());

    let mut secrets = secrets_of("old", PW, &me.header, &me, &rk);
    secrets.extend(secrets_of("new", NEW_PW, &new_header, &again, &rk));
    let mut all = c.transport().requests();
    all.extend(c2.transport().requests());
    assert!(all.iter().any(|r| r.path == paths::ACCOUNT_PASSWORD));
    check(&all, &secrets);
}

#[test]
fn two_factor_on_then_off() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(two_factor_on_then_off_with(&s));
}

async fn two_factor_on_then_off_with(s: &Server) {
    let c = connect(s);
    let (me, rk) = first_admin(s, &c).await;
    let shared = SharedSession::new(me.session.clone());
    assert!(!shared.user().totp_enabled);

    let before = c.transport().requests().len();
    let e = start_two_factor(&c, &shared, &me.header, "wrong password!!")
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WrongPassword);
    assert_eq!(c.transport().requests().len(), before, "nothing sent");

    let setup = start_two_factor(&c, &shared, &me.header, PW).await.unwrap();
    let mut auth = Authenticator::from_setup(&serde_json::to_value(&setup).unwrap());
    let e = confirm_two_factor(&c, &shared, &wrong_code(&auth))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::TotpInvalid));
    let codes = confirm_two_factor(&c, &shared, &auth.code()).await.unwrap();
    assert_eq!(codes.len(), 10);
    assert!(shared.user().totp_enabled);
    // The server agrees: sign-in now asks for a code, and a refresh
    // reports it on.
    assert!(matches!(
        sign_in(&c, "admin@example.com", PW, "Laptop")
            .await
            .unwrap(),
        SignInOutcome::TotpRequired(_)
    ));
    let fresh = expired(&me.session);
    fresh_access(&c, &fresh).await.unwrap();
    assert!(fresh.user().totp_enabled);

    // Off: needs the password and a code; a recovery code works.
    let e = disable_two_factor(&c, &shared, &me.header, PW, &wrong_code(&auth))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::TotpInvalid));
    let e = disable_two_factor(&c, &shared, &me.header, "wrong password!!", &codes[0])
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::WrongPassword);
    disable_two_factor(&c, &shared, &me.header, PW, &codes[0])
        .await
        .unwrap();
    assert!(!shared.user().totp_enabled);
    // Again (as if turned off on another computer meanwhile): already off.
    let e = disable_two_factor(&c, &shared, &me.header, PW, &codes[1])
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::TwoFactorAlreadyOff);
    signed_in(
        sign_in(&c, "admin@example.com", PW, "Laptop")
            .await
            .unwrap(),
    );

    // On again, then the server requires it: turning it off is refused.
    let setup = start_two_factor(&c, &shared, &me.header, PW).await.unwrap();
    let mut auth = Authenticator::from_setup(&serde_json::to_value(&setup).unwrap());
    let codes = confirm_two_factor(&c, &shared, &auth.code()).await.unwrap();
    admin_set_settings(
        &c,
        &shared,
        &AdminSettings {
            account_unlock: None,
            history_days: None,
            registration_open: false,
            require_2fa: true,
            web_client: None,
            server_sessions: None,
            signin_animation: None,
            update_check: None,
            server_sessions_new_accounts: None,
            discovery: None,
            remember_days: None,
            monitoring: None,
            device_unlock: None,
            session_limits: None,
        },
    )
    .await
    .unwrap();
    let e = disable_two_factor(&c, &shared, &me.header, PW, &codes[1])
        .await
        .unwrap_err();
    assert_eq!(e, SyncError::TwoFactorLocked);
    assert!(shared.user().totp_enabled);

    let all = c.transport().requests();
    for p in [paths::TOTP_SETUP, paths::TOTP_CONFIRM, paths::TOTP_DISABLE] {
        assert!(all.iter().any(|r| r.path == p), "{p} covered");
    }
    check(&all, &secrets_of("me", PW, &me.header, &me, &rk));
}

#[test]
fn admin_invites_and_disables_a_user() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(admin_with(&s));
}

async fn admin_with(s: &Server) {
    let c = connect(s);
    let (me, rk) = first_admin(s, &c).await;
    let shared = SharedSession::new(me.session.clone());
    assert!(shared.user().is_admin);

    // Registration and two-factor toggles, seen in /v1/info.
    let st = admin_settings(&c, &shared).await.unwrap();
    assert!(!st.registration_open && !st.require_2fa);
    for (reg, tfa) in [(true, false), (false, true), (false, false)] {
        let want = AdminSettings {
            account_unlock: None,
            history_days: None,
            registration_open: reg,
            require_2fa: tfa,
            web_client: None,
            server_sessions: None,
            signin_animation: None,
            update_check: None,
            server_sessions_new_accounts: None,
            discovery: None,
            remember_days: None,
            monitoring: None,
            device_unlock: None,
            session_limits: None,
        };
        // The server always says where server sessions stand (off here).
        let got = admin_set_settings(&c, &shared, &want).await.unwrap();
        assert_eq!(
            got,
            AdminSettings {
                server_sessions: Some(opnterm_proto::server_sessions::Policy { on: true }),
                // The server also says its animation default and
                // whether it looks for updates.
                signin_animation: Some(opnterm_proto::DEFAULT_SIGNIN_ANIMATION.into()),
                update_check: Some(false),
                // A new server lets new accounts use server sessions.
                server_sessions_new_accounts: Some(true),
                // And discovery's switches, as an older app shows them.
                discovery: Some(opnterm_proto::discovery::Settings {
                    enabled: true,
                    shared_inventory: false,
                    scheduled_scans: true,
                }),
                // And how long "Remember me" lasts (the default).
                remember_days: Some(opnterm_proto::REMEMBER_DAYS_DEFAULT),
                // And monitoring (on unless an admin turned it off).
                monitoring: Some(true),
                // And passkey unlock (on unless an admin turned it off).
                device_unlock: Some(true),
                // And unlock with the account (off unless turned on).
                account_unlock: Some(false),
                // And the session limits in force (the defaults, #116).
                session_limits: Some(DEFAULT_LIMITS),
                // And how long run history is kept (#108).
                history_days: Some(opnterm_proto::history::DAYS_DEFAULT),
                ..want
            }
        );
        let info = check_server(&c).await.unwrap();
        assert_eq!((info.registration_open, info.require_2fa), (reg, tfa));
    }

    // Session limits an admin saves are the ones in force (#116); ones out
    // of range are refused and change nothing.
    let mut st = admin_settings(&c, &shared).await.unwrap();
    assert_eq!(st.session_limits, Some(DEFAULT_LIMITS));
    let mine = opnterm_proto::server_sessions::Limits {
        max_per_user: 7,
        max_total: 70,
        idle_hours: 2,
        idle_tmux_hours: 48,
    };
    st.session_limits = Some(mine);
    let got = admin_set_settings(&c, &shared, &st).await.unwrap();
    assert_eq!(got.session_limits, Some(mine));
    let running = opnterm_sync::running_server_sessions(&c, &shared)
        .await
        .unwrap();
    assert_eq!(
        (
            running.max_per_user,
            running.idle_secs,
            running.idle_tmux_secs
        ),
        (7, 2 * 3600, 48 * 3600)
    );
    st.session_limits = Some(opnterm_proto::server_sessions::Limits {
        max_per_user: 0,
        ..mine
    });
    assert!(admin_set_settings(&c, &shared, &st).await.is_err());
    assert_eq!(
        admin_settings(&c, &shared).await.unwrap().session_limits,
        Some(mine)
    );
    st.session_limits = Some(DEFAULT_LIMITS);
    admin_set_settings(&c, &shared, &st).await.unwrap();

    // An invite lets a second user register (registration is closed).
    let invite = admin_create_invite(&c, &shared).await.unwrap();
    assert!(invite.expires_at > now() + 6 * 24 * 3600);
    let c2 = connect(s);
    let e = create_account_with(&c2, "coworker@example.com", PW, "PC", None, client_kdf())
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::RegistrationClosed));
    let token = parse_join_token(&invite.url, false).unwrap();
    let out = create_account_with(&c2, "coworker@example.com", PW, "PC", token, client_kdf())
        .await
        .unwrap();
    let worker_rk = out.recovery;
    let worker = signed_in(out.next);
    let theirs = SharedSession::new(worker.session.clone());
    assert!(!theirs.user().is_admin);
    // Not an admin: forbidden, and still signed in.
    let e = admin_users(&c2, &theirs).await.unwrap_err();
    assert_eq!(e.code(), Some(ErrorCode::Forbidden));
    assert!(opnterm_state::admin_forbidden(&e));
    assert!(!theirs.is_signed_out());

    // The user list: no Disable for yourself (the server refuses it too).
    let users = admin_users(&c, &shared).await.unwrap().users;
    assert_eq!(users.len(), 2);
    let rows = admin_rows(&users, shared.user().id);
    let mine = rows.iter().find(|r| r.you).unwrap();
    assert_eq!(mine.action, None);
    let e = admin_set_disabled(&c, &shared, shared.user().id, true)
        .await
        .unwrap_err();
    assert!(e.code().is_some());
    assert!(!shared.is_signed_out());
    let row = rows
        .iter()
        .find(|r| r.email == "coworker@example.com")
        .unwrap();
    assert_eq!(row.action, Some(("Disable", true)));

    // Disable them: their next refresh fails and the app shows signed out.
    admin_set_disabled(&c, &shared, row.id, true).await.unwrap();
    let theirs = expired(&worker.session);
    let e = fresh_access(&c2, &theirs).await.unwrap_err();
    assert!(e.is_signed_out(), "{e:?}");
    assert!(theirs.is_signed_out());
    let users = admin_users(&c, &shared).await.unwrap().users;
    let rows = admin_rows(&users, shared.user().id);
    let row = rows
        .iter()
        .find(|r| r.email == "coworker@example.com")
        .unwrap();
    assert!(row.details.contains("disabled"));
    assert_eq!(row.action, Some(("Enable", false)));

    let mut all = c.transport().requests();
    all.extend(c2.transport().requests());
    for p in [
        paths::ADMIN_SETTINGS,
        paths::ADMIN_INVITES,
        paths::ADMIN_USERS,
    ] {
        assert!(all.iter().any(|r| r.path == p), "{p} covered");
    }
    let mut secrets = secrets_of("admin", PW, &me.header, &me, &rk);
    secrets.extend(secrets_of(
        "coworker",
        PW,
        &worker.header,
        &worker,
        &worker_rk,
    ));
    check(&all, &secrets);
}

#[test]
fn sign_out_revokes_this_device() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let c = connect(&s);
        let (me, rk) = first_admin(&s, &c).await;
        let shared = SharedSession::new(me.session.clone());
        sign_out(&c, &shared).await.unwrap();
        assert!(shared.is_signed_out());
        assert!(
            resume_session(&c, &me.session.refresh_token)
                .await
                .unwrap()
                .is_none()
        );
        // Signing in again (the same account) works and gives the same
        // vault header.
        let again = signed_in(sign_in(&c, "admin@example.com", PW, "Mac").await.unwrap());
        assert!(opnterm_state::same_account(&me.header, &again.header));
        check(
            &c.transport().requests(),
            &secrets_of("me", PW, &me.header, &me, &rk),
        );
    });
}

/// The app's lock rule keeps every refresh token single-use: the vault does
/// not lock while a call runs or a rotated token is not stored, so the
/// next unlock resumes with the newest token (an old one would revoke the
/// session).
#[test]
fn no_refresh_token_is_sent_twice_across_lock_and_unlock() {
    use opnterm_state::{SessionLockState, lock_must_wait};
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let c = connect(&s);
        let (me, _) = first_admin(&s, &c).await;
        // The rotation whose refresh token the vault holds.
        let mut saved = 0;
        let shared = expired(&me.session);
        let gate = |shared: &SharedSession, saved: u64| {
            lock_must_wait(
                &[SessionLockState {
                    busy: shared.is_busy(),
                    rotation: shared.rotation(),
                    saved_rotation: saved,
                }],
                false,
            )
        };
        assert!(!gate(&shared, saved));
        // A Settings action starts (the app takes the guard before spawning).
        let busy = shared.begin();
        assert!(gate(&shared, saved), "lock waits while it runs");
        admin_users(&c, &shared).await.unwrap(); // refreshes: rotation 1
        drop(busy);
        assert!(
            gate(&shared, saved),
            "lock waits until the new token is stored"
        );
        saved = shared.rotation();
        let stored = shared.refresh_token();
        assert!(!gate(&shared, saved), "now it may lock");
        // Lock (the session is dropped), unlock: resume with the stored token.
        drop(shared);
        let resumed = resume_session(&c, &stored)
            .await
            .unwrap()
            .expect("the stored token is the newest: not revoked");
        let again = SharedSession::new(resumed);
        admin_users(&c, &again).await.unwrap();
        // A sync round counts as a call too: lock waits for it, and for its
        // rotated token to be stored.
        let mut saved = again.rotation();
        let synced = expired(&again.session());
        let (vault, _, _, _) =
            opnterm_vault::create_server_vault("local only", client_kdf()).unwrap();
        let store = opnterm_core::store::Store::open_in_memory().unwrap();
        let busy = synced.begin();
        assert!(gate(&synced, saved), "lock waits while a sync round runs");
        let mut adapter = AccountStore {
            store: &store,
            vault: &vault,
            account: opnterm_core::ids::AccountId(me.session.user.id),
            workspaces: vec![],
            shared: vec![],
        };
        sync_round(&c, &synced, &vault, &mut adapter).await.unwrap();
        drop(busy);
        assert!(gate(&synced, saved), "and until its new token is stored");
        saved = synced.rotation();
        assert!(!gate(&synced, saved));
        // Every refresh token went to the server at most once.
        let sent: Vec<String> = c
            .transport()
            .requests()
            .into_iter()
            .filter(|r| r.path == paths::TOKEN_REFRESH)
            .map(|r| {
                r.body.unwrap()["refresh_token"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        let mut unique = sent.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(sent.len(), 3);
        assert_eq!(unique.len(), sent.len(), "no refresh token sent twice");
    });
}

#[test]
fn admin_sets_up_backups_from_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let s = Server::start_with(
        dir.path(),
        &random_secret(),
        &[("OPNTERM_BACKUP_DIR", backups.path().to_str().unwrap())],
    );
    runtime().block_on(backups_with(&s));
}

async fn backups_with(s: &Server) {
    use opnterm_proto::{BackupSchedule, BackupSettings, BackupTarget};
    let c = connect(s);
    let (me, rk) = first_admin(s, &c).await;
    let shared = SharedSession::new(me.session.clone());
    let st = admin_backup_status(&c, &shared).await.unwrap();
    assert!(st.settings.is_none() && st.key_id.is_none());
    let want = BackupSettings {
        schedule: BackupSchedule::Weekly {
            weekday: 6,
            hour: 2,
        },
        keep: 5,
        target: BackupTarget::Local,
    };
    // A wrong password is caught on this device; nothing is sent.
    let before = c.transport().requests().len();
    let e = admin_set_backup(&c, &shared, &me.header, "not my password", want.clone())
        .await
        .unwrap_err();
    assert!(
        matches!(e, SyncError::WrongPassword | SyncError::Vault(_)),
        "{e:?}"
    );
    assert_eq!(c.transport().requests().len(), before);
    let st = admin_set_backup(&c, &shared, &me.header, PW, want.clone())
        .await
        .unwrap();
    assert_eq!(st.settings, Some(want));
    let key = admin_new_backup_key(&c, &shared, &me.header, PW)
        .await
        .unwrap();
    assert!(
        !format!("{key:?}").contains(&key.key),
        "Debug redacts the key"
    );
    admin_backup_run(&c, &shared).await.unwrap();
    let mut st = admin_backup_status(&c, &shared).await.unwrap();
    for _ in 0..200 {
        if !st.running && st.last_run.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        st = admin_backup_status(&c, &shared).await.unwrap();
    }
    assert!(st.last_run.as_ref().is_some_and(|r| r.ok), "{st:?}");
    assert_eq!(st.key_id.as_deref(), Some(key.key_id.as_str()));
    assert_eq!(st.backups.len(), 1);
    let summary = opnterm_state::backup_summary(&st);
    assert_eq!(summary.tone, opnterm_state::StatusTone::Good);
    // Nothing secret left the device: only the auth key, as for two-factor.
    check(
        &c.transport().requests(),
        &secrets_of("admin", PW, &me.header, &me, &rk),
    );
}

/// The session limits of a server started without the environment's.
const DEFAULT_LIMITS: opnterm_proto::server_sessions::Limits =
    opnterm_proto::server_sessions::Limits {
        max_per_user: 20,
        max_total: 200,
        idle_hours: 8,
        idle_tmux_hours: 24,
    };
