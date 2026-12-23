// SPDX-License-Identifier: GPL-3.0-or-later
//! A small in-memory sync server and the app's round loop, for tests of
//! AppData's part in sync.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;

use opnterm_core::ids::{AccountId, HostId, WorkspaceId};
use opnterm_core::model::{Host, HostSettings, Protocol};
use opnterm_core::order::OrderKey;
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::store::Store;
use opnterm_proto::{
    B64, ErrorCode, PullResponse, PushRequest, PushResponse, PushResult, SyncItem,
};
use opnterm_state::AppData;
use opnterm_state::RemovedWorkspace;
use opnterm_sync::{NetRequest, NetResponse, Round, RoundReport};
use opnterm_vault::{KdfParams, VaultHeader};
use uuid::Uuid;

pub const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};
pub const URL: &str = "https://opnterm.example.net";

/// id -> (version, revision, ciphertext)
pub type Items = BTreeMap<Uuid, (u64, u64, Vec<u8>)>;

/// A server that accepts everything in order (enough for these tests).
#[derive(Default)]
pub struct Server {
    pub items: RefCell<Items>,
    pub revision: RefCell<u64>,
    pub requests: RefCell<usize>,
}

impl Server {
    pub fn answer(&self, req: NetRequest) -> NetResponse {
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
                        workspace: None,
                        seal: opnterm_proto::Seal::Account,
                    })
                    .collect();
                items.sort_by_key(|i| i.revision);
                NetResponse::Pull(PullResponse {
                    items,
                    server_revision: *self.revision.borrow(),
                    has_more: false,
                    rolled_back: None,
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
pub fn round(d: &mut AppData, a: AccountId, server: &Server) -> RoundReport {
    drive(Round::new(), d, a, server).0
}

/// The round after the person agreed to follow a server that went back.
pub fn follow(d: &mut AppData, a: AccountId, server: &Server) -> Vec<RemovedWorkspace> {
    drive(Round::following(), d, a, server).1
}

fn drive(
    mut round: Round,
    d: &mut AppData,
    a: AccountId,
    server: &Server,
) -> (RoundReport, Vec<RemovedWorkspace>) {
    let mut hooked = false;
    let mut gone = Vec::new();
    loop {
        if !hooked && round.pull_done() {
            hooked = true;
            let vanished = round.report().vanished.clone();
            gone = d.drop_vanished(a, &vanished).unwrap();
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
    d.sync_round_done(a, &report.changed, &[]).unwrap();
    (report, gone)
}

pub fn device(header: &VaultHeader, user: Uuid, name: &str) -> (AppData, WorkspaceId) {
    device_on(Store::open_in_memory().unwrap(), header, user, name)
}

pub fn device_on(
    store: Store,
    header: &VaultHeader,
    user: Uuid,
    name: &str,
) -> (AppData, WorkspaceId) {
    let mut d = AppData::new(store).unwrap();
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
                sessions_key: None,
            },
        )
        .unwrap();
    (d, ws)
}

pub fn host(ws: WorkspaceId, name: &str) -> Host {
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
