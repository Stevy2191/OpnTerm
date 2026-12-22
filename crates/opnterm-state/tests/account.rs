// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings → Workspaces: account forms, two-factor steps, sign in again,
//! duplicate accounts, admin rows and the resume verdicts.

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::model::{HostSettings, Workspace, WorkspaceKind};
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_proto::{AdminUser, ApiError, ErrorCode};
use opnterm_state::*;
use opnterm_sync::SyncError;
use opnterm_vault::{KdfParams, create_server_vault};
use uuid::Uuid;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};
const URL: &str = "https://opnterm.example.net";
const PW: &str = "pw for the server account";

fn api(code: ErrorCode) -> SyncError {
    SyncError::Api(ApiError {
        code,
        message: String::new(),
        retry_after: None,
        key_fp: None,
    })
}

fn record(token: &str) -> ServerSessionRecord {
    ServerSessionRecord {
        email: "me@example.com".into(),
        user_id: Uuid::new_v4(),
        refresh_token: Secret::from(token),
        device_name: "Mac".into(),
        sessions_key: None,
    }
}

fn server_ws(name: &str, url: &str) -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: name.into(),
        kind: WorkspaceKind::Server { url: url.into() },
        defaults: HostSettings::default(),
    }
}

#[test]
fn password_change_form() {
    let mut f = ServerPasswordFlow::default();
    assert!(!f.submit("", "a new long password", "a new long password"));
    assert_eq!(
        f.error.as_deref(),
        Some("Enter your current master password.")
    );
    assert!(!f.submit("old password!", "short", "short"));
    assert!(f.error.as_deref().unwrap().starts_with("Use at least"));
    assert!(!f.submit("old password!", "a new long password", "a different one!!"));
    assert_eq!(f.error.as_deref(), Some("The two passwords do not match."));
    assert!(!f.submit("same password!!", "same password!!", "same password!!"));
    assert_eq!(
        f.error.as_deref(),
        Some("The new password is the same as the current one.")
    );
    assert!(f.submit(
        "old password!",
        "a new long password",
        "a new long password"
    ));
    assert!(f.busy && f.error.is_none());
    // No second submit while busy.
    assert!(!f.submit(
        "old password!",
        "a new long password",
        "a new long password"
    ));
    f.result(Err(SyncError::WrongPassword));
    assert!(!f.busy && !f.done);
    assert_eq!(
        f.error.as_deref(),
        Some("That is not the current master password.")
    );
    assert!(f.submit(
        "old password!",
        "a new long password",
        "a new long password"
    ));
    f.result(Ok(()));
    assert!(f.done && !f.busy);
    assert!(f.done_text().contains("other computers"));
}

#[test]
fn two_factor_setup_steps() {
    let mut f = TotpSetupFlow::default();
    assert_eq!(f.step, TotpSetupStep::Password);
    assert!(!f.submit_password(""));
    assert!(f.error.is_some());
    assert!(f.submit_password(PW));
    assert!(f.busy);
    f.started(Err(SyncError::WrongPassword));
    assert_eq!(f.step, TotpSetupStep::Password);
    assert!(f.submit_password(PW));
    f.started(Ok(()));
    assert_eq!(f.step, TotpSetupStep::Scan);
    assert!(f.can_cancel());
    assert_eq!(f.submit_code("12345"), None);
    assert!(f.error.is_some());
    assert_eq!(f.submit_code("123 456").as_deref(), Some("123456"));
    f.confirmed(Err(api(ErrorCode::TotpInvalid)));
    assert_eq!(f.step, TotpSetupStep::Scan);
    assert!(f.submit_code("654321").is_some());
    f.confirmed(Ok(()));
    assert_eq!(f.step, TotpSetupStep::Codes { stored: false });
    // The codes are shown once: no cancel, no lock, no finish until stored.
    assert!(f.shows_one_time_secret());
    assert!(!f.can_cancel());
    assert!(!f.finish());
    f.toggle_stored();
    assert!(f.finish());
    assert_eq!(f.step, TotpSetupStep::Done);
    assert!(!f.shows_one_time_secret());
}

#[test]
fn two_factor_setup_signed_out_ends_the_dialog() {
    let mut f = TotpSetupFlow::default();
    assert!(f.submit_password(PW));
    f.started(Err(SyncError::SignedOut));
    assert_eq!(f.step, TotpSetupStep::Done);
    assert_eq!(
        f.error.as_deref(),
        Some("You are signed out. Sign in again.")
    );
}

#[test]
fn two_factor_off_form() {
    let mut f = TotpDisableFlow::default();
    assert_eq!(f.submit("", "123456"), None);
    assert_eq!(
        f.error.as_deref(),
        Some("Enter your current master password.")
    );
    assert_eq!(f.submit(PW, ""), None);
    assert!(f.error.as_deref().unwrap().contains("recovery code"));
    assert_eq!(f.submit(PW, "12 34 56").as_deref(), Some("123456"));
    f.result(Err(SyncError::TwoFactorLocked));
    assert!(!f.done);
    assert!(f.error.as_deref().unwrap().contains("cannot be turned off"));
    // A recovery code is taken as typed (trimmed).
    assert_eq!(
        f.submit(PW, "  abcd-efgh-1234 ").as_deref(),
        Some("abcd-efgh-1234")
    );
    f.result(Ok(()));
    assert!(f.done);
}

#[test]
fn duplicate_accounts_are_refused() {
    let w = vec![server_ws("me@example.com", URL)];
    assert_eq!(account_workspace(&w, URL, "Me@Example.com "), Some(w[0].id));
    assert_eq!(account_workspace(&w, URL, "other@example.com"), None);
    assert_eq!(
        account_workspace(&w, "https://other.example.net", "me@example.com"),
        None
    );

    let mut f = AddServerFlow::connect().with_existing(&w);
    assert!(matches!(f.submit_address(URL), AddressAction::Check(_)));
    f.server_checked(Ok(opnterm_proto::InfoResponse {
        server_version: "0.3.1".into(),
        api_version: 1,
        registration_open: true,
        setup_needed: false,
        require_2fa: false,
        sessions_key: None,
        browser_terminals: None,
        remember_days: None,
        monitoring: None,
        device_unlock: None,
        account_unlock: None,
        history_days: None,
    }));
    assert_eq!(f.submit_sign_in("ME@example.com", PW), None);
    assert_eq!(f.error.as_deref(), Some(ALREADY_ADDED));
    assert!(ALREADY_ADDED.contains("Settings \u{2192} Workspaces"));
    assert!(!f.busy);
    // Another account on the same server is fine.
    assert!(f.submit_sign_in("other@example.com", PW).is_some());
}

#[test]
fn sign_in_again_flow_reuses_the_workspace() {
    let addr = opnterm_sync::ServerAddress::parse(URL).unwrap();
    let mut f = AddServerFlow::sign_in_again(addr, "me@example.com");
    assert_eq!(f.step, ServerStep::Account);
    assert_eq!(f.tab, AccountTab::SignIn);
    assert!(f.is_sign_in_again());
    // No tab switch, no going back to the address.
    f.set_tab(AccountTab::CreateAccount);
    assert_eq!(f.tab, AccountTab::SignIn);
    f.back();
    assert_eq!(f.step, ServerStep::Account);
    // The account's own workspace is not a duplicate here.
    assert!(f.submit_sign_in("me@example.com", PW).is_some());
}

#[test]
fn signing_in_again_updates_the_same_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = AppData::open(&dir.path().join("d.db")).unwrap();
    let (vault, header, _, _) = create_server_vault(PW, KDF).unwrap();
    let ws = d
        .add_server_workspace("me@example.com", URL, vault, header.clone(), &record("r1"))
        .unwrap();
    // Signed out: the record is gone, the workspace and header stay.
    d.clear_server_session(ws).unwrap();
    d.set_server_status(ws, ServerStatus::SignedOut);

    // The password was changed on another computer: the fetched header is
    // new, the account the same.
    let v2 = header.unlock(PW).unwrap();
    let (new_header, _) = v2
        .change_server_password(&header, "the new password")
        .unwrap();
    let fetched = new_header.unlock("the new password").unwrap();
    assert!(same_account(&header, &new_header));
    let n = d.workspaces().len();
    apply_sign_in_again(&mut d, ws, fetched, new_header.clone(), &record("r2")).unwrap();
    assert_eq!(d.workspaces().len(), n, "no second workspace");
    assert_eq!(d.header(ws), Some(&new_header), "the new header is cached");
    assert_eq!(d.server_status(ws), Some(ServerStatus::SignedIn));
    assert_eq!(
        d.server_session(ws)
            .unwrap()
            .unwrap()
            .refresh_token
            .expose(),
        "r2"
    );

    // A pinned sessions key survives signing in again; only trusting a new
    // one by hand replaces it.
    pin_sessions_key(&mut d, ws, [5u8; 32]).unwrap();
    let mut again = record("r2b");
    again.sessions_key = Some([6u8; 32]);
    let v2 = new_header.unlock("the new password").unwrap();
    apply_sign_in_again(&mut d, ws, v2, new_header.clone(), &again).unwrap();
    let rec = d.server_session(ws).unwrap().unwrap();
    assert_eq!(
        (rec.refresh_token.expose(), rec.sessions_key),
        ("r2b", Some([5u8; 32]))
    );
    pin_sessions_key(&mut d, ws, [6u8; 32]).unwrap();
    assert_eq!(
        d.server_session(ws).unwrap().unwrap().sessions_key,
        Some([6u8; 32])
    );

    // While locked: signing in unlocks it too.
    d.lock(ws);
    let v3 = new_header.unlock("the new password").unwrap();
    apply_sign_in_again(&mut d, ws, v3, new_header.clone(), &record("r3")).unwrap();
    assert!(d.is_unlocked(ws));
    assert_eq!(d.server_status(ws), Some(ServerStatus::SignedIn));

    // Another account's vault is refused, nothing changes.
    let (other_vault, other_header, _, _) = create_server_vault(PW, KDF).unwrap();
    assert!(!same_account(&header, &other_header));
    let e = apply_sign_in_again(&mut d, ws, other_vault, other_header, &record("x")).unwrap_err();
    assert!(e.contains("different account"), "{e}");
    assert_eq!(d.header(ws), Some(&new_header));
    assert_eq!(
        d.server_session(ws)
            .unwrap()
            .unwrap()
            .refresh_token
            .expose(),
        "r3"
    );
    // A fetched header that is not a server vault's is refused too.
    assert_eq!(account_workspace_by_header(&d, &new_header), Some(ws));

    // A reset with the recovery key (here or on the web) changes the whole
    // header, the recovery part too: the server's user id still says it is
    // this workspace's account.
    let v = new_header.unlock("the new password").unwrap();
    let reset = v
        .reset_server_password("the password after a reset", KDF)
        .unwrap();
    assert!(!same_account(&new_header, &reset.header));
    let user = d.account_of(ws).unwrap().0;
    assert_eq!(workspace_of_account(&d, &reset.header, user), Some(ws));
    assert_eq!(
        workspace_of_account(&d, &reset.header, Uuid::new_v4()),
        None
    );
    d.lock(ws);
    let fetched = reset.header.unlock("the password after a reset").unwrap();
    let mut rec = record("r4");
    rec.user_id = user;
    apply_sign_in_again(&mut d, ws, fetched, reset.header.clone(), &rec).unwrap();
    assert!(d.is_unlocked(ws));
    assert_eq!(d.header(ws), Some(&reset.header));
}

#[test]
fn admin_rows_hide_disabling_yourself() {
    let me = Uuid::new_v4();
    let them = Uuid::new_v4();
    let users = vec![
        AdminUser {
            id: me,
            email: "me@example.com".into(),
            is_admin: true,
            totp_enabled: true,
            disabled: false,
            created_at: 1_764_460_800, // 2025-11-30 UTC
            server_sessions: false,
            discovery: false,
            passkeys: None,
            moved: false,
        },
        AdminUser {
            id: them,
            email: "them@example.com".into(),
            is_admin: false,
            totp_enabled: false,
            disabled: true,
            created_at: 1_764_547_200,
            server_sessions: false,
            discovery: false,
            passkeys: None,
            moved: false,
        },
    ];
    let rows = admin_rows(&users, me);
    assert_eq!(rows.len(), 2);
    assert!(!rows[0].can_toggle, "no Disable for yourself");
    assert_eq!(rows[0].action, None);
    assert!(rows[0].details.contains("admin"));
    assert!(rows[0].details.contains("two-factor on"));
    assert!(rows[0].you);
    assert!(rows[1].can_toggle);
    assert_eq!(rows[1].action, Some(("Enable", false)));
    assert!(rows[1].details.contains("disabled"));
    assert!(rows[1].details.contains("two-factor off"));
    assert!(rows[0].created.contains("2025"));
    let enabled = AdminUser {
        disabled: false,
        ..users[1].clone()
    };
    assert_eq!(
        admin_rows(&[enabled], me)[0].action,
        Some(("Disable", true))
    );
    // Server sessions: allowed for yourself too (it is per account).
    assert_eq!(rows[0].sessions_action, ("Allow server sessions", true));
    let allowed = AdminUser {
        server_sessions: true,
        ..users[0].clone()
    };
    let r = &admin_rows(&[allowed], me)[0];
    assert_eq!(r.sessions_action, ("Stop server sessions", false));
    assert!(r.details.contains("server sessions allowed"));
}

#[test]
fn admin_texts() {
    let t = invite_expiry_text(1_765_065_600);
    assert!(t.starts_with("Single use, expires "), "{t}");
    assert!(t.contains("2025"), "{t}");
    assert!(admin_forbidden(&api(ErrorCode::Forbidden)));
    assert!(!admin_forbidden(&SyncError::Network("x".into())));
}

#[test]
fn status_tones_and_texts() {
    use ServerStatus::*;
    assert_eq!(SignedIn.tone(), StatusTone::Good);
    assert_eq!(Offline.tone(), StatusTone::Neutral);
    assert_eq!(Connecting.tone(), StatusTone::Busy);
    assert_eq!(SignedOut.tone(), StatusTone::Bad);
    assert_eq!(SignedOut.tooltip(), "Signed out \u{2014} sign in again");
    assert!(Offline.tooltip().contains("offline"));
    assert_eq!(account_state_text(None, true), "Locked");
    assert_eq!(account_state_text(Some(SignedIn), false), "Signed in");
    assert_eq!(account_state_text(None, false), "Connecting\u{2026}");
}

#[test]
fn resume_verdicts() {
    let a = AccountId(Uuid::new_v4());
    let mut t = ResumeTracker::default();
    // (b) A resume that ends after a lock and a new unlock (newer
    // generation, no other resume in flight) is applied, not signed out.
    assert!(t.start(a, 1));
    assert!(!t.start(a, 2), "never a second resume in flight");
    assert_eq!(t.finish(a, Some(2)), ResumeVerdict::ApplyLate);
    // Still locked when it ends: stale, sign that session out.
    assert!(t.start(a, 3));
    assert_eq!(t.finish(a, None), ResumeVerdict::Stale);
    assert!(t.start(a, 4));
    assert_eq!(t.finish(a, Some(4)), ResumeVerdict::Apply);

    // (c) An unlock that finds a resume in flight shows "connecting".
    assert_eq!(resume_start(None, false, true), ResumeStart::Start);
    assert_eq!(resume_start(None, true, true), ResumeStart::ShowConnecting);
    assert_eq!(
        resume_start(Some(ServerStatus::Connecting), true, true),
        ResumeStart::Nothing
    );
    assert_eq!(
        resume_start(Some(ServerStatus::SignedIn), false, true),
        ResumeStart::Nothing
    );
    assert_eq!(resume_start(None, false, false), ResumeStart::Nothing);
}

#[test]
fn lock_waits_for_server_work() {
    let idle = SessionLockState {
        busy: false,
        rotation: 2,
        saved_rotation: 2,
    };
    assert!(!lock_must_wait(&[idle], false));
    assert!(lock_must_wait(&[idle], true), "a resume is running");
    let busy = SessionLockState { busy: true, ..idle };
    assert!(lock_must_wait(&[idle, busy], false), "a call is running");
    let unsaved = SessionLockState {
        rotation: 3,
        ..idle
    };
    assert!(
        lock_must_wait(&[unsaved], false),
        "a new token is not stored"
    );
    assert!(!lock_must_wait(&[], false));
}

#[test]
fn invite_links_are_checked() {
    let tok = "AbCdEfGhIjKlMnOpQrStUvWxYz012345";
    let ok = invite_link_view(&format!("{URL}/invite/{tok}"), URL).unwrap();
    assert_eq!(ok.url, format!("{URL}/invite/{tok}"));
    assert_eq!(ok.warning, None);
    let other = invite_link_view(&format!("https://evil.example.com/invite/{tok}"), URL).unwrap();
    assert!(other.warning.unwrap().contains("evil.example.com"));
    assert!(invite_link_view(&format!("javascript:alert(1)//{tok}"), URL).is_err());
    assert!(invite_link_view(&format!("{URL}/setup/{tok}"), URL).is_err());
    assert!(invite_link_view(&format!("{URL}/invite/{tok}\u{202e}x"), URL).is_err());
    assert!(invite_link_view(&format!("ftp://x.example.com/invite/{tok}"), URL).is_err());
}

#[test]
fn forced_locks_do_not_wait() {
    // Auto-lock and ⌘L wait for server work, at most a minute.
    assert_eq!(lock_decision(false, false, 0), LockDecision::Lock);
    assert_eq!(lock_decision(false, true, 0), LockDecision::Wait);
    assert_eq!(lock_decision(false, true, 59), LockDecision::Wait);
    assert_eq!(
        lock_decision(false, true, LOCK_DEFER_MAX_SECS),
        LockDecision::Force
    );
    // Sleep and screen lock never wait.
    assert_eq!(lock_decision(true, true, 0), LockDecision::Force);
    assert_eq!(lock_decision(true, false, 0), LockDecision::Lock);
    // A forced lock signs out exactly the sessions with unfinished work.
    let idle = SessionLockState {
        busy: false,
        rotation: 1,
        saved_rotation: 1,
    };
    assert!(!idle.unsettled());
    assert!(SessionLockState { busy: true, ..idle }.unsettled());
    assert!(
        SessionLockState {
            rotation: 2,
            ..idle
        }
        .unsettled()
    );
}

#[test]
fn failed_token_save_does_not_block_locking() {
    // The session whose token could not be stored is signed out and
    // dropped (settle), so nothing is left to wait for.
    let unsaved = SessionLockState {
        busy: false,
        rotation: 3,
        saved_rotation: 2,
    };
    assert!(lock_must_wait(&[unsaved], false));
    assert_eq!(settle_action(false, unsaved, None), SettleAction::Store);
    assert_eq!(
        settle_action(false, unsaved, Some(false)),
        SettleAction::SignOut,
        "a failed save signs the session out instead of keeping it unsaved"
    );
    // Signed out, it is dropped: nothing is left to hold the lock.
    assert!(!lock_must_wait(&[], false));
    let saved = SessionLockState {
        saved_rotation: 3,
        ..unsaved
    };
    assert_eq!(settle_action(false, saved, None), SettleAction::Keep);
    assert_eq!(settle_action(true, saved, None), SettleAction::SignOut);
}

#[test]
fn running_on_the_server_rows() {
    use opnterm_proto::server_sessions::{Kind, Level, Protocol, Running};
    use opnterm_state::{ago_text, running_row};
    assert_eq!(ago_text(100, 90), "just now");
    assert_eq!(ago_text(1000, 1000 - 300), "5 min ago");
    assert_eq!(ago_text(10_000, 10_000 - 7200), "2 h ago");
    assert_eq!(ago_text(200_000, 200_000 - 86_400), "1 day ago");
    assert_eq!(ago_text(0, 10), "just now");
    let mut r = Running {
        id: uuid::Uuid::new_v4(),
        host: uuid::Uuid::new_v4(),
        level: Level::PerSession,
        kind: Kind::Terminal,
        protocol: Protocol::Ssh,
        address: "10.0.0.5".into(),
        port: 22,
        started: 1000,
        active: 1000,
        viewers: 0,
        title: Some(" vim ".into()),
    };
    let row = running_row(&r, Some("web"), 1000 + 120);
    assert_eq!(row.name, "web");
    assert_eq!(
        row.details,
        "vim \u{b7} started 2 min ago \u{b7} nobody attached"
    );
    assert!(row.can_attach);
    // Not in this vault: where it connected, and End only.
    r.viewers = 2;
    let row = running_row(&r, None, 1000);
    assert_eq!(row.name, "10.0.0.5:22");
    assert!(row.details.ends_with("2 devices attached"));
    assert!(!row.can_attach);
    // Files sessions are not attached to as a terminal.
    r.kind = Kind::Files;
    let row = running_row(&r, Some("web"), 1000);
    assert!(row.details.starts_with("Files"));
    assert!(!row.can_attach);
}

// ----- handing workspaces to the server (#131) -----

/// An unlocked account with one named workspace, signed in.
fn hub_account(sessions_key: Option<[u8; 32]>) -> (AppData, AccountId, WorkspaceId) {
    let (v, header, ..) = create_server_vault(PW, KDF).unwrap();
    let mut d = AppData::new(opnterm_core::store::Store::open_in_memory().unwrap()).unwrap();
    let mut rec = record("token");
    rec.sessions_key = sessions_key;
    let first = d
        .add_server_workspace("Home", URL, v, header, &rec)
        .unwrap();
    let a = d.account_of(first).unwrap();
    let ws = d.create_server_workspace(a, "Lab").unwrap();
    (d, a, ws)
}

fn key_of(d: &AppData, ws: WorkspaceId) -> Option<String> {
    let v = d.account_store(d.account_of(ws).unwrap()).unwrap().1;
    opnterm_core::repo::WorkspaceRepo {
        store: d.store(),
        vault: v,
        workspace: ws,
    }
    .workspace_key()
    .unwrap()
    .map(|k| k.fingerprint)
}

#[test]
fn finishing_a_move_saves_keys_and_pin() {
    use opnterm_core::workspace_key::workspace_key_id;
    let (mut d, a, ws) = hub_account(None);
    assert_eq!(d.unregistered(a).unwrap(), vec![ws]);
    let key = opnterm_vault::WorkspaceKey::generate();
    let fp = key.fingerprint();
    d.finish_move(
        a,
        opnterm_sync::hub_move::MoveReport {
            moved: true,
            pin: Some([7; 32]),
            new_keys: vec![(ws, key, 3)],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(key_of(&d, ws), Some(fp.clone()));
    let v = d.account_store(d.account_of(ws).unwrap()).unwrap().1;
    let id = workspace_key_id(ws);
    // As synced, at the version the server has.
    let rec = d.store().sync_record(v, ws, id).unwrap().unwrap();
    assert_eq!(rec.version, 3);
    assert_eq!(d.store().sync_base(ws, id).unwrap().unwrap().0, 3);
    let dirty = d.store().dirty_records(v, &[ws]).unwrap();
    assert!(dirty.iter().all(|r| r.id != id));
    assert_eq!(
        d.account_session(a).unwrap().unwrap().sessions_key,
        Some([7; 32])
    );
    assert!(d.unregistered(a).unwrap().is_empty());
    let input = d.move_input(a).unwrap();
    assert_eq!((input.user, input.pinned), (a.0, Some([7; 32])));
    assert_eq!(input.keys[&ws].fingerprint(), fp);
}

#[test]
fn a_dropped_key_is_deleted_locally() {
    let (mut d, a, ws) = hub_account(None);
    d.finish_move(
        a,
        opnterm_sync::hub_move::MoveReport {
            new_keys: vec![(ws, opnterm_vault::WorkspaceKey::generate(), 1)],
            ..Default::default()
        },
    )
    .unwrap();
    d.finish_move(
        a,
        opnterm_sync::hub_move::MoveReport {
            dropped: vec![ws],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(key_of(&d, ws), None);
    // Without a trace that would be pushed or keep the server's away.
    let v = d.account_store(d.account_of(ws).unwrap()).unwrap().1;
    let id = opnterm_core::workspace_key::workspace_key_id(ws);
    assert!(d.store().sync_record(v, ws, id).unwrap().is_none());
    assert!(d.store().sync_base(ws, id).unwrap().is_none());
    assert_eq!(d.unregistered(a).unwrap(), vec![ws]);
}

/// The empty workspace a sign-in makes goes when the account's own arrive:
/// it is never handed over. Nor is a Local one.
#[test]
fn only_real_server_workspaces_are_handed_over() {
    let (mut d, a, ws) = hub_account(None);
    d.create_local_workspace("Private", "a long local password", KDF)
        .unwrap();
    assert_eq!(d.workspaces().len(), 3);
    assert_eq!(d.unregistered(a).unwrap(), vec![ws]);
    assert_eq!(d.move_input(a).unwrap().server_workspaces, vec![ws]);
}

#[test]
fn a_deleted_workspace_waits_until_the_server_forgot_it() {
    let (mut d, a, ws) = hub_account(None);
    d.finish_move(
        a,
        opnterm_sync::hub_move::MoveReport {
            new_keys: vec![(ws, opnterm_vault::WorkspaceKey::generate(), 1)],
            ..Default::default()
        },
    )
    .unwrap();
    let info = opnterm_core::repo::workspace_info_id(ws);
    d.delete_workspace(ws).unwrap();
    assert!(
        d.deleted_workspaces(a).unwrap().is_empty(),
        "not pushed yet"
    );
    let stored = |d: &AppData| {
        let all = d.store().workspaces().unwrap();
        all.iter().any(|(w, _)| w.id == ws)
    };
    // The server took everything (its key record is never pushed).
    let (batch, v) = {
        let (_, v) = d.account_store(a).unwrap();
        let batch: Vec<_> = d
            .store()
            .dirty_records(v, &[ws])
            .unwrap()
            .into_iter()
            .map(|r| opnterm_core::sync_store::Applied::agreed(r, vec![1]))
            .collect();
        (batch, v)
    };
    assert!(batch.iter().any(|b| b.record.id == info));
    d.store().apply_synced(v, &batch, None).unwrap();
    assert_eq!(d.deleted_workspaces(a).unwrap(), vec![ws]);
    // The call to the server failed: it is tried again after the next round.
    d.sync_round_done(a, &[], &[ws]).unwrap();
    assert!(stored(&d));
    assert_eq!(d.deleted_workspaces(a).unwrap(), vec![ws]);
    d.sync_round_done(a, &[], &[]).unwrap();
    assert!(!stored(&d));
}

#[test]
fn hand_over_asks_once_and_remembers_the_answer() {
    use opnterm_sync::hub_move::{MoveReport, NOT_FINISHED};
    let not_moved = opnterm_proto::hub::NOT_MOVED;
    let a = AccountId(Uuid::from_u128(1));
    let mut h = HandOver::default();
    assert!(!h.due(a, false), "locked");
    h.on_unlock(a);
    assert!(h.due(a, false));
    // It asks, and rounds go on meanwhile without starting a move again.
    assert_eq!(h.answer(a, "SHA256:x"), None);
    assert_eq!(h.question(a), Some("SHA256:x"));
    assert_eq!(h.note(a), Some(not_moved));
    assert!(!h.due(a, false) && !h.due(a, true));
    // Not now: quiet until asked again or the next unlock.
    h.decline(a);
    assert_eq!((h.question(a), h.note(a)), (None, Some(not_moved)));
    assert!(!h.due(a, true));
    h.ask_again(a);
    assert!(h.due(a, false));
    assert_eq!(h.answer(a, "SHA256:x"), None);
    h.agree(a);
    assert!(h.due(a, false) && h.question(a).is_none());
    assert_eq!(h.answer(a, "SHA256:x"), Some(true));
    // Another key than the one agreed to asks again.
    assert_eq!(h.answer(a, "SHA256:y"), None);
    h.agree(a);
    let report = |note| MoveReport {
        note,
        ..Default::default()
    };
    h.finished(a, &report(Some(NOT_FINISHED)));
    assert_eq!(h.note(a), Some(NOT_FINISHED));
    assert!(h.due(a, false), "goes on at the next sync");
    h.finished(a, &report(None));
    assert_eq!(h.note(a), None);
    assert!(!h.due(a, false) && h.due(a, true), "a new workspace");
    // A key problem is shown, and tried again.
    let p = SyncError::SessionsKey(opnterm_sync::pin::KeyProblem::NoKey);
    assert!(h.failed(a, &p));
    assert!(h.note(a).unwrap().contains("no sessions key") && h.due(a, false));
    // Any other error is the round's.
    assert!(!h.failed(a, &SyncError::Network("x".into())));
    h.on_lock(a);
    assert!(h.note(a).is_none() && !h.due(a, true));
}
