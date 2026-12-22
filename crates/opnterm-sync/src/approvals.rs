// SPDX-License-Identifier: GPL-3.0-or-later
//! Approvals (#110) from the apps: the account's identity, the rules,
//! asking for approval, voting, and a device's copy of the requests.
//!
//! What a request would run is sealed on the asking device
//! ([`opnterm_vault::approvals`]): the server never reads it. A server older
//! than #110 answers `NotFound` to every call here; [`not_supported`] tells
//! that apart so the apps can hide approvals.

use std::collections::HashMap;

use opnterm_core::approvals::Details;
use opnterm_core::ids::HostId;
use opnterm_core::run_history::Again;
use opnterm_proto::approvals::{
    ActionKind, DoneRequest, HeldBy, Identity, IdentityState, KeyBox, NewRequest, People, Person,
    Request, RequestList, Rule, RuleList, RuleOrder, ServerDetails, State, VoteRequest,
};
use opnterm_proto::{B64, paths};
use opnterm_vault::admin_recovery::KeyPair;
use opnterm_vault::{UnlockedVault, VaultError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::transport::Method;
use crate::{ServerClient, SharedSession, SyncError, Transport, fresh_access};

async fn call<T: Transport, R: serde::de::DeserializeOwned>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    method: Method,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<R, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.authed(method, path, body, access.expose()).await)
}

fn json(v: &impl Serialize) -> Result<serde_json::Value, SyncError> {
    serde_json::to_value(v).map_err(|e| SyncError::Protocol(e.to_string()))
}

fn vault_err(e: VaultError) -> SyncError {
    SyncError::Vault(e)
}

/// The error a server older than #110 gives: the apps hide approvals.
pub fn not_supported(e: &SyncError) -> bool {
    e.code() == Some(opnterm_proto::ErrorCode::NotFound)
}

fn key32(b: &B64) -> Option<[u8; 32]> {
    b.as_bytes().try_into().ok()
}

// --- Identity ---

/// The account's identity as the server keeps it (`None`: not made yet).
pub async fn identity<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<Option<Identity>, SyncError> {
    let s: IdentityState = call(client, shared, Method::Get, paths::IDENTITY, None).await?;
    Ok(s.identity)
}

/// Stores a new identity (the server refuses to replace one).
pub async fn put_identity<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: &Identity,
) -> Result<(), SyncError> {
    let _: serde_json::Value = call(
        client,
        shared,
        Method::Put,
        paths::IDENTITY,
        Some(json(id)?),
    )
    .await?;
    Ok(())
}

/// The account's identity, opened; made and stored first if it has none.
/// An admin's identity (admin recovery) is the same one.
pub async fn ensure_identity<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    vault: &UnlockedVault,
) -> Result<KeyPair, SyncError> {
    if let Some(i) = identity(client, shared).await? {
        return vault.open_identity(i.sealed.as_bytes()).map_err(vault_err);
    }
    let (pair, sealed) = vault.new_identity();
    put_identity(
        client,
        shared,
        &Identity {
            public_key: B64(pair.public().to_vec()),
            sealed: B64(sealed),
        },
    )
    .await?;
    // Another device may have stored one first: use whatever the server kept.
    match identity(client, shared).await? {
        Some(i) => vault.open_identity(i.sealed.as_bytes()).map_err(vault_err),
        None => Ok(pair),
    }
}

// --- Rules ---

/// The server's rules and this person's own, in order.
pub async fn rules<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<RuleList, SyncError> {
    call(client, shared, Method::Get, paths::APPROVAL_RULES, None).await
}

/// Adds or changes a rule (a server rule: admins only).
pub async fn save_rule<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    rule: &Rule,
) -> Result<Rule, SyncError> {
    let path = format!("{}/{}", paths::APPROVAL_RULES, rule.id);
    call(client, shared, Method::Put, &path, Some(json(rule)?)).await
}

pub async fn delete_rule<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<(), SyncError> {
    let path = format!("{}/{id}", paths::APPROVAL_RULES);
    let _: serde_json::Value = call(client, shared, Method::Delete, &path, None).await?;
    Ok(())
}

/// Puts the server's rules (admins) or this person's own in a new order.
pub async fn order_rules<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    ids: Vec<Uuid>,
) -> Result<(), SyncError> {
    let _: serde_json::Value = call(
        client,
        shared,
        Method::Put,
        paths::APPROVAL_RULES_ORDER,
        Some(json(&RuleOrder { ids })?),
    )
    .await?;
    Ok(())
}

/// Who may approve a rule's requests, with their public keys.
pub async fn approvers<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    rule: Uuid,
) -> Result<People, SyncError> {
    let path = format!("{}/{rule}/approvers", paths::APPROVAL_RULES);
    call(client, shared, Method::Get, &path, None).await
}

/// Everyone on the server, to pick approvers (admins).
pub async fn people<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<People, SyncError> {
    call(client, shared, Method::Get, paths::APPROVAL_PEOPLE, None).await
}

/// The newest changes to the rules (admins).
pub async fn admin_log<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<opnterm_proto::approvals::Log, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::ADMIN_APPROVALS_LOG,
        None,
    )
    .await
}

/// Tells the server which rules hold each host of `want`, so it holds what
/// it does there by itself (a tunnel, a scheduled snippet, a session): it
/// matches no rule to a tag, folder or workspace. Hosts sent before
/// (`sent`) with the same rules are left out, and those no rule ever held.
/// Each one sent goes into `done`, also when a later one fails.
pub async fn send_held<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    want: &HashMap<HostId, Vec<Uuid>>,
    sent: &HashMap<HostId, Vec<Uuid>>,
    done: &mut Vec<(HostId, Vec<Uuid>)>,
) -> Result<(), SyncError> {
    for (h, rules) in want {
        let same = match sent.get(h) {
            Some(before) => before == rules,
            None => rules.is_empty(),
        };
        if !same {
            put_held(client, shared, *h, rules.clone()).await?;
            done.push((*h, rules.clone()));
        }
    }
    Ok(())
}

/// Tells the server which rules hold one host.
pub async fn put_held<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    host: HostId,
    rules: Vec<Uuid>,
) -> Result<(), SyncError> {
    let path = format!("{}/{}", paths::APPROVAL_HELD, host.0);
    let _: serde_json::Value = call(
        client,
        shared,
        Method::Put,
        &path,
        Some(json(&HeldBy { rules })?),
    )
    .await?;
    Ok(())
}

// --- Requests ---

/// One page of requests changed at or after `after` (Unix ms).
pub async fn requests<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    after: Option<i64>,
) -> Result<RequestList, SyncError> {
    let path = match after {
        Some(a) => format!("{}?after={a}", paths::APPROVAL_REQUESTS),
        None => paths::APPROVAL_REQUESTS.to_string(),
    };
    call(client, shared, Method::Get, &path, None).await
}

/// Most pages one [`read_requests`] follows.
const MAX_PAGES: usize = 20;

/// Every request changed at or after `after`, following `more`.
pub async fn read_requests<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    after: Option<i64>,
) -> Result<Vec<Request>, SyncError> {
    let mut out: Vec<Request> = Vec::new();
    let mut at = after;
    for _ in 0..MAX_PAGES {
        let page = requests(client, shared, at).await?;
        let last = page.requests.iter().map(|r| r.updated).max();
        let more = page.more;
        out.extend(page.requests);
        match (more, last) {
            // Stuck on one moment: stop rather than ask forever.
            (true, Some(l)) if Some(l) != at => at = Some(l),
            _ => break,
        }
    }
    Ok(out)
}

/// What an app needs to ask: the rule that held the action and the action.
pub struct Ask<'a> {
    pub rule: &'a Rule,
    pub kind: ActionKind,
    pub risky: bool,
    pub host: Option<HostId>,
    pub details: &'a Details,
}

/// One approver's key as this device first saw it (#110).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPin {
    pub key: B64,
    pub email: String,
    /// The person compared the fingerprint with its owner.
    #[serde(default)]
    pub checked: bool,
}

/// Approvers' keys this device pinned, by person: like an SSH host key, the
/// first key seen is kept, and a request is never sealed to another one
/// until the person compares fingerprints and trusts it. Kept with the
/// device's copy of the account's approvals.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPins {
    #[serde(default)]
    pub pins: BTreeMap<Uuid, KeyPin>,
}

/// How a key the server shows compares with the pinned one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyState {
    /// Not seen before on this device: it will be pinned when first used.
    New,
    /// The pinned key; `checked` once the person compared it.
    Pinned { checked: bool },
    /// Another key than the pinned one: nothing is sealed to it.
    Changed { pinned: String },
    /// The person has not set up approvals yet (no key).
    NoKey,
}

/// A person's key, for the apps' Keys list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonKey {
    pub id: Uuid,
    pub email: String,
    /// The served key's fingerprint (empty without a key).
    pub fingerprint: String,
    pub key: Option<[u8; 32]>,
    pub state: KeyState,
}

/// A key's fingerprint, to compare on two screens: SHA-256, the first 16
/// bytes as 8 groups of 4 hex digits.
pub fn fingerprint(key: &[u8; 32]) -> String {
    opnterm_vault::admin_recovery::fingerprint(key)
}

/// This account's own key's fingerprint, for others to compare with.
pub fn my_fingerprint(identity: &KeyPair) -> String {
    fingerprint(&identity.public())
}

impl KeyPins {
    /// How `key` compares with what is pinned for `id`.
    pub fn check(&self, id: Uuid, key: Option<&[u8; 32]>) -> KeyState {
        let Some(key) = key else {
            return KeyState::NoKey;
        };
        match self.pins.get(&id) {
            None => KeyState::New,
            Some(p) if p.key.as_bytes() == key.as_slice() => {
                KeyState::Pinned { checked: p.checked }
            }
            Some(p) => KeyState::Changed {
                pinned: key32(&p.key).map(|k| fingerprint(&k)).unwrap_or_default(),
            },
        }
    }

    /// The Keys list for these people.
    pub fn view(&self, people: &[Person]) -> Vec<PersonKey> {
        people
            .iter()
            .map(|p| {
                let key = p.public_key.as_ref().and_then(key32);
                PersonKey {
                    id: p.id,
                    email: p.email.clone(),
                    fingerprint: key.map(|k| fingerprint(&k)).unwrap_or_default(),
                    key,
                    state: self.check(p.id, key.as_ref()),
                }
            })
            .collect()
    }

    /// Pins `key` for `id` (a new one, or the new key after comparing),
    /// not yet marked checked.
    pub fn trust(&mut self, id: Uuid, email: &str, key: &[u8; 32]) {
        self.pins.insert(
            id,
            KeyPin {
                key: B64(key.to_vec()),
                email: email.to_string(),
                checked: false,
            },
        );
    }

    /// Marks the pinned key of `id` as compared (or not). Nothing when no
    /// key is pinned.
    pub fn set_checked(&mut self, id: Uuid, checked: bool) {
        if let Some(p) = self.pins.get_mut(&id) {
            p.checked = checked;
        }
    }

    /// Adds keys first seen while asking ([`Asked::new_pins`]); a key pinned
    /// meanwhile is kept.
    pub fn add_new(&mut self, new: Vec<(Uuid, KeyPin)>) {
        for (id, pin) in new {
            self.pins.entry(id).or_insert(pin);
        }
    }

    /// Who to seal to: each approver with a key, the keys first seen here
    /// to pin, or the first approver whose key changed.
    fn recipients(&self, people: &[Person]) -> Result<Sealing, SyncError> {
        let mut out = Sealing::default();
        for p in people {
            let Some(key) = p.public_key.as_ref().and_then(key32) else {
                continue;
            };
            match self.check(p.id, Some(&key)) {
                KeyState::Changed { pinned } => {
                    return Err(SyncError::ApproverKeyChanged {
                        email: p.email.clone(),
                        pinned,
                        served: fingerprint(&key),
                    });
                }
                KeyState::New => out.new_pins.push((
                    p.id,
                    KeyPin {
                        key: B64(key.to_vec()),
                        email: p.email.clone(),
                        checked: false,
                    },
                )),
                _ => {}
            }
            out.to.push((p.id, key));
        }
        Ok(out)
    }
}

#[derive(Default)]
struct Sealing {
    to: Vec<(Uuid, [u8; 32])>,
    new_pins: Vec<(Uuid, KeyPin)>,
}

/// What [`ask`] did: the request, and the approvers' keys it saw for the
/// first time (to keep with [`KeyPins::add_new`]).
#[derive(Clone, Debug)]
pub struct Asked {
    pub request: Request,
    pub new_pins: Vec<(Uuid, KeyPin)>,
}

/// Asks for approval: seals the details for this account's own devices and
/// to everyone who may approve the rule, and sends the request. Fails when
/// nobody who may approve has an identity yet, and when the server shows
/// another key for an approver than the one pinned in `pins` (nothing is
/// sealed or sent then).
pub async fn ask<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    vault: &UnlockedVault,
    pins: &KeyPins,
    a: Ask<'_>,
) -> Result<Asked, SyncError> {
    let people = approvers(client, shared, a.rule.id).await?;
    let Sealing { to, new_pins } = pins.recipients(&people.people)?;
    if to.is_empty() {
        return Err(SyncError::NobodyCanApprove);
    }
    let id = Uuid::new_v4();
    let s = vault
        .seal_request(id, &a.details.to_bytes(), &to)
        .map_err(vault_err)?;
    let req = NewRequest {
        id,
        rule: a.rule.id,
        kind: a.kind,
        risky: a.risky,
        host: a.host.map(|h| h.0),
        sealed: B64(s.sealed),
        own: B64(s.own),
        boxes: s
            .boxes
            .into_iter()
            .map(|(user, key)| KeyBox {
                user,
                key: B64(key),
            })
            .collect(),
    };
    let request = call(
        client,
        shared,
        Method::Post,
        paths::APPROVAL_REQUESTS,
        Some(json(&req)?),
    )
    .await?;
    Ok(Asked { request, new_pins })
}

async fn act<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    what: &str,
    body: serde_json::Value,
) -> Result<Request, SyncError> {
    let path = format!("{}/{id}/{what}", paths::APPROVAL_REQUESTS);
    call(client, shared, Method::Post, &path, Some(body)).await
}

/// Approve (`yes`) or deny, with an optional reason.
pub async fn vote<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    yes: bool,
    reason: Option<String>,
) -> Result<Request, SyncError> {
    let reason = reason
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty());
    act(
        client,
        shared,
        id,
        "vote",
        json(&VoteRequest { yes, reason })?,
    )
    .await
}

/// Cancels one of this person's waiting requests.
pub async fn cancel<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<Request, SyncError> {
    act(client, shared, id, "cancel", serde_json::json!({})).await
}

/// Says how an approved action went.
pub async fn done<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    ok: bool,
) -> Result<Request, SyncError> {
    act(client, shared, id, "done", json(&DoneRequest { ok })?).await
}

/// What a request would run, opened on this device: with the account key
/// for one's own requests, with the identity for those sealed to it. A
/// request the server made (a scheduled run) carries [`ServerDetails`].
pub fn open(
    req: &Request,
    vault: &UnlockedVault,
    identity: Option<&KeyPair>,
) -> Result<Details, SyncError> {
    let bytes = match (&req.own, &req.boxed, identity) {
        (Some(own), _, _) => vault.open_request_own(req.id, req.sealed.as_bytes(), own.as_bytes()),
        (None, Some(boxed), Some(pair)) => {
            pair.open_request(req.id, req.sealed.as_bytes(), boxed.as_bytes())
        }
        _ => {
            return Err(SyncError::ApprovalUnreadable);
        }
    }
    .map_err(|_| SyncError::ApprovalUnreadable)?;
    let parsed = if req.by_server {
        serde_json::from_slice::<ServerDetails>(&bytes)
            .ok()
            .map(server_details)
    } else {
        Details::from_bytes(&bytes)
    };
    let d = parsed.ok_or(SyncError::ApprovalUnreadable)?;
    // What the approver reads must be what the server holds the asker to:
    // sealed details naming another host or kind are refused, not shown.
    if d.host.map(|h| h.0) != req.host || d.kind != req.kind {
        return Err(SyncError::ApprovalUnreadable);
    }
    Ok(d)
}

/// A scheduled run the server held, as [`Details`]. The host name is the
/// address the server knows; the apps show their own name for the host.
fn server_details(s: ServerDetails) -> Details {
    Details {
        kind: ActionKind::Schedule,
        host: Some(HostId(s.host)),
        host_name: s.address,
        title: format!("Run the scheduled snippet {}", s.name),
        detail: "Scheduled snippet, on the server".into(),
        text: Some(s.body),
        again: Some(Again::Schedule {
            schedule: s.schedule,
        }),
        device: "Server".into(),
        workspace: None,
    }
}

// --- A device's copy ---

/// Requests kept on a device.
pub const INBOX_MAX: usize = 500;

/// A device's copy of one account's requests (no I/O).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalsInbox {
    /// Newest asked first, each id once.
    pub requests: Vec<Request>,
    /// Waiting requests already shown as a notification.
    #[serde(default)]
    pub shown: Vec<Uuid>,
    /// Filled at least once (the first fill shows nothing).
    #[serde(default)]
    pub filled: bool,
}

/// What changed in a [`ApprovalsInbox::take`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fresh {
    /// New requests waiting for this person's vote: show a notification.
    pub to_vote: Vec<Request>,
    /// This person's own requests whose state changed (approved: run it;
    /// denied or expired: say so).
    pub mine: Vec<Request>,
}

impl ApprovalsInbox {
    /// Where the next read carries on (reads include that moment).
    pub fn after(&self) -> Option<i64> {
        self.requests.iter().map(|r| r.updated).max()
    }

    /// Takes newly read requests (newer versions replace older ones).
    pub fn take(&mut self, new: Vec<Request>, me: Uuid) -> Fresh {
        let mut fresh = Fresh::default();
        for r in new {
            let before = self.requests.iter().position(|o| o.id == r.id);
            let changed = match before {
                Some(i) if self.requests[i].updated > r.updated => continue,
                Some(i) => self.requests[i].state != r.state,
                None => true,
            };
            if self.filled && changed && r.asked_by == me && r.state != State::Waiting {
                fresh.mine.push(r.clone());
            }
            match before {
                Some(i) => self.requests[i] = r,
                None => self.requests.push(r),
            }
        }
        self.requests
            .sort_by_key(|r| std::cmp::Reverse((r.asked_at, r.id)));
        self.requests.truncate(INBOX_MAX);
        let votable: Vec<Request> = self.votable().cloned().collect();
        for r in &votable {
            if !self.shown.contains(&r.id) {
                if self.filled {
                    fresh.to_vote.push(r.clone());
                }
                self.shown.push(r.id);
            }
        }
        self.shown.retain(|id| votable.iter().any(|r| r.id == *id));
        self.filled = true;
        fresh.to_vote.reverse();
        fresh
    }

    fn votable(&self) -> impl Iterator<Item = &Request> {
        self.requests
            .iter()
            .filter(|r| r.can_vote && r.state == State::Waiting)
    }

    /// How many wait for this person's vote.
    pub fn waiting(&self) -> usize {
        self.votable().count()
    }

    /// This person's own requests approved and not yet run.
    pub fn approved_mine(&self, me: Uuid) -> impl Iterator<Item = &Request> {
        self.requests
            .iter()
            .filter(move |r| r.asked_by == me && r.state == State::Approved && !r.by_server)
    }

    pub fn get(&self, id: Uuid) -> Option<&Request> {
        self.requests.iter().find(|r| r.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod test_util {
        use opnterm_vault::{KdfParams, UnlockedVault, create_server_vault};
        pub fn unlocked_vault() -> UnlockedVault {
            let kdf = KdfParams {
                m_kib: 64,
                t: 1,
                p: 1,
            };
            create_server_vault("pw", kdf).unwrap().0
        }
    }

    fn req(id: Uuid, asked_by: Uuid, at: i64, state: State, can_vote: bool) -> Request {
        Request {
            id,
            rule: Uuid::nil(),
            rule_name: "Prod".into(),
            asked_by,
            asked_email: "a@x".into(),
            asked_from: "Laptop".into(),
            from_here: false,
            asked_at: at,
            expires_at: at + 3_600_000,
            kind: ActionKind::Service,
            risky: true,
            host: None,
            sealed: B64(vec![]),
            own: None,
            boxed: None,
            votes: vec![],
            count: 1,
            state,
            updated: at,
            can_vote,
            by_server: false,
        }
    }

    #[test]
    fn the_inbox_shows_new_votes_once_and_my_results() {
        let (me, them) = (Uuid::new_v4(), Uuid::new_v4());
        let mut i = ApprovalsInbox::default();
        let old = req(Uuid::new_v4(), them, 10, State::Waiting, true);
        let f = i.take(vec![old.clone()], me);
        assert!(f.to_vote.is_empty(), "the first fill shows nothing");
        assert_eq!(i.waiting(), 1);

        let new = req(Uuid::new_v4(), them, 20, State::Waiting, true);
        let mine = req(Uuid::new_v4(), me, 30, State::Waiting, false);
        let f = i.take(vec![new.clone(), mine.clone()], me);
        assert_eq!(f.to_vote, vec![new.clone()]);
        assert!(f.mine.is_empty(), "still waiting");
        assert!(i.take(vec![new.clone()], me).to_vote.is_empty(), "once");
        assert_eq!(i.waiting(), 2);

        let mut approved = mine.clone();
        approved.state = State::Approved;
        approved.updated = 40;
        let f = i.take(vec![approved.clone()], me);
        assert_eq!(f.mine, vec![approved.clone()]);
        assert_eq!(i.approved_mine(me).count(), 1);
        // An older copy never replaces a newer one.
        assert!(i.take(vec![mine], me).mine.is_empty());
        assert_eq!(i.get(approved.id).unwrap().state, State::Approved);
        assert_eq!(i.after(), Some(40));

        let mut gone = old;
        gone.state = State::Expired;
        gone.updated = 50;
        i.take(vec![gone], me);
        assert_eq!(i.waiting(), 1);
        assert_eq!(i.shown, vec![new.id]);
    }

    #[test]
    fn requests_open_for_the_asker_and_an_approver() {
        let me = test_util::unlocked_vault();
        let other = test_util::unlocked_vault();
        let (pair, _) = other.new_identity();
        let them = Uuid::new_v4();
        let d = Details {
            kind: ActionKind::Snippet,
            host: Some(HostId(Uuid::new_v4())),
            host_name: "db-1".into(),
            title: "Run snippet Vacuum".into(),
            detail: String::new(),
            text: Some("psql -c 'VACUUM'".into()),
            again: None,
            device: "Laptop".into(),
            workspace: None,
        };
        let id = Uuid::new_v4();
        let s = me
            .seal_request(id, &d.to_bytes(), &[(them, pair.public())])
            .unwrap();
        let mut r = req(id, Uuid::new_v4(), 1, State::Waiting, true);
        r.kind = d.kind;
        r.host = d.host.map(|h| h.0);
        r.sealed = B64(s.sealed);
        r.own = Some(B64(s.own));
        assert_eq!(open(&r, &me, None).unwrap(), d);
        r.own = None;
        r.boxed = Some(B64(s.boxes[0].1.clone()));
        assert_eq!(open(&r, &other, Some(&pair)).unwrap(), d);
        assert!(open(&r, &other, None).is_err());
        // Details naming another host or kind than the server holds the
        // asker to are not shown.
        r.host = Some(Uuid::new_v4());
        assert_eq!(
            open(&r, &other, Some(&pair)),
            Err(SyncError::ApprovalUnreadable)
        );
        r.host = d.host.map(|h| h.0);
        r.kind = ActionKind::Terminal;
        assert!(open(&r, &other, Some(&pair)).is_err());
    }

    #[test]
    fn server_made_requests_read_as_scheduled_runs() {
        let v = test_util::unlocked_vault();
        let (pair, _) = v.new_identity();
        let id = Uuid::new_v4();
        let sd = ServerDetails {
            schedule: Uuid::new_v4(),
            name: "Backup".into(),
            body: "tar czf /b.tgz /etc".into(),
            host: Uuid::new_v4(),
            address: "10.0.0.5".into(),
        };
        let (sealed, boxes) = opnterm_vault::approvals::seal_request_to(
            id,
            &serde_json::to_vec(&sd).unwrap(),
            &[(id, pair.public())],
        )
        .unwrap();
        let mut r = req(id, Uuid::new_v4(), 1, State::Waiting, true);
        r.kind = ActionKind::Schedule;
        r.host = Some(sd.host);
        r.by_server = true;
        r.sealed = B64(sealed);
        r.boxed = Some(B64(boxes[0].1.clone()));
        let d = open(&r, &v, Some(&pair)).unwrap();
        assert_eq!(d.kind, ActionKind::Schedule);
        assert_eq!(d.text.as_deref(), Some("tar czf /b.tgz /etc"));
        assert_eq!(d.host_name, "10.0.0.5");
    }

    fn person(email: &str, key: Option<[u8; 32]>) -> Person {
        Person {
            id: Uuid::new_v4(),
            email: email.into(),
            admin: false,
            public_key: key.map(|k| B64(k.to_vec())),
        }
    }

    #[test]
    fn approver_keys_are_pinned_on_first_use_and_a_changed_one_is_refused() {
        let mut pins = KeyPins::default();
        let alice = person("alice@example.com", Some([1; 32]));
        let nokey = person("new@example.com", None);
        let people = vec![alice.clone(), nokey.clone()];

        // First use: Alice's key is new, sealed to and pinned; no key, skipped.
        let s = pins.recipients(&people).unwrap();
        assert_eq!(s.to, vec![(alice.id, [1; 32])]);
        assert_eq!(s.new_pins.len(), 1);
        pins.add_new(s.new_pins);
        let v = pins.view(&people);
        assert_eq!(v[0].state, KeyState::Pinned { checked: false });
        assert_eq!(v[0].fingerprint, fingerprint(&[1; 32]));
        assert_eq!(v[1].state, KeyState::NoKey);
        assert!(pins.recipients(&people).unwrap().new_pins.is_empty());

        // Compared with Alice.
        pins.set_checked(alice.id, true);
        assert_eq!(
            pins.check(alice.id, Some(&[1; 32])),
            KeyState::Pinned { checked: true }
        );

        // The server shows another key for her: nothing is sealed.
        let mut swapped_alice = person("alice@example.com", Some([2; 32]));
        swapped_alice.id = alice.id;
        let err = pins.recipients(&[swapped_alice.clone()]).err().unwrap();
        assert_eq!(
            err,
            SyncError::ApproverKeyChanged {
                email: "alice@example.com".into(),
                pinned: fingerprint(&[1; 32]),
                served: fingerprint(&[2; 32]),
            }
        );
        assert!(err.to_string().contains("compromised"));

        // A key pinned meanwhile is not replaced by one seen while asking.
        pins.add_new(vec![(
            alice.id,
            KeyPin {
                key: B64(vec![2; 32]),
                email: "alice@example.com".into(),
                checked: false,
            },
        )]);
        assert!(matches!(
            pins.check(alice.id, Some(&[2; 32])),
            KeyState::Changed { .. }
        ));

        // Trusting the new key after comparing: it seals again, unchecked.
        pins.trust(alice.id, "alice@example.com", &[2; 32]);
        assert_eq!(
            pins.check(alice.id, Some(&[2; 32])),
            KeyState::Pinned { checked: false }
        );
        assert_eq!(pins.recipients(&[swapped_alice]).unwrap().to.len(), 1);

        // Pins survive a save and load; an old file without them loads.
        let back: KeyPins = serde_json::from_str(&serde_json::to_string(&pins).unwrap()).unwrap();
        assert_eq!(back, pins);
        let empty: KeyPins = serde_json::from_str("{}").unwrap();
        assert!(empty.pins.is_empty());
    }
}
