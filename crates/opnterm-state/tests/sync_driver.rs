// SPDX-License-Identifier: GPL-3.0-or-later
//! When sync runs, and AppData's part in a round.
use std::cell::RefCell;
use std::collections::BTreeMap;

use opnterm_core::ids::{AccountId, HostId, WorkspaceId};
use opnterm_core::model::{Host, HostSettings, Protocol, WorkspaceKind};
use opnterm_core::order::OrderKey;
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::store::Store;
use opnterm_proto::{
    B64, ErrorCode, PullResponse, PushRequest, PushResponse, PushResult, SyncItem,
};
use opnterm_state::{
    AppData, DEBOUNCE_MS, POLL_MS, ServerStatus, StatusTone, SyncDriver, SyncStatus, sync_dot,
};
use opnterm_sync::{NetRequest, NetResponse, Round, RoundReport, SyncError};
use opnterm_vault::{KdfParams, VaultHeader, create_server_vault};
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
        sync_dot(Some(ServerStatus::SignedOut), None).0,
        StatusTone::Bad
    );
    let e = SyncStatus::Error("Too large".into());
    assert_eq!(
        sync_dot(Some(ServerStatus::SignedIn), Some(&e)),
        (StatusTone::Bad, "Too large".into())
    );
}

// ----- AppData's part in a round -----

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};
const URL: &str = "https://opnterm.example.net";

/// id -> (version, revision, ciphertext)
type Items = BTreeMap<Uuid, (u64, u64, Vec<u8>)>;

/// A server that accepts everything in order (enough for these tests).
#[derive(Default)]
struct Server {
    items: RefCell<Items>,
    revision: RefCell<u64>,
    requests: RefCell<usize>,
}

impl Server {
    fn answer(&self, req: NetRequest) -> NetResponse {
        *self.requests.borrow_mut() += 1;
        match req {
            NetRequest::Pull { since } => {
                let mut items: Vec<SyncItem> = self
                    .items
                    .borrow()
                    .iter()
                    .filter(|(_, (_, r, _))| *r > since)
                    .map(|(id, (v, r, c))| SyncItem {
                        id: *id,
                        version: *v,
                        revision: *r,
                        ciphertext: B64(c.clone()),
                    })
                    .collect();
                items.sort_by_key(|i| i.revision);
                NetResponse::Pull(PullResponse {
                    items,
                    server_revision: *self.revision.borrow(),
                    has_more: false,
                })
            }
            NetRequest::Push(PushRequest { items }) => {
                let mut results = Vec::new();
                for i in items {
                    let mut items = self.items.borrow_mut();
                    match items.get(&i.id) {
                        Some((v, ..)) if *v != i.base_version => {
                            results.push(PushResult::Rejected {
                                id: i.id,
                                code: ErrorCode::BadRequest,
                            })
                        }
                        _ => {
                            *self.revision.borrow_mut() += 1;
                            let r = *self.revision.borrow();
                            items.insert(i.id, (i.version, r, i.ciphertext.0));
                            results.push(PushResult::Accepted {
                                id: i.id,
                                revision: r,
                            });
                        }
                    }
                }
                NetResponse::Push(PushResponse {
                    results,
                    server_revision: *self.revision.borrow(),
                })
            }
        }
    }
}

/// What the app's round task does, without the threads.
fn round(d: &mut AppData, a: AccountId, server: &Server) -> RoundReport {
    let mut round = Round::new();
    let mut hooked = false;
    loop {
        if !hooked && round.pull_done() {
            hooked = true;
            let infos = round.report().workspace_infos.clone();
            d.sync_pull_done(a, &infos).unwrap();
        }
        let req = {
            let (mut store, vault) = d.account_store(a).unwrap();
            round.next(&mut store, vault).unwrap()
        };
        let Some(req) = req else { break };
        let resp = server.answer(req);
        let (mut store, vault) = d.account_store(a).unwrap();
        round.handle(&mut store, vault, resp).unwrap();
    }
    let report = round.into_report();
    d.sync_round_done(a, &report.changed).unwrap();
    report
}

fn device(header: &VaultHeader, user: Uuid, name: &str) -> (AppData, WorkspaceId) {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let ws = d
        .add_server_workspace(
            name,
            URL,
            header.unlock("pw").unwrap(),
            header.clone(),
            &ServerSessionRecord {
                email: "me@example.com".into(),
                user_id: user,
                refresh_token: Secret::from("r"),
                device_name: "Mac".into(),
            },
        )
        .unwrap();
    (d, ws)
}

fn host(ws: WorkspaceId, name: &str) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder: None,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: "10.0.0.1".into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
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
