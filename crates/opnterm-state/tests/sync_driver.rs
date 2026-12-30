// SPDX-License-Identifier: GPL-3.0-or-later
//! When sync runs, and AppData's part in a round.
mod sync_common;

use opnterm_core::ids::AccountId;
use opnterm_core::model::WorkspaceKind;
use opnterm_core::store::Store;
use opnterm_state::{
    AppData, DEBOUNCE_MS, POLL_MS, ServerStatus, StatusTone, SyncDriver, SyncStatus,
    signed_out_note, sync_dot,
};
use opnterm_sync::{RoundReport, SyncError};
use opnterm_vault::create_server_vault;
use sync_common::*;
use uuid::Uuid;

fn a() -> AccountId {
    AccountId(Uuid::from_u128(1))
}

fn ok() -> RoundReport {
    RoundReport::default()
}

#[test]
fn unlock_triggers_round() {
    let mut d = SyncDriver::default();
    assert!(d.on_tick(0).is_empty());
    d.on_unlock(a());
    assert_eq!(d.on_tick(0), vec![a()]);
    assert_eq!(d.status(a()), Some(&SyncStatus::Syncing));
    d.on_round_done(a(), Ok(&ok()), 100);
    assert_eq!(d.status(a()), Some(&SyncStatus::Idle { last: Some(100) }));
    assert!(d.on_tick(200).is_empty());
}

#[test]
fn local_change_debounced_2s() {
    let mut d = SyncDriver::default();
    d.on_unlock(a());
    d.on_tick(0);
    d.on_round_done(a(), Ok(&ok()), 0);
    d.on_local_change(a(), 1_000);
    d.on_local_change(a(), 1_500);
    assert!(d.on_tick(1_500 + DEBOUNCE_MS - 1).is_empty());
    assert_eq!(d.on_tick(1_500 + DEBOUNCE_MS), vec![a()]);
}

#[test]
fn poll_every_60s() {
    let mut d = SyncDriver::default();
    d.on_unlock(a());
    d.on_tick(0);
    d.on_round_done(a(), Ok(&ok()), 10);
    assert!(d.on_tick(10 + POLL_MS - 1).is_empty());
    assert_eq!(d.on_tick(10 + POLL_MS), vec![a()]);
}

#[test]
fn one_round_at_a_time() {
    let mut d = SyncDriver::default();
    d.on_unlock(a());
    assert_eq!(d.on_tick(0), vec![a()]);
    // Changes and "Sync now" while it runs: no second round...
    d.on_local_change(a(), 1);
    d.request(a());
    assert!(d.on_tick(10 * POLL_MS).is_empty());
    assert!(d.is_running(a()));
    // ...but the change made meanwhile is synced after it.
    d.on_local_change(a(), 50);
    d.on_round_done(a(), Ok(&ok()), 100);
    assert_eq!(d.on_tick(50 + DEBOUNCE_MS), vec![a()]);
}

#[test]
fn backoff_and_reset() {
    let mut d = SyncDriver::default();
    let err = SyncError::Protocol("x".into());
    d.on_unlock(a());
    let mut t = 0;
    for wait in [5_000, 30_000, 120_000, 120_000] {
        assert_eq!(d.on_tick(t), vec![a()], "at {t}");
        d.on_round_done(a(), Err(&err), t);
        assert!(matches!(d.status(a()), Some(SyncStatus::Error(_))));
        assert!(d.on_tick(t + wait - 1).is_empty());
        t += wait;
    }
    assert_eq!(d.on_tick(t), vec![a()]);
    d.on_round_done(a(), Ok(&ok()), t);
    // Reset: the next error waits 5 s again.
    d.request(a());
    d.on_tick(t);
    d.on_round_done(a(), Err(&err), t);
    assert_eq!(d.on_tick(t + 5_000), vec![a()]);
}

#[test]
fn signed_out_stops_scheduling() {
    let mut d = SyncDriver::default();
    d.on_unlock(a());
    d.on_tick(0);
    d.on_round_done(a(), Err(&SyncError::SignedOut), 0);
    assert!(!d.knows(a()));
    d.request(a());
    d.on_local_change(a(), 1);
    assert!(d.on_tick(100 * POLL_MS).is_empty());
    // Signed in again.
    d.on_unlock(a());
    assert_eq!(d.on_tick(100 * POLL_MS), vec![a()]);
}

#[test]
fn offline_is_not_an_error() {
    let mut d = SyncDriver::default();
    d.on_unlock(a());
    d.on_tick(0);
    d.on_round_done(a(), Err(&SyncError::Network("down".into())), 0);
    assert_eq!(d.status(a()), Some(&SyncStatus::Offline));
    let (tone, tip) = sync_dot(Some(ServerStatus::SignedIn), d.status(a()));
    assert_eq!(tone, StatusTone::Neutral);
    assert!(tip.starts_with("Offline"));
    // Retried on the normal schedule (a change soon, else the poll).
    d.on_local_change(a(), 100);
    assert_eq!(d.on_tick(100 + DEBOUNCE_MS), vec![a()]);
}

#[test]
fn locking_mid_round_forgets_the_account() {
    let mut d = SyncDriver::default();
    d.on_unlock(a());
    d.on_tick(0);
    d.on_lock(a());
    assert!(d.on_tick(POLL_MS).is_empty());
    d.on_round_done(a(), Err(&SyncError::SignedOut), 10);
    assert!(!d.knows(a()));
    assert!(d.status(a()).is_none());
}

#[test]
fn dot_states() {
    let idle = SyncStatus::Idle { last: Some(0) };
    assert_eq!(
        sync_dot(Some(ServerStatus::SignedIn), Some(&idle)).0,
        StatusTone::Good
    );
    assert!(
        sync_dot(Some(ServerStatus::SignedIn), Some(&idle))
            .1
            .starts_with("Synced at ")
    );
    assert_eq!(
        sync_dot(Some(ServerStatus::SignedIn), Some(&SyncStatus::Syncing)).0,
        StatusTone::Busy
    );
    assert_eq!(
        sync_dot(Some(ServerStatus::SignedOut), None),
        (StatusTone::Bad, signed_out_note())
    );
    // The hosts still show while signed out: the note says what they are.
    assert!(signed_out_note().contains("the copy on this "));
    let e = SyncStatus::Error("Too large".into());
    assert_eq!(
        sync_dot(Some(ServerStatus::SignedIn), Some(&e)),
        (StatusTone::Bad, "Too large".into())
    );
}

#[test]
fn local_workspaces_never_scheduled() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (local, _) = d
        .create_workspace("Local", WorkspaceKind::Local, "pw", KDF)
        .unwrap();
    d.save_host(&host(local, "printer")).unwrap();
    assert!(d.take_changed_accounts().is_empty());
    assert!(d.accounts().is_empty());
}

#[test]
fn server_changes_are_noted_once() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let (mut d, ws) = device(&header, user, "me@example.com");
    assert!(d.take_changed_accounts().is_empty());
    d.save_host(&host(ws, "web")).unwrap();
    d.save_host(&host(ws, "db")).unwrap();
    assert_eq!(d.take_changed_accounts(), vec![AccountId(user)]);
    assert!(d.take_changed_accounts().is_empty());
}

#[test]
fn new_device_adopts_the_accounts_workspace_and_its_name() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (mut a, wa) = device(&header, user, "Home");
    a.save_host(&host(wa, "nas")).unwrap();
    round(&mut a, acct, &server);
    assert_eq!(server.items.borrow().len(), 2, "the host and the name");

    // B signed in: an empty workspace of its own, dropped for A's.
    let (mut b, wb) = device(&header, user, "me@example.com");
    let r = round(&mut b, acct, &server);
    assert_eq!(r.pushed, 0, "B uploads nothing of its empty workspace");
    assert!(b.workspace(wb).is_none());
    assert_eq!(b.workspaces_of(acct), vec![wa]);
    assert_eq!(b.workspace(wa).unwrap().name, "Home");
    assert_eq!(b.snapshot(wa).unwrap().hosts[0].name, "nas");
    assert!(b.is_unlocked(wa));
    assert_eq!(server.items.borrow().len(), 2);
}

#[test]
fn a_workspace_with_data_becomes_one_more() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let (mut a, wa) = device(&header, user, "Home");
    a.save_host(&host(wa, "nas")).unwrap();
    round(&mut a, acct, &server);
    let (mut b, wb) = device(&header, user, "Work");
    b.save_host(&host(wb, "jira")).unwrap();
    round(&mut b, acct, &server);
    assert_eq!(b.workspaces_of(acct).len(), 2);
    // A learns of B's workspace on its next round.
    round(&mut a, acct, &server);
    let mut names: Vec<String> = a
        .workspaces_of(acct)
        .into_iter()
        .map(|w| a.workspace(w).unwrap().name.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["Home", "Work"]);
    assert_eq!(a.snapshot(wb).unwrap().hosts[0].name, "jira");
}

#[test]
fn a_locked_account_has_no_store_for_sync() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let (mut d, ws) = device(&header, user, "Home");
    assert!(d.account_store(AccountId(user)).is_some());
    d.lock(ws);
    assert!(d.account_store(AccountId(user)).is_none());
}

#[test]
fn a_move_before_the_round_shows_as_switching_over() {
    let mut d = SyncDriver::default();
    d.on_unlock(a());
    d.on_moving(a(), true);
    assert_eq!(d.status(a()), None, "not running");
    assert_eq!(d.on_tick(0), vec![a()]);
    d.on_moving(a(), true);
    assert_eq!(
        sync_dot(Some(ServerStatus::SignedIn), d.status(a())),
        (StatusTone::Busy, "Switching over\u{2026}".into())
    );
    d.on_moving(a(), false);
    assert_eq!(d.status(a()), Some(&SyncStatus::Syncing));
}

/// Following a server that went back, as the app does it: a copy first, then
/// the server's data; a workspace made since is gone, and says which hosts'
/// tabs to close.
#[test]
fn following_keeps_a_copy_and_drops_what_was_made_since() {
    let (_v, header, _r, _a) = create_server_vault("pw", KDF).unwrap();
    let user = Uuid::new_v4();
    let acct = AccountId(user);
    let server = Server::default();
    let dir = tempfile::tempdir().unwrap();
    let store = opnterm_core::store::Store::open(&dir.path().join("opnterm.db")).unwrap();
    let (mut d, ws) = device_on(store, &header, user, "Home");
    d.save_host(&host(ws, "kept")).unwrap();
    round(&mut d, acct, &server);
    let backup = (server.items.borrow().clone(), *server.revision.borrow());

    let made = d.create_server_workspace(acct, "Work").unwrap();
    let gone = host(made, "jira");
    d.save_host(&gone).unwrap();
    d.save_host(&host(ws, "since")).unwrap();
    round(&mut d, acct, &server);
    round(&mut d, acct, &server);
    assert_eq!(d.workspaces_of(acct).len(), 2);

    *server.items.borrow_mut() = backup.0;
    *server.revision.borrow_mut() = backup.1;
    let copy = d.copy_before_following().unwrap().unwrap();
    // Without links: a Mac's temporary folder is one, and SQLite names the
    // file behind it.
    assert_eq!(
        copy.parent().unwrap().canonicalize().unwrap(),
        dir.path().join("before-rollback").canonicalize().unwrap()
    );
    let removed = follow(&mut d, acct, &server);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].name, "Work");
    assert_eq!(removed[0].hosts, [gone.id]);
    assert_eq!(d.workspaces_of(acct), [ws]);
    let names: Vec<&str> = d
        .snapshot(ws)
        .unwrap()
        .hosts
        .iter()
        .map(|h| h.name.as_str())
        .collect();
    assert_eq!(names, ["kept"]);
    // The copy is a whole database with what was here.
    let old = opnterm_core::store::Store::open(&copy).unwrap();
    assert_eq!(old.workspaces().unwrap().len(), 2);
    // The newest three copies stay.
    for _ in 0..4 {
        d.copy_before_following().unwrap();
    }
    let copies = std::fs::read_dir(dir.path().join("before-rollback"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "db")
        })
        .count();
    assert_eq!(copies, 3);
}
