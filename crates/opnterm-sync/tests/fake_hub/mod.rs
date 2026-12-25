// SPDX-License-Identifier: GPL-3.0-or-later
//! An in-memory server for one account that follows the real server's rules
//! for items (`apps/opnterm-server/src/api/sync.rs`) and for the account's
//! workspaces (`apps/opnterm-server/src/hub/api.rs`).
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::Mutex;

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::look::account_look_workspace;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::workspace_key::workspace_key_id;
use opnterm_proto::hub::{
    DoneResponse, RegisterRequest, WorkspaceList, WorkspaceRow, WorkspaceState, open_workspace_key,
};
use opnterm_proto::server_sessions::public_key;
use opnterm_proto::{
    B64, ErrorCode, PullResponse, PushItem, PushRequest, PushResponse, PushResult, RolledBack,
    Seal, SyncItem, paths, sync_limits::MAX_ITEM_BYTES,
};
use opnterm_sync::testing::Recorded;
use opnterm_sync::{Method, SyncError, Transport};
use opnterm_vault::WorkspaceKey;
use serde_json::{Value, json};
use uuid::Uuid;

pub const ACCESS: &str = "access-token-for-the-test-account";

/// What the server holds for an item.
#[derive(Clone, Debug, PartialEq)]
pub struct Stored {
    pub version: u64,
    pub revision: u64,
    pub deleted: bool,
    pub ciphertext: Vec<u8>,
    pub workspace: Option<Uuid>,
    pub seal: Seal,
}

/// A workspace an app handed over.
#[derive(Clone, Debug, PartialEq)]
pub struct Registered {
    pub state: WorkspaceState,
    pub key_fp: String,
    pub can_open: bool,
}

pub struct ServerState {
    pub user: Uuid,
    pub items: BTreeMap<Uuid, Stored>,
    pub workspaces: BTreeMap<Uuid, Registered>,
    pub moved: bool,
    /// The secret half of its sessions key.
    pub secret: [u8; 32],
    pub revision: u64,
    pub page_size: usize,
    pub offline: bool,
    /// Answer 401 once this many more requests were served.
    pub revoke_after: Option<usize>,
    pub requests: Vec<Recorded>,
    /// What a server that went back tells (`data/rolled-back`).
    pub rolled_back: Option<RolledBack>,
}

/// What a backup of the server holds.
pub struct Backup {
    items: BTreeMap<Uuid, Stored>,
    workspaces: BTreeMap<Uuid, Registered>,
    moved: bool,
    revision: u64,
}

impl Backup {
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

pub struct SyncServer(Mutex<ServerState>);

impl SyncServer {
    pub fn new(user: Uuid) -> Self {
        SyncServer(Mutex::new(ServerState {
            user,
            items: BTreeMap::new(),
            workspaces: BTreeMap::new(),
            moved: false,
            secret: *WorkspaceKey::generate().as_bytes(),
            revision: 0,
            page_size: 500,
            offline: false,
            revoke_after: None,
            requests: Vec::new(),
            rolled_back: None,
        }))
    }

    pub fn backup(&self) -> Backup {
        let s = self.state();
        Backup {
            items: s.items.clone(),
            workspaces: s.workspaces.clone(),
            moved: s.moved,
            revision: s.revision,
        }
    }

    /// The server goes back to `b`. `id`: what a server from 0.7.1 on tells.
    pub fn go_back(&self, b: &Backup, id: Option<&str>, at: i64) {
        let mut s = self.state();
        s.items = b.items.clone();
        s.workspaces = b.workspaces.clone();
        s.moved = b.moved;
        s.revision = b.revision;
        s.rolled_back = id.map(|id| RolledBack { id: id.into(), at });
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, ServerState> {
        self.0.lock().unwrap()
    }

    /// Stores an item as a new revision, whatever the rules say (a broken or
    /// malicious server, or another device's doing).
    pub fn put(&self, id: Uuid, version: u64, ct: Vec<u8>, workspace: Option<Uuid>, seal: Seal) {
        let mut s = self.state();
        s.revision += 1;
        let revision = s.revision;
        s.items.insert(
            id,
            Stored {
                version,
                revision,
                deleted: false,
                ciphertext: ct,
                workspace,
                seal,
            },
        );
    }

    /// [`Self::put`] for an item from before the move.
    pub fn put_raw(&self, id: Uuid, version: u64, ct: Vec<u8>) {
        self.put(id, version, ct, None, Seal::Account);
    }

    /// Every item pushed to it so far, one list per request.
    pub fn pushed(&self) -> Vec<Vec<PushItem>> {
        self.state()
            .requests
            .iter()
            .filter(|r| r.method == Method::Post && r.path == paths::SYNC_ITEMS)
            .map(|r| {
                serde_json::from_value::<PushRequest>(r.body.clone().unwrap())
                    .unwrap()
                    .items
            })
            .collect()
    }
}

fn error(status: u16, code: ErrorCode) -> (u16, Value) {
    (status, json!({"code": code, "message": "refused"}))
}

impl ServerState {
    fn current(&self, id: Uuid) -> SyncItem {
        let s = &self.items[&id];
        SyncItem {
            id,
            version: s.version,
            revision: s.revision,
            ciphertext: B64(s.ciphertext.clone()),
            workspace: s.workspace,
            seal: s.seal,
        }
    }

    fn filed_right(&self, item: &PushItem) -> Result<(), ErrorCode> {
        let Some(ws) = item.workspace else {
            let sealed = self
                .items
                .get(&item.id)
                .is_some_and(|s| s.seal == Seal::Workspace);
            return match item.seal {
                Seal::Workspace => Err(ErrorCode::BadRequest),
                Seal::Account if self.moved || sealed => Err(ErrorCode::WorkspaceMoved),
                Seal::Account => Ok(()),
            };
        };
        let key_item = workspace_key_id(WorkspaceId(ws));
        if item.id == key_item {
            let once = item.seal == Seal::Account && item.base_version == 0 && !item.deleted;
            return if once {
                Ok(())
            } else {
                Err(ErrorCode::BadRequest)
            };
        }
        let state = self.workspaces.get(&ws).map(|w| w.state);
        match (item.seal, state) {
            (Seal::Workspace, Some(_)) if self.items.contains_key(&key_item) => Ok(()),
            (Seal::Workspace, _) => Err(ErrorCode::BadRequest),
            (Seal::Account, _)
                if ws == account_look_workspace(AccountId(self.user)).0
                    || (item.deleted && item.id == workspace_info_id(WorkspaceId(ws))) =>
            {
                Ok(())
            }
            (Seal::Account, Some(WorkspaceState::Moving)) => Ok(()),
            (Seal::Account, None) if !self.moved => Ok(()),
            (Seal::Account, _) => Err(ErrorCode::WorkspaceMoved),
        }
    }

    fn pull(&self, query: &str) -> PullResponse {
        let since: u64 = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("since="))
            .unwrap()
            .parse()
            .unwrap();
        let mut items: Vec<SyncItem> = self
            .items
            .iter()
            .filter(|(_, s)| s.revision > since)
            .map(|(id, _)| self.current(*id))
            .collect();
        items.sort_by_key(|i| i.revision);
        let has_more = items.len() > self.page_size;
        items.truncate(self.page_size);
        PullResponse {
            items,
            server_revision: self.revision,
            has_more,
            rolled_back: self.rolled_back.clone(),
        }
    }

    fn push_one(&mut self, item: PushItem) -> PushResult {
        let id = item.id;
        let rejected = |code| PushResult::Rejected { id, code };
        if item.ciphertext.0.len() > MAX_ITEM_BYTES {
            return rejected(ErrorCode::PayloadTooLarge);
        }
        assert!(item.version > item.base_version);
        if let Err(code) = self.filed_right(&item) {
            return rejected(code);
        }
        match self.items.get(&id) {
            Some(s) if s.version != item.base_version => {
                return PushResult::Conflict {
                    current: self.current(id),
                };
            }
            None if item.base_version != 0 => return rejected(ErrorCode::NotFound),
            _ => {}
        }
        self.revision += 1;
        let revision = self.revision;
        self.items.insert(
            id,
            Stored {
                version: item.version,
                revision,
                deleted: item.deleted,
                ciphertext: item.ciphertext.0,
                workspace: item.workspace,
                seal: item.seal,
            },
        );
        PushResult::Accepted { id, revision }
    }

    fn row(&self, id: Uuid) -> WorkspaceRow {
        let w = &self.workspaces[&id];
        WorkspaceRow {
            id,
            state: w.state,
            key_fp: w.key_fp.clone(),
            server_can_open: w.can_open,
        }
    }

    fn register(&mut self, ws: Uuid, req: RegisterRequest) -> (u16, Value) {
        assert_eq!((req.sealed.user, req.sealed.workspace), (self.user, ws));
        let Ok(key) = open_workspace_key(&self.secret, &req.sealed) else {
            return error(409, ErrorCode::SessionsKeyChanged);
        };
        assert_eq!(WorkspaceKey::from_bytes(*key).fingerprint(), req.key_fp);
        match self.workspaces.get_mut(&ws) {
            Some(w) if w.key_fp != req.key_fp => {
                let mut e = error(409, ErrorCode::WorkspaceTaken);
                e.1["key_fp"] = json!(w.key_fp);
                return e;
            }
            Some(w) => w.can_open = true,
            None => {
                self.workspaces.insert(
                    ws,
                    Registered {
                        state: WorkspaceState::Moving,
                        key_fp: req.key_fp,
                        can_open: true,
                    },
                );
            }
        }
        (200, serde_json::to_value(self.row(ws)).unwrap())
    }

    fn done(&mut self, ws: Uuid) -> (u16, Value) {
        if !self.workspaces.contains_key(&ws) {
            return error(404, ErrorCode::NotFound);
        }
        let key_item = workspace_key_id(WorkspaceId(ws));
        let info = workspace_info_id(WorkspaceId(ws));
        let left = self
            .items
            .iter()
            .filter(|(id, s)| {
                s.seal == Seal::Account
                    && (s.workspace.is_none()
                        || (s.workspace == Some(ws)
                            && **id != key_item
                            && !(**id == info && s.deleted)))
            })
            .count() as u32;
        if left == 0 {
            if !self.items.contains_key(&key_item) {
                return error(400, ErrorCode::BadRequest);
            }
            self.workspaces.get_mut(&ws).unwrap().state = WorkspaceState::Moved;
            self.moved |= self
                .workspaces
                .values()
                .all(|w| w.state == WorkspaceState::Moved);
        }
        let resp = DoneResponse {
            workspace_moved: left == 0,
            account_moved: self.moved,
            left,
        };
        (200, serde_json::to_value(resp).unwrap())
    }

    fn delete(&mut self, ws: Uuid) -> (u16, Value) {
        let info = workspace_info_id(WorkspaceId(ws));
        let marked = self
            .items
            .get(&info)
            .is_some_and(|s| s.deleted && s.seal == Seal::Account && s.workspace == Some(ws));
        if !marked {
            return if self.workspaces.contains_key(&ws) {
                error(409, ErrorCode::WorkspaceMoved)
            } else {
                error(404, ErrorCode::NotFound)
            };
        }
        self.items
            .retain(|id, s| *id == info || s.workspace != Some(ws));
        self.workspaces.remove(&ws);
        (200, json!({}))
    }

    fn workspaces(&mut self, method: Method, rest: &str, body: Option<Value>) -> (u16, Value) {
        let mut parts = rest.trim_start_matches('/').split('/');
        let ws = parts.next().filter(|p| !p.is_empty());
        let ws: Option<Uuid> = ws.map(|p| p.parse().unwrap());
        match (method, ws, parts.next()) {
            (Method::Get, None, None) => {
                let list = WorkspaceList {
                    moved: self.moved,
                    workspaces: self.workspaces.keys().map(|id| self.row(*id)).collect(),
                    sessions_key: B64(public_key(&self.secret).to_vec()),
                };
                (200, serde_json::to_value(list).unwrap())
            }
            (Method::Put, Some(ws), None) => {
                self.register(ws, serde_json::from_value(body.unwrap()).unwrap())
            }
            (Method::Post, Some(ws), Some("done")) => self.done(ws),
            (Method::Delete, Some(ws), None) => self.delete(ws),
            other => panic!("no such call: {other:?}"),
        }
    }

    fn handle(&mut self, method: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        if let Some(rest) = path.strip_prefix(paths::WORKSPACES) {
            return self.workspaces(method, rest, body);
        }
        if path == paths::SHARED {
            // As a server without shared workspaces.
            return error(404, ErrorCode::NotFound);
        }
        let (p, query) = path.split_once('?').unwrap_or((path, ""));
        assert_eq!(p, paths::SYNC_ITEMS);
        match method {
            Method::Get => (200, serde_json::to_value(self.pull(query)).unwrap()),
            Method::Post => {
                let req: PushRequest = serde_json::from_value(body.unwrap()).unwrap();
                let results = req.items.into_iter().map(|i| self.push_one(i)).collect();
                let resp = PushResponse {
                    results,
                    server_revision: self.revision,
                };
                (200, serde_json::to_value(resp).unwrap())
            }
            Method::Put | Method::Delete => (404, json!({})),
        }
    }
}

impl Transport for &SyncServer {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        bearer: Option<&str>,
    ) -> Result<(u16, Value), SyncError> {
        let mut s = self.state();
        s.requests.push(Recorded {
            method,
            path: path.into(),
            body: body.clone(),
            bearer: bearer.map(str::to_string),
        });
        if s.offline {
            return Err(SyncError::Network("unreachable".into()));
        }
        if let Some(n) = s.revoke_after {
            if n == 0 {
                return Ok((
                    401,
                    json!({"code": "unauthorized", "message": "signed out"}),
                ));
            }
            s.revoke_after = Some(n - 1);
        }
        assert_eq!(bearer, Some(ACCESS));
        Ok(s.handle(method, path, body))
    }
}
