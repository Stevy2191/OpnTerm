// SPDX-License-Identifier: GPL-3.0-or-later
//! Approvals (#110) on the phone, as the desktop and the web page do them.
//!
//! - Each linked server account's rules and requests are read with its
//!   sync round ([`Core::approvals_round`]) and on demand while an action of
//!   this phone waits ([`Core::refresh_approvals`]). The account's identity
//!   is made or opened once per unlock and kept in memory only; locking
//!   forgets it. The requests and the last rules read are saved as
//!   `approvals-<account>.json` (the details stay sealed). A server that
//!   predates approvals answers 404: nothing is held or shown.
//! - The gate: before an action runs, the app calls [`Core::ask_approvals`].
//!   When no rule holds it, the answer is empty and the action runs. Else a
//!   request is sent for each held host, and the app waits
//!   ([`Core::approval_verdict`]) until every one is approved, then runs it
//!   once and reports it ([`Core::approval_done`]). Denied, expired or
//!   cancelled: it says why and nothing runs. When a read fails, the last
//!   rules read still hold; only an account whose rules were never read
//!   runs unheld.
//! - The rules hold OpnTerm's own apps back from running an action by
//!   mistake; they cannot stop someone with another SSH client.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use opnterm_core::approvals::{
    Action, Details, HostPlace, folder_chain, held_by, holding, request_entry, risky,
};
use opnterm_core::ids::{AccountId, HostId, WorkspaceId};
use opnterm_core::run_history::{Again, RunEntry};
use opnterm_proto::approvals::{ActionKind, Request, Rule, RuleList, Scope, State};
use opnterm_sync::SyncError;
use opnterm_sync::approvals::{self as sa, ApprovalsInbox, Ask, KeyPins, KeyState};
use opnterm_vault::admin_recovery::KeyPair;
use uuid::Uuid;

use crate::core::{Core, QUICK, parse_id};
use crate::docker::{DockerAction, DockerProjectAction, DockerResourceKind};
use crate::error::MobileError;
use crate::services::ServiceActionKind;

/// How long one round of calls to a server may take.
const CALL: Duration = Duration::from_secs(20);
/// Kept hosts' rules are sent again this often even when unchanged (for a
/// host kept from another device).
const HELD_EVERY_MS: i64 = 10 * 60 * 1000;
/// How many ended requests the screen lists.
const RECENT: usize = 20;

/// One account's approvals on this phone.
#[derive(Default)]
struct Book {
    inbox: ApprovalsInbox,
    /// The rules read during this unlock.
    rules: Option<RuleList>,
    /// The last rules read (saved): they hold when a read fails.
    last_rules: Option<RuleList>,
    /// The server has no approvals (404).
    unsupported: bool,
    /// Approvers' keys this phone pinned (saved): requests are never sealed
    /// to another key until the person trusts it.
    pins: KeyPins,
    /// This account's identity, in memory only (forgotten on lock).
    identity: Option<Arc<KeyPair>>,
    /// Each request's details, opened here (`None`: they do not open).
    opened: HashMap<Uuid, Option<Details>>,
    /// The rules last sent for each kept host, when, and their signature.
    held_sent: HashMap<HostId, Vec<Uuid>>,
    held_sig: Option<String>,
    held_at: i64,
}

/// The phone's approvals, every account.
#[derive(Default)]
pub(crate) struct Approvals {
    books: HashMap<AccountId, Book>,
    /// Android notifications to show (taken by the app).
    pending: Vec<ApprovalNotice>,
    /// Approved requests for what the server starts itself (a server
    /// session's terminal, kept tunnels), by host and kind: taken by the
    /// call that starts it.
    armed: HashMap<(Uuid, ActionKind), Uuid>,
}

impl Approvals {
    fn book(&mut self, dir: &Path, a: AccountId) -> &mut Book {
        self.books.entry(a).or_insert_with(|| {
            let (inbox, last_rules, pins) =
                saved_from_text(std::fs::read_to_string(path(dir, a)).ok().as_deref());
            Book {
                inbox,
                last_rules,
                pins,
                ..Default::default()
            }
        })
    }

    fn save(&mut self, dir: &Path, a: AccountId) {
        let b = self.book(dir, a);
        if let Some(text) = saved_text(&b.inbox, b.last_rules.as_ref(), &b.pins) {
            let _ = std::fs::write(path(dir, a), text);
        }
    }

    /// Locking forgets the identities, the opened details and the rules
    /// read (the saved ones still hold after the next unlock).
    pub(crate) fn forget(&mut self) {
        for b in self.books.values_mut() {
            b.identity = None;
            b.opened.clear();
            b.rules = None;
        }
        self.armed.clear();
    }

    /// The request `id` and its account.
    fn find(&self, id: Uuid) -> Option<(AccountId, &Request)> {
        self.books
            .iter()
            .find_map(|(a, b)| b.inbox.get(id).map(|r| (*a, r)))
    }
}

fn path(dir: &Path, a: AccountId) -> PathBuf {
    dir.join(format!("approvals-{}.json", a.0))
}

/// What is saved per account: the inbox, with the last rules read in its
/// `rules` field and the pinned approver keys in `pins`. A missing or
/// damaged file reads as empty.
fn saved_from_text(text: Option<&str>) -> (ApprovalsInbox, Option<RuleList>, KeyPins) {
    let Some(v) = text.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok()) else {
        return (ApprovalsInbox::default(), None, KeyPins::default());
    };
    let rules = v
        .get("rules")
        .and_then(|r| serde_json::from_value(r.clone()).ok());
    let pins = v
        .get("pins")
        .and_then(|p| serde_json::from_value(p.clone()).ok())
        .unwrap_or_default();
    (serde_json::from_value(v).unwrap_or_default(), rules, pins)
}

fn saved_text(inbox: &ApprovalsInbox, rules: Option<&RuleList>, pins: &KeyPins) -> Option<String> {
    let mut v = serde_json::to_value(inbox).ok()?;
    let o = v.as_object_mut()?;
    if let Some(r) = rules {
        o.insert("rules".into(), serde_json::to_value(r).ok()?);
    }
    o.insert("pins".into(), serde_json::to_value(pins).ok()?);
    serde_json::to_string(&v).ok()
}

/// The rules the gate goes by: the fresh ones, else the last known ones (a
/// read failed: the server may be unreachable), else none (never read: a
/// new install, or a server without approvals).
fn rules_in_force<'a>(
    fresh: Option<&'a RuleList>,
    last: Option<&'a RuleList>,
    unsupported: bool,
) -> Option<&'a RuleList> {
    if unsupported {
        return None;
    }
    fresh.or(last)
}

/// Whether a held action may run, from its requests as read (`None`: not
/// listed yet).
fn verdict(reqs: &[Option<&Request>]) -> ApprovalVerdict {
    for r in reqs.iter().flatten() {
        match r.state {
            State::Denied => {
                let why = r
                    .votes
                    .iter()
                    .find(|v| !v.yes)
                    .map(|v| match v.reason.as_deref().filter(|r| !r.is_empty()) {
                        Some(reason) => format!("denied by {}: {reason}", v.email),
                        None => format!("denied by {}", v.email),
                    })
                    .unwrap_or_else(|| "denied".into());
                return ApprovalVerdict::Stop { why };
            }
            State::Expired => {
                return ApprovalVerdict::Stop {
                    why: "not approved in time".into(),
                };
            }
            State::Cancelled => {
                return ApprovalVerdict::Stop {
                    why: "cancelled".into(),
                };
            }
            State::Done | State::Failed | State::Other => {
                return ApprovalVerdict::Stop {
                    why: "already used".into(),
                };
            }
            State::Waiting | State::Approved => {}
        }
    }
    if !reqs.is_empty()
        && reqs
            .iter()
            .all(|r| r.is_some_and(|r| r.state == State::Approved))
    {
        ApprovalVerdict::Run
    } else {
        ApprovalVerdict::Wait
    }
}

/// A short line about a rule: "Docker, Service (risky only) on hosts
/// tagged prod; 1 approval from the admins".
fn rule_summary(r: &Rule) -> String {
    let kinds: Vec<&str> = r.kinds.iter().map(|k| k.short()).collect();
    let mut s = kinds.join(", ");
    if r.risky_only {
        s.push_str(" (risky only)");
    }
    match &r.scope {
        Scope::All => s.push_str(" on all hosts"),
        Scope::Tag { tag } => s.push_str(&format!(" on hosts tagged {tag}")),
        Scope::Folder { .. } => s.push_str(" on hosts in a folder"),
        Scope::Workspace { .. } => s.push_str(" on hosts in a workspace"),
        Scope::Other => s.push_str(" on hosts this app does not know"),
    }
    let mut who: Vec<String> = Vec::new();
    if r.approvers.admins {
        who.push("the admins".into());
    }
    for p in &r.approvers.people {
        if Some(*p) == r.owner {
            who.push("you, from another device".into());
        } else {
            who.push("a chosen person".into());
        }
    }
    s.push_str(&format!(
        "; {} approval{} from {}",
        r.count,
        if r.count == 1 { "" } else { "s" },
        who.join(" or ")
    ));
    s
}

/// What a request runs, as this phone names it.
fn title_of(r: &Request, d: Option<&Details>, host_name: Option<&str>) -> String {
    match d {
        Some(d) => {
            let host = host_name
                .map(str::to_string)
                .unwrap_or_else(|| d.host_name.clone());
            if host.is_empty() {
                d.title.clone()
            } else {
                format!("{} on {host}", d.title)
            }
        }
        None => format!("{} ({})", r.kind.short(), r.rule_name),
    }
}

/// What a held action is, for the gate.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ApprovalAction {
    /// A snippet or a script typed or run on the host.
    Snippet,
    Container {
        name: String,
        action: DockerAction,
    },
    Project {
        name: String,
        action: DockerProjectAction,
    },
    Prune {
        kind: DockerResourceKind,
    },
    Service {
        unit: String,
        action: ServiceActionKind,
    },
    /// A write to a scheduled job (add, edit, pause, resume, delete, run
    /// now): a Service action with no run-again of its own.
    Job,
    /// Tunnels (on the server).
    Tunnel,
    Terminal,
    Files,
}

impl ApprovalAction {
    fn kind_and_again(&self) -> (ActionKind, Option<Again>) {
        match self {
            ApprovalAction::Snippet => (ActionKind::Snippet, None),
            ApprovalAction::Container { name, action } => (
                ActionKind::Docker,
                Some(Again::Container {
                    name: name.clone(),
                    action: (*action).into(),
                }),
            ),
            ApprovalAction::Project { name, action } => (
                ActionKind::Docker,
                Some(Again::Project {
                    name: name.clone(),
                    action: (*action).into(),
                }),
            ),
            ApprovalAction::Prune { kind } => (
                ActionKind::Docker,
                Some(Again::Prune {
                    kind: (*kind).into(),
                }),
            ),
            ApprovalAction::Service { unit, action } => (
                ActionKind::Service,
                Some(Again::Service {
                    unit: unit.clone(),
                    action: (*action).into(),
                }),
            ),
            ApprovalAction::Job => (ActionKind::Service, None),
            ApprovalAction::Tunnel => (ActionKind::Tunnel, None),
            ApprovalAction::Terminal => (ActionKind::Terminal, None),
            ApprovalAction::Files => (ActionKind::Files, None),
        }
    }

    /// The action of a run's Run again, when it is one a rule may hold.
    fn of_again(again: &Again) -> Option<ApprovalAction> {
        Some(match again {
            Again::Container { name, action } => ApprovalAction::Container {
                name: name.clone(),
                action: (*action).into(),
            },
            Again::Project { name, action } => ApprovalAction::Project {
                name: name.clone(),
                action: (*action).into(),
            },
            Again::Prune { kind } => ApprovalAction::Prune {
                kind: (*kind).into(),
            },
            Again::Service { unit, action } => ApprovalAction::Service {
                unit: unit.clone(),
                action: (*action).into(),
            },
            Again::ServerTunnels { forwards } if !forwards.is_empty() => ApprovalAction::Tunnel,
            _ => return None,
        })
    }
}

/// One host's part of an action about to run.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ApprovalItem {
    pub host_id: String,
    pub action: ApprovalAction,
    /// What it does: "Restart nginx", "Run snippet Backup".
    pub title: String,
    /// More about it: "Bash, with sudo".
    pub detail: String,
    /// The snippet's or script's full text, for the approvers.
    pub text: Option<String>,
}

/// How a held action stands.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ApprovalVerdict {
    /// Not all approved yet.
    Wait,
    /// Every request is approved: run it now (once).
    Run,
    /// One ended without approval: why ("denied by ann@example.com: not now").
    Stop { why: String },
}

/// A request, for the Approvals screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ApprovalRow {
    pub account_id: String,
    pub id: String,
    /// The account's email on that server.
    pub server: String,
    /// "Restart nginx on web-1", with the phone's own host name.
    pub title: String,
    /// "Service".
    pub kind: String,
    pub asked_email: String,
    pub asked_from: String,
    /// Unix milliseconds.
    pub asked_at_ms: i64,
    pub expires_at_ms: i64,
    pub rule_name: String,
    /// "Approved by ann@example.com from Phone: ok", one per vote.
    pub votes: Vec<String>,
    /// "1 of 2 approvals".
    pub progress: String,
    /// "Waiting for approval".
    pub state: String,
    /// "ok", "bad", "busy" or "muted".
    pub tone: String,
    /// The snippet's or script's full text, when it runs one.
    pub text: Option<String>,
    /// The details opened on this phone.
    pub readable: bool,
    /// This person may still vote on it.
    pub can_vote: bool,
    /// This person asked for it.
    pub mine: bool,
    /// Waiting or approved (Cancel is offered for one's own).
    pub open: bool,
}

/// The Approvals screen's lists.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ApprovalsInfo {
    /// A linked server has approvals.
    pub supported: bool,
    /// Waiting for this person's vote.
    pub waiting: Vec<ApprovalRow>,
    /// This person's own, still open.
    pub mine: Vec<ApprovalRow>,
    /// Ended, newest first.
    pub recent: Vec<ApprovalRow>,
}

/// A rule, for the Approvals screen (viewed on the phone).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ApprovalRuleRow {
    pub account_id: String,
    pub server: String,
    pub id: String,
    pub name: String,
    pub on: bool,
    /// One of this person's own: it may be turned on or off and deleted
    /// here; the rest is edited on the desktop or the web page.
    pub personal: bool,
    pub summary: String,
}

/// An Android notification about approvals.
/// How an approver's key stands on this phone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ApproverKeyState {
    /// Not used yet: pinned when a request is first sealed to it.
    New,
    /// Pinned here, not compared with its owner yet.
    Seen,
    /// Pinned and compared with its owner.
    Compared,
    /// The server shows another key than the pinned one (`pinned`'s
    /// fingerprint): nothing is sealed to it until trusted.
    Changed { pinned: String },
    /// The person has not set up approvals yet.
    NoKey,
}

/// An approver's key, for Approvals > Keys.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ApproverKey {
    pub id: String,
    pub email: String,
    /// The key the server shows now (empty without one).
    pub fingerprint: String,
    pub state: ApproverKeyState,
}

/// Approvals > Keys for one account.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ApprovalKeys {
    /// This account's own key (empty until it was opened this unlock).
    pub mine: String,
    pub people: Vec<ApproverKey>,
}

/// Whether `key` is the one whose fingerprint the person compared.
fn trusted_matches(key: &[u8; 32], compared: &str) -> bool {
    sa::fingerprint(key) == compared.trim()
}

fn key_state(s: KeyState) -> ApproverKeyState {
    match s {
        KeyState::New => ApproverKeyState::New,
        KeyState::Pinned { checked: false } => ApproverKeyState::Seen,
        KeyState::Pinned { checked: true } => ApproverKeyState::Compared,
        KeyState::Changed { pinned } => ApproverKeyState::Changed { pinned },
        KeyState::NoKey => ApproverKeyState::NoKey,
    }
}

/// The people who may approve the rules that apply to `me`, once each,
/// without `me`.
fn approver_people(
    lists: Vec<opnterm_proto::approvals::People>,
    me: Option<Uuid>,
) -> Vec<opnterm_proto::approvals::Person> {
    let mut out: Vec<opnterm_proto::approvals::Person> = Vec::new();
    for p in lists.into_iter().flat_map(|l| l.people) {
        if Some(p.id) != me && !out.iter().any(|o| o.id == p.id) {
            out.push(p);
        }
    }
    out.sort_by(|a, b| a.email.cmp(&b.email));
    out
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ApprovalNotice {
    pub account_id: String,
    pub request_id: String,
    /// "ann@example.com asks: Restart nginx on web-1".
    pub text: String,
    /// Waiting for this person's vote: offer Approve and Deny.
    pub to_vote: bool,
}

/// Where host `h` of workspace `ws` is, for the rules.
fn place_of(data: &opnterm_state::AppData, ws: WorkspaceId, h: Uuid) -> (HostPlace, String) {
    let Some(snap) = data.snapshot(ws) else {
        return (
            HostPlace {
                workspace: Some(ws),
                ..Default::default()
            },
            String::new(),
        );
    };
    let host = snap.hosts.iter().find(|x| x.id.0 == h);
    (
        HostPlace {
            tags: host
                .map(|x| x.settings.about.tags.clone())
                .unwrap_or_default(),
            folders: folder_chain(&snap.folders, host.and_then(|x| x.folder)),
            workspace: Some(ws),
        },
        host.map(|x| x.name.clone()).unwrap_or_default(),
    )
}

/// The person signed in to account `a`, and this phone's name there.
fn me(data: &opnterm_state::AppData, a: AccountId) -> Option<(Uuid, String)> {
    data.account_session(a)
        .ok()
        .flatten()
        .map(|r| (r.user_id, r.device_name))
}

fn mobile(e: SyncError) -> MobileError {
    MobileError::Invalid(e.user_message())
}

/// A held item: its account, rule, host and details.
struct Held {
    account: AccountId,
    rule: Rule,
    kind: ActionKind,
    risky: bool,
    host: HostId,
    details: Details,
}

impl Core {
    pub(crate) fn approvals_state(&self) -> std::sync::MutexGuard<'_, Approvals> {
        self.approvals.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn approvals_dir(&self) -> PathBuf {
        self.runs_state().dir().to_path_buf()
    }

    /// This phone's name for host `h` in account `a`'s workspaces.
    fn approval_host_name(&self, a: AccountId, h: Uuid) -> Option<String> {
        let data = self.data();
        data.workspaces_of(a).iter().find_map(|ws| {
            data.snapshot(*ws)?
                .hosts
                .iter()
                .find(|x| x.id.0 == h)
                .map(|x| x.name.clone())
        })
    }

    /// Account `a`'s approvals round: its identity (once per unlock), its
    /// rules and the requests changed since the last read, then the rules
    /// that hold its kept hosts. Call with the server work lock held.
    pub(crate) fn approvals_round(&self, a: AccountId) {
        let dir = self.approvals_dir();
        let (after, have_identity) = {
            let mut s = self.approvals_state();
            let b = s.book(&dir, a);
            if b.unsupported {
                return;
            }
            (b.inbox.after(), b.identity.is_some())
        };
        let Some((client, shared)) = self.live_session(a) else {
            return;
        };
        let (vault, who) = {
            let data = self.data();
            (data.account_vault(a).map(|v| v.duplicate()), me(&data, a))
        };
        let (Some(vault), Some((user, _))) = (vault, who) else {
            return;
        };
        let r = self.runtime.block_on(async {
            tokio::time::timeout(CALL, async {
                let rules = sa::rules(&client, &shared).await?;
                let identity = if have_identity {
                    None
                } else {
                    sa::ensure_identity(&client, &shared, &vault).await.ok()
                };
                let new = sa::read_requests(&client, &shared, after).await?;
                Ok::<_, SyncError>((rules, identity, new))
            })
            .await
            .unwrap_or_else(|_| Err(SyncError::Network("timed out".into())))
        });
        self.settle(a, &shared);
        let (rules, identity, new) = match r {
            Ok(x) => x,
            Err(e) if sa::not_supported(&e) => {
                self.approvals_state().book(&dir, a).unsupported = true;
                return;
            }
            Err(_) => return,
        };
        let unified = self.pushes_through_unified(a);
        {
            let mut s = self.approvals_state();
            let b = s.book(&dir, a);
            b.rules = Some(rules.clone());
            b.last_rules = Some(rules);
            if let Some(i) = identity {
                b.identity = Some(Arc::new(i));
            }
            let fresh = b.inbox.take(new, user);
            drop(s);
            self.open_requests(a, &vault);
            if !unified {
                self.note_fresh(a, fresh);
            }
            self.approvals_state().save(&dir, a);
        }
        self.send_held(a, user);
    }

    /// Opens the details of account `a`'s requests not opened yet.
    fn open_requests(&self, a: AccountId, vault: &opnterm_vault::UnlockedVault) {
        let dir = self.approvals_dir();
        let mut s = self.approvals_state();
        let b = s.book(&dir, a);
        let identity = b.identity.clone();
        let todo: Vec<Request> = b
            .inbox
            .requests
            .iter()
            .filter(|r| !b.opened.contains_key(&r.id))
            .cloned()
            .collect();
        for r in todo {
            let d = sa::open(&r, vault, identity.as_deref()).ok();
            // Without an identity yet, try again once there is one.
            if d.is_none() && identity.is_none() && r.own.is_none() {
                continue;
            }
            b.opened.insert(r.id, d);
        }
    }

    /// Notifications for what a read brought.
    fn note_fresh(&self, a: AccountId, fresh: sa::Fresh) {
        let dir = self.approvals_dir();
        let mut notes = Vec::new();
        for r in fresh.to_vote.iter().chain(fresh.mine.iter()) {
            let d = {
                let mut s = self.approvals_state();
                s.book(&dir, a).opened.get(&r.id).cloned().flatten()
            };
            let name = r.host.and_then(|h| self.approval_host_name(a, h));
            let title = title_of(r, d.as_ref(), name.as_deref());
            let to_vote = r.can_vote && r.state == State::Waiting;
            let text = if to_vote {
                format!("{} asks: {title}", r.asked_email)
            } else {
                match verdict(&[Some(r)]) {
                    ApprovalVerdict::Run => format!("Approved: {title}"),
                    ApprovalVerdict::Stop { why } => format!("Not run: {title}, {why}"),
                    ApprovalVerdict::Wait => continue,
                }
            };
            notes.push(ApprovalNotice {
                account_id: a.0.to_string(),
                request_id: r.id.to_string(),
                text,
                to_vote,
            });
        }
        self.approvals_state().pending.extend(notes);
    }

    /// Sends the rules that hold each kept host of account `a` when they
    /// changed (or every little while). Call with the server work lock
    /// held.
    fn send_held(&self, a: AccountId, user: Uuid) {
        let dir = self.approvals_dir();
        let Some(rules) = self.approvals_state().book(&dir, a).rules.clone() else {
            return;
        };
        let mut want: HashMap<HostId, Vec<Uuid>> = HashMap::new();
        {
            let data = self.data();
            for ws in data.workspaces_of(a) {
                let Some(snap) = data.snapshot(ws) else {
                    continue;
                };
                for h in &snap.hosts {
                    let (p, _) = place_of(&data, ws, h.id.0);
                    want.insert(h.id, held_by(&rules.rules, user, &p));
                }
            }
        }
        let mut parts: Vec<String> = want.iter().map(|(h, r)| format!("{}:{r:?}", h.0)).collect();
        parts.sort();
        let sig = parts.join(";");
        let now = opnterm_state::now_ms();
        let sent = {
            let mut s = self.approvals_state();
            let b = s.book(&dir, a);
            if b.held_sig.as_deref() == Some(sig.as_str()) && now - b.held_at < HELD_EVERY_MS {
                return;
            }
            b.held_sent.clone()
        };
        let Some((client, shared)) = self.live_session(a) else {
            return;
        };
        let r = self.runtime.block_on(async {
            tokio::time::timeout(CALL, async {
                let kept = opnterm_sync::level2::stored_credentials(&client, &shared).await?;
                let mut out = Vec::new();
                for k in kept.credentials {
                    let h = HostId(k.host);
                    let Some(rules) = want.get(&h) else { continue };
                    let before = sent.get(&h);
                    if before == Some(rules) || (before.is_none() && rules.is_empty()) {
                        continue;
                    }
                    sa::put_held(&client, &shared, h, rules.clone()).await?;
                    out.push((h, rules.clone()));
                }
                Ok::<_, SyncError>(out)
            })
            .await
            .unwrap_or_else(|_| Err(SyncError::Network("timed out".into())))
        });
        self.settle(a, &shared);
        if let Ok(done) = r {
            let mut s = self.approvals_state();
            let b = s.book(&dir, a);
            for (h, rules) in done {
                b.held_sent.insert(h, rules);
            }
            b.held_sig = Some(sig);
            b.held_at = now;
        }
    }

    /// Takes the approved request for what the server starts on host
    /// `host` (a server session's terminal, kept tunnels), if one is armed.
    pub(crate) fn take_armed(&self, host: Uuid, kind: ActionKind) -> Option<Uuid> {
        self.approvals_state().armed.remove(&(host, kind))
    }

    /// Takes the newest requests of account `a` into its inbox.
    fn took(&self, a: AccountId, reqs: Vec<Request>) {
        let dir = self.approvals_dir();
        let (who, vault) = {
            let data = self.data();
            (me(&data, a), data.account_vault(a).map(|v| v.duplicate()))
        };
        let Some((user, _)) = who else { return };
        {
            let mut s = self.approvals_state();
            let _ = s.book(&dir, a).inbox.take(reqs, user);
        }
        if let Some(v) = vault {
            self.open_requests(a, &v);
        }
        self.approvals_state().save(&dir, a);
    }

    /// The rules in force for account `a`, reading them first when none
    /// were read yet. Call without the server work lock.
    fn rules_for(&self, a: AccountId) -> Option<RuleList> {
        let dir = self.approvals_dir();
        let need = {
            let mut s = self.approvals_state();
            let b = s.book(&dir, a);
            b.rules.is_none() && b.last_rules.is_none() && !b.unsupported
        };
        if need && self.live_session(a).is_some() {
            let _work = self.server_work();
            self.approvals_round(a);
        }
        let mut s = self.approvals_state();
        let b = s.book(&dir, a);
        rules_in_force(b.rules.as_ref(), b.last_rules.as_ref(), b.unsupported).cloned()
    }

    /// Which of `items` a rule holds.
    fn held_of(&self, items: Vec<ApprovalItem>) -> Result<Vec<Held>, MobileError> {
        let mut out = Vec::new();
        for item in items {
            if item.host_id.starts_with(QUICK) {
                continue;
            }
            let host = parse_id(&item.host_id)?;
            let (a, ws, place, host_name, who) = {
                let data = self.data();
                let Ok(ws) = Self::host_workspace(&data, host) else {
                    continue;
                };
                let Some(a) = data.account_of(ws) else {
                    continue;
                };
                let (place, name) = place_of(&data, ws, host);
                (a, ws, place, name, me(&data, a))
            };
            let Some((user, device)) = who else { continue };
            let Some(rules) = self.rules_for(a) else {
                continue;
            };
            let (kind, again) = item.action.kind_and_again();
            let r = risky(kind, again.as_ref());
            let action = Action {
                kind,
                risky: r,
                host: Some(HostId(host)),
                place,
            };
            let Some(rule) = holding(&rules.rules, &action, user) else {
                continue;
            };
            out.push(Held {
                account: a,
                rule: rule.clone(),
                kind,
                risky: r,
                host: HostId(host),
                details: Details {
                    kind,
                    host: Some(HostId(host)),
                    host_name,
                    title: item.title,
                    detail: item.detail,
                    text: item.text,
                    again,
                    device,
                    workspace: Some(ws),
                },
            });
        }
        Ok(out)
    }

    fn cancel_ids(&self, ids: &[(AccountId, Uuid)]) {
        for (a, id) in ids {
            let id = *id;
            if let Ok(r) = self.with_session(*a, async move |c, s| sa::cancel(c, s, id).await) {
                self.took(*a, vec![r]);
            }
        }
    }
}

#[uniffi::export]
impl Core {
    /// The gate, before an action runs on hosts: asks for approval of each
    /// host a rule holds, and returns the requests' ids. Empty: nothing is
    /// held, run it now. Blocks (it may read the rules first): call it off
    /// the main thread.
    pub fn ask_approvals(&self, items: Vec<ApprovalItem>) -> Result<Vec<String>, MobileError> {
        let held = self.held_of(items)?;
        let mut asked: Vec<(AccountId, Uuid)> = Vec::new();
        for h in held {
            let vault = self
                .data()
                .account_vault(h.account)
                .map(|v| v.duplicate())
                .ok_or(MobileError::Locked)?;
            let Held {
                account,
                rule,
                kind,
                risky,
                host,
                details,
            } = h;
            let pins = {
                let dir = self.approvals_dir();
                self.approvals_state().book(&dir, account).pins.clone()
            };
            let r = self.with_session(account, async |c, s| {
                sa::ask(
                    c,
                    s,
                    &vault,
                    &pins,
                    Ask {
                        rule: &rule,
                        kind,
                        risky,
                        host: Some(host),
                        details: &details,
                    },
                )
                .await
            });
            match r {
                Ok(done) => {
                    if !done.new_pins.is_empty() {
                        let dir = self.approvals_dir();
                        let mut st = self.approvals_state();
                        st.book(&dir, account).pins.add_new(done.new_pins);
                        st.save(&dir, account);
                    }
                    asked.push((account, done.request.id));
                    self.took(account, vec![done.request]);
                }
                Err(e) => {
                    self.cancel_ids(&asked);
                    let why = match e {
                        SyncError::SignedOut => {
                            "A rule holds this for approval: sign in to its server first.".into()
                        }
                        e => e.user_message(),
                    };
                    return Err(MobileError::Invalid(why));
                }
            }
        }
        Ok(asked.into_iter().map(|(_, id)| id.to_string()).collect())
    }

    /// How the requests `ids` of a held action stand (as last read: call
    /// [`Core::refresh_approvals`] first). On Run, what the server starts
    /// itself takes its approval from here.
    pub fn approval_verdict(&self, ids: Vec<String>) -> ApprovalVerdict {
        let ids: Vec<Uuid> = ids.iter().filter_map(|i| Uuid::parse_str(i).ok()).collect();
        let mut s = self.approvals_state();
        let found: Vec<Option<Request>> = ids
            .iter()
            .map(|id| s.find(*id).map(|(_, r)| r.clone()))
            .collect();
        let refs: Vec<Option<&Request>> = found.iter().map(|r| r.as_ref()).collect();
        let v = verdict(&refs);
        if v == ApprovalVerdict::Run {
            for r in found.iter().flatten() {
                if let Some(h) = r.host
                    && matches!(r.kind, ActionKind::Terminal | ActionKind::Tunnel)
                {
                    s.armed.insert((h, r.kind), r.id);
                }
            }
        }
        v
    }

    /// Reads every signed-in account's approvals now (while an action of
    /// this phone waits). Blocks.
    pub fn refresh_approvals(&self) {
        let _work = self.server_work();
        let accounts: Vec<AccountId> = self.data().accounts().iter().map(|r| r.id).collect();
        for a in accounts {
            if self.live_session(a).is_some() {
                self.approvals_round(a);
            }
        }
    }

    /// Cancels the requests `ids` (Cancel on "Waiting for approval", or on
    /// one's own request). Blocks.
    pub fn cancel_approvals(&self, ids: Vec<String>) {
        let found: Vec<(AccountId, Uuid)> = {
            let s = self.approvals_state();
            ids.iter()
                .filter_map(|i| Uuid::parse_str(i).ok())
                .filter_map(|id| s.find(id).map(|(a, _)| (a, id)))
                .collect()
        };
        self.cancel_ids(&found);
    }

    /// Says how the approved action of requests `ids` went. A request the
    /// server already took (a server session) stays as it is. Blocks.
    pub fn approval_done(&self, ids: Vec<String>, ok: bool) {
        let found: Vec<(AccountId, Uuid)> = {
            let s = self.approvals_state();
            ids.iter()
                .filter_map(|i| Uuid::parse_str(i).ok())
                .filter_map(|id| s.find(id).map(|(a, _)| (a, id)))
                .collect()
        };
        for (a, id) in found {
            if let Ok(r) = self.with_session(a, async move |c, s| sa::done(c, s, id, ok).await) {
                self.took(a, vec![r]);
            }
        }
    }

    /// Approve (`yes`) or deny request `id` of account `account_id`, with
    /// an optional reason. Blocks.
    pub fn vote_approval(
        &self,
        account_id: String,
        id: String,
        yes: bool,
        reason: Option<String>,
    ) -> Result<(), MobileError> {
        let a = AccountId(parse_id(&account_id)?);
        let id = parse_id(&id)?;
        let r = self
            .with_session(a, async move |c, s| sa::vote(c, s, id, yes, reason).await)
            .map_err(mobile)?;
        self.took(a, vec![r]);
        Ok(())
    }

    /// The Approvals screen's lists, every account.
    pub fn approvals(&self) -> ApprovalsInfo {
        let dir = self.approvals_dir();
        let accounts: Vec<(AccountId, String, Option<Uuid>)> = {
            let data = self.data();
            data.accounts()
                .iter()
                .map(|r| (r.id, r.email.clone(), me(&data, r.id).map(|m| m.0)))
                .collect()
        };
        let now = opnterm_state::now_ms();
        let mut info = ApprovalsInfo {
            supported: false,
            waiting: Vec::new(),
            mine: Vec::new(),
            recent: Vec::new(),
        };
        for (a, email, user) in accounts {
            let (reqs, opened, unsupported) = {
                let mut s = self.approvals_state();
                let b = s.book(&dir, a);
                (b.inbox.requests.clone(), b.opened.clone(), b.unsupported)
            };
            info.supported |= !unsupported && user.is_some();
            for r in reqs {
                let d = opened.get(&r.id).cloned().flatten();
                let name = r.host.and_then(|h| self.approval_host_name(a, h));
                let yes = r.votes.iter().filter(|v| v.yes).count();
                let mine = Some(r.asked_by) == user;
                let open = !r.state.over();
                let row = ApprovalRow {
                    account_id: a.0.to_string(),
                    id: r.id.to_string(),
                    server: email.clone(),
                    title: title_of(&r, d.as_ref(), name.as_deref()),
                    kind: r.kind.short().to_string(),
                    asked_email: r.asked_email.clone(),
                    asked_from: r.asked_from.clone(),
                    asked_at_ms: r.asked_at,
                    expires_at_ms: r.expires_at,
                    rule_name: r.rule_name.clone(),
                    votes: r
                        .votes
                        .iter()
                        .map(|v| {
                            let what = if v.yes { "Approved" } else { "Denied" };
                            match v.reason.as_deref().filter(|x| !x.is_empty()) {
                                Some(x) => format!("{what} by {} from {}: {x}", v.email, v.from),
                                None => format!("{what} by {} from {}", v.email, v.from),
                            }
                        })
                        .collect(),
                    progress: format!(
                        "{yes} of {} approval{}",
                        r.count,
                        if r.count == 1 { "" } else { "s" }
                    ),
                    state: r.state.label().to_string(),
                    tone: r.state.tone().to_string(),
                    text: d.as_ref().and_then(|d| d.text.clone()),
                    readable: d.is_some(),
                    can_vote: r.can_vote && r.state == State::Waiting && r.expires_at > now,
                    mine,
                    open,
                };
                if row.can_vote {
                    info.waiting.push(row);
                } else if mine && open {
                    info.mine.push(row);
                } else if !open {
                    info.recent.push(row);
                }
            }
        }
        info.waiting.sort_by_key(|r| r.asked_at_ms);
        info.mine.sort_by_key(|r| std::cmp::Reverse(r.asked_at_ms));
        info.recent
            .sort_by_key(|r| std::cmp::Reverse(r.asked_at_ms));
        info.recent.truncate(RECENT);
        info
    }

    /// Requests waiting for this person's vote, every account.
    pub fn approvals_waiting(&self) -> u32 {
        let dir = self.approvals_dir();
        let accounts: Vec<AccountId> = self.data().accounts().iter().map(|r| r.id).collect();
        let mut s = self.approvals_state();
        accounts
            .into_iter()
            .map(|a| s.book(&dir, a).inbox.waiting() as u32)
            .sum()
    }

    /// Every account's rules, in order (the server's, then one's own).
    pub fn approval_rules(&self) -> Vec<ApprovalRuleRow> {
        let dir = self.approvals_dir();
        let accounts: Vec<(AccountId, String, Option<Uuid>)> = {
            let data = self.data();
            data.accounts()
                .iter()
                .map(|r| (r.id, r.email.clone(), me(&data, r.id).map(|m| m.0)))
                .collect()
        };
        let mut out = Vec::new();
        for (a, email, user) in accounts {
            let rules = {
                let mut s = self.approvals_state();
                let b = s.book(&dir, a);
                rules_in_force(b.rules.as_ref(), b.last_rules.as_ref(), b.unsupported).cloned()
            };
            let Some(rules) = rules else { continue };
            for r in &rules.rules {
                out.push(ApprovalRuleRow {
                    account_id: a.0.to_string(),
                    server: email.clone(),
                    id: r.id.to_string(),
                    name: r.name.clone(),
                    on: r.on,
                    personal: r.owner.is_some() && r.owner == user,
                    summary: rule_summary(r),
                });
            }
        }
        out
    }

    /// Turns one of this person's own rules on or off. Blocks.
    pub fn set_approval_rule_on(
        &self,
        account_id: String,
        rule_id: String,
        on: bool,
    ) -> Result<(), MobileError> {
        let a = AccountId(parse_id(&account_id)?);
        let mut rule = self.own_rule(a, parse_id(&rule_id)?)?;
        rule.on = on;
        self.with_session(a, async |c, s| sa::save_rule(c, s, &rule).await)
            .map_err(mobile)?;
        self.reread_rules(a);
        Ok(())
    }

    /// Deletes one of this person's own rules. Blocks.
    pub fn delete_approval_rule(
        &self,
        account_id: String,
        rule_id: String,
    ) -> Result<(), MobileError> {
        let a = AccountId(parse_id(&account_id)?);
        let rule = self.own_rule(a, parse_id(&rule_id)?)?;
        let id = rule.id;
        self.with_session(a, async move |c, s| sa::delete_rule(c, s, id).await)
            .map_err(mobile)?;
        self.reread_rules(a);
        Ok(())
    }

    /// Approvals > Keys for `account_id`: this account's own key and the
    /// keys of everyone who may approve its rules, as the server shows them
    /// now, against what this phone pinned. Blocks.
    pub fn approval_keys(&self, account_id: String) -> Result<ApprovalKeys, MobileError> {
        let a = AccountId(parse_id(&account_id)?);
        let dir = self.approvals_dir();
        let user = me(&self.data(), a).map(|m| m.0);
        let (rules, mine) = {
            let mut s = self.approvals_state();
            let b = s.book(&dir, a);
            let rules = rules_in_force(b.rules.as_ref(), b.last_rules.as_ref(), b.unsupported)
                .cloned()
                .unwrap_or_default();
            let mine = b
                .identity
                .as_deref()
                .map(sa::my_fingerprint)
                .unwrap_or_default();
            (rules, mine)
        };
        let ids: Vec<Uuid> = rules.rules.iter().filter(|r| r.on).map(|r| r.id).collect();
        let lists = self
            .with_session(a, async move |c, s| {
                let mut out = Vec::new();
                for id in ids {
                    // A rule that does not apply to this person is not found.
                    if let Ok(p) = sa::approvers(c, s, id).await {
                        out.push(p);
                    }
                }
                Ok(out)
            })
            .map_err(mobile)?;
        let people = approver_people(lists, user);
        let s = self.approvals_state();
        let pins = s.books.get(&a).map(|b| b.pins.clone()).unwrap_or_default();
        Ok(ApprovalKeys {
            mine,
            people: pins
                .view(&people)
                .into_iter()
                .map(|k| ApproverKey {
                    id: k.id.to_string(),
                    email: k.email,
                    fingerprint: k.fingerprint,
                    state: key_state(k.state),
                })
                .collect(),
        })
    }

    /// Marks an approver's pinned key as compared with its owner (or not).
    pub fn mark_key_compared(
        &self,
        account_id: String,
        person_id: String,
        compared: bool,
    ) -> Result<(), MobileError> {
        let a = AccountId(parse_id(&account_id)?);
        let id = parse_id(&person_id)?;
        let dir = self.approvals_dir();
        let mut s = self.approvals_state();
        s.book(&dir, a).pins.set_checked(id, compared);
        s.save(&dir, a);
        Ok(())
    }

    /// Trusts an approver's new key after the person compared it with its
    /// owner: `fingerprint` is the one the screen showed. Requests are
    /// sealed to it again. Refused when the server shows another key by
    /// now. Blocks.
    pub fn trust_new_key(
        &self,
        account_id: String,
        person_id: String,
        fingerprint: String,
    ) -> Result<(), MobileError> {
        let a = AccountId(parse_id(&account_id)?);
        let id = parse_id(&person_id)?;
        let dir = self.approvals_dir();
        let ids: Vec<Uuid> = {
            let mut s = self.approvals_state();
            let b = s.book(&dir, a);
            rules_in_force(b.rules.as_ref(), b.last_rules.as_ref(), b.unsupported)
                .map(|r| r.rules.iter().filter(|r| r.on).map(|r| r.id).collect())
                .unwrap_or_default()
        };
        // The served key itself, read again (a fingerprint can't be pinned).
        let served = self
            .with_session(a, async move |c, s| {
                for rid in ids {
                    if let Ok(people) = sa::approvers(c, s, rid).await
                        && let Some(p) = people.people.into_iter().find(|x| x.id == id)
                    {
                        return Ok(Some(p));
                    }
                }
                Ok(None)
            })
            .map_err(mobile)?
            .ok_or_else(|| MobileError::Invalid("That person no longer approves here.".into()))?;
        let key = served
            .public_key
            .as_ref()
            .and_then(|k| <[u8; 32]>::try_from(k.as_bytes()).ok())
            .ok_or_else(|| MobileError::Invalid("This person has no key to trust.".into()))?;
        if !trusted_matches(&key, &fingerprint) {
            return Err(MobileError::Invalid(
                "The key changed again since you compared it. Look at it again.".into(),
            ));
        }
        let mut s = self.approvals_state();
        s.book(&dir, a).pins.trust(id, &served.email, &key);
        s.save(&dir, a);
        Ok(())
    }

    /// New approval notifications from the last reads, oldest first: those
    /// waiting for this person's vote, and how this person's own ended.
    /// Accounts that push through UnifiedPush are left out (theirs arrive
    /// by push).
    pub fn take_new_approvals(&self) -> Vec<ApprovalNotice> {
        std::mem::take(&mut self.approvals_state().pending)
    }

    /// What a run's Run again would do, as gate items (Docker, Services,
    /// tunnels on the server); empty when a rule never holds it here.
    pub fn approval_items_for_run(&self, run_id: String) -> Vec<ApprovalItem> {
        let Some(found) = Uuid::parse_str(&run_id)
            .ok()
            .and_then(|id| self.find_run(id))
        else {
            return Vec::new();
        };
        let e: RunEntry = found.entry;
        let Some(action) = e.again.as_ref().and_then(ApprovalAction::of_again) else {
            return Vec::new();
        };
        e.targets
            .iter()
            .filter_map(|t| t.host)
            .map(|h| ApprovalItem {
                host_id: h.0.to_string(),
                action: action.clone(),
                title: e.title.clone(),
                detail: e.detail.clone(),
                text: None,
            })
            .collect()
    }

    /// A script run on `host_ids`, as gate items (with the script's text).
    pub fn approval_items_for_script(
        &self,
        script_id: String,
        host_ids: Vec<String>,
    ) -> Result<Vec<ApprovalItem>, MobileError> {
        let sid = parse_id(&script_id)?;
        let script = {
            let data = self.data();
            data.workspaces()
                .iter()
                .filter_map(|w| data.snapshot(w.id))
                .find_map(|s| s.scripts.iter().find(|x| x.id.0 == sid).cloned())
                .ok_or(MobileError::NotFound)?
        };
        Ok(host_ids
            .into_iter()
            .map(|h| ApprovalItem {
                host_id: h,
                action: ApprovalAction::Snippet,
                title: format!("Run script {}", script.name),
                detail: script.kind.label().to_string(),
                text: Some(script.body.clone()),
            })
            .collect())
    }
}

impl Core {
    /// One of this person's own rules of account `a`, as last read.
    fn own_rule(&self, a: AccountId, id: Uuid) -> Result<Rule, MobileError> {
        let dir = self.approvals_dir();
        let user = me(&self.data(), a).map(|m| m.0);
        let mut s = self.approvals_state();
        let b = s.book(&dir, a);
        rules_in_force(b.rules.as_ref(), b.last_rules.as_ref(), b.unsupported)
            .and_then(|l| l.rules.iter().find(|r| r.id == id).cloned())
            .filter(|r| r.owner.is_some() && r.owner == user)
            .ok_or_else(|| {
                MobileError::Invalid(
                    "Only your own rules change here; the server's change on the desktop or \
                     the web page."
                        .into(),
                )
            })
    }

    /// Reads account `a`'s rules again after a change.
    fn reread_rules(&self, a: AccountId) {
        let dir = self.approvals_dir();
        if let Ok(rules) = self.with_session(a, async |c, s| sa::rules(c, s).await) {
            let mut s = self.approvals_state();
            let b = s.book(&dir, a);
            b.rules = Some(rules.clone());
            b.last_rules = Some(rules);
            s.save(&dir, a);
        }
    }
}

/// A request as a Run history row, for each account's requests (#108).
pub(crate) fn history_entries(core: &Core) -> Vec<RunEntry> {
    let dir = core.approvals_dir();
    let accounts: Vec<AccountId> = core.data().accounts().iter().map(|r| r.id).collect();
    let mut out = Vec::new();
    for a in accounts {
        let (reqs, opened) = {
            let mut s = core.approvals_state();
            let b = s.book(&dir, a);
            (b.inbox.requests.clone(), b.opened.clone())
        };
        for r in reqs {
            let d = opened.get(&r.id).cloned().flatten();
            let mut e = request_entry(&r, d.as_ref());
            if let (Some(t), Some(h)) = (e.targets.first_mut(), r.host)
                && let Some(name) = core.approval_host_name(a, h)
            {
                t.name = name;
            }
            out.push(e);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::B64;
    use opnterm_proto::approvals::{Approvers, DEFAULT_WAIT, Vote};

    fn req(state: State, votes: Vec<Vote>) -> Request {
        Request {
            id: Uuid::new_v4(),
            rule: Uuid::new_v4(),
            rule_name: "Prod".into(),
            asked_by: Uuid::new_v4(),
            asked_email: "bob@example.com".into(),
            asked_from: "PC".into(),
            from_here: false,
            asked_at: 1,
            expires_at: 2,
            kind: ActionKind::Service,
            risky: true,
            host: None,
            sealed: B64(vec![]),
            own: None,
            boxed: None,
            votes,
            count: 1,
            state,
            updated: 1,
            can_vote: false,
            by_server: false,
        }
    }

    fn rules() -> RuleList {
        RuleList {
            rules: vec![Rule {
                id: Uuid::new_v4(),
                name: "Prod".into(),
                on: true,
                order: 0,
                owner: None,
                kinds: vec![ActionKind::Service],
                risky_only: true,
                scope: Scope::Tag { tag: "prod".into() },
                applies_to: vec![],
                approvers: Approvers {
                    admins: true,
                    people: vec![],
                },
                count: 1,
                self_ok: false,
                other_device: false,
                wait_secs: DEFAULT_WAIT,
            }],
            admin: false,
        }
    }

    #[test]
    fn a_held_action_runs_only_when_every_request_is_approved() {
        let w = req(State::Waiting, vec![]);
        let a = req(State::Approved, vec![]);
        assert_eq!(verdict(&[]), ApprovalVerdict::Wait);
        assert_eq!(verdict(&[Some(&w), Some(&a)]), ApprovalVerdict::Wait);
        assert_eq!(verdict(&[Some(&a), None]), ApprovalVerdict::Wait);
        assert_eq!(verdict(&[Some(&a), Some(&a)]), ApprovalVerdict::Run);
        let no = Vote {
            by: Uuid::new_v4(),
            email: "ann@example.com".into(),
            from: "Phone".into(),
            yes: false,
            reason: Some("not now".into()),
            at: 1,
        };
        let d = req(State::Denied, vec![no]);
        assert_eq!(
            verdict(&[Some(&a), Some(&d)]),
            ApprovalVerdict::Stop {
                why: "denied by ann@example.com: not now".into()
            }
        );
        let e = req(State::Expired, vec![]);
        assert_eq!(
            verdict(&[Some(&e)]),
            ApprovalVerdict::Stop {
                why: "not approved in time".into()
            }
        );
        let used = req(State::Done, vec![]);
        assert!(matches!(
            verdict(&[Some(&used)]),
            ApprovalVerdict::Stop { .. }
        ));
    }

    #[test]
    fn the_last_rules_hold_when_a_read_fails() {
        let fresh = rules();
        let last = rules();
        assert_eq!(
            rules_in_force(Some(&fresh), Some(&last), false),
            Some(&fresh)
        );
        assert_eq!(rules_in_force(None, Some(&last), false), Some(&last));
        assert_eq!(rules_in_force(None, None, false), None, "never read");
        assert_eq!(
            rules_in_force(Some(&fresh), None, true),
            None,
            "older server"
        );
    }

    #[test]
    fn the_inbox_and_last_rules_are_saved() {
        let dir = tempfile::tempdir().unwrap();
        let a = AccountId(Uuid::new_v4());
        let mut s = Approvals::default();
        let b = s.book(dir.path(), a);
        b.last_rules = Some(rules());
        let _ = b
            .inbox
            .take(vec![req(State::Waiting, vec![])], Uuid::new_v4());
        s.save(dir.path(), a);

        let mut again = Approvals::default();
        let b = again.book(dir.path(), a);
        assert_eq!(b.inbox.requests.len(), 1);
        assert_eq!(
            b.last_rules,
            Some(rules()).map(|mut r| {
                r.rules[0].id = b.last_rules.as_ref().unwrap().rules[0].id;
                r
            })
        );
        // An older file without rules, or a damaged one.
        let (inbox, r, pins) = saved_from_text(Some(r#"{"requests":[]}"#));
        assert!(inbox.requests.is_empty() && r.is_none() && pins.pins.is_empty());
        let (_, r, _) = saved_from_text(Some("junk"));
        assert!(r.is_none());
    }

    #[test]
    fn actions_name_their_kind_and_whether_they_are_risky() {
        let (k, again) = ApprovalAction::Service {
            unit: "nginx".into(),
            action: ServiceActionKind::Restart,
        }
        .kind_and_again();
        assert_eq!(k, ActionKind::Service);
        assert!(risky(k, again.as_ref()));
        let (k, again) = ApprovalAction::Service {
            unit: "nginx".into(),
            action: ServiceActionKind::Start,
        }
        .kind_and_again();
        assert!(!risky(k, again.as_ref()));
        // A job write is held as a Service action, with no run-again.
        let (k, again) = ApprovalAction::Job.kind_and_again();
        assert_eq!((k, again), (ActionKind::Service, None));
        let (k, _) = ApprovalAction::Terminal.kind_and_again();
        assert_eq!(k, ActionKind::Terminal);
        // Run again of a server tunnel change: held as a tunnel; stopping
        // them is never held.
        assert_eq!(
            ApprovalAction::of_again(&Again::ServerTunnels {
                forwards: vec!["db:5432".into()]
            }),
            Some(ApprovalAction::Tunnel)
        );
        assert_eq!(
            ApprovalAction::of_again(&Again::ServerTunnels { forwards: vec![] }),
            None
        );
    }

    #[test]
    fn titles_use_the_phones_host_name() {
        let r = req(State::Waiting, vec![]);
        let d = Details {
            kind: ActionKind::Service,
            host: None,
            host_name: "10.0.0.5".into(),
            title: "Restart nginx".into(),
            detail: String::new(),
            text: None,
            again: None,
            device: "PC".into(),
            workspace: None,
        };
        assert_eq!(
            title_of(&r, Some(&d), Some("web-1")),
            "Restart nginx on web-1"
        );
        assert_eq!(title_of(&r, Some(&d), None), "Restart nginx on 10.0.0.5");
        assert_eq!(title_of(&r, None, None), "Service (Prod)");
        assert!(rule_summary(&rules().rules[0]).contains("hosts tagged prod"));
    }

    fn person(id: Uuid, email: &str, key: Option<[u8; 32]>) -> opnterm_proto::approvals::Person {
        opnterm_proto::approvals::Person {
            id,
            email: email.into(),
            admin: false,
            public_key: key.map(|k| B64(k.to_vec())),
        }
    }

    #[test]
    fn keys_list_each_approver_once_without_me_and_map_their_state() {
        let me = Uuid::new_v4();
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let lists = vec![
            opnterm_proto::approvals::People {
                people: vec![
                    person(bob, "bob@x", None),
                    person(me, "me@x", Some([9; 32])),
                ],
            },
            opnterm_proto::approvals::People {
                people: vec![
                    person(alice, "alice@x", Some([1; 32])),
                    person(bob, "bob@x", None),
                ],
            },
        ];
        let people = approver_people(lists, Some(me));
        let emails: Vec<&str> = people.iter().map(|p| p.email.as_str()).collect();
        assert_eq!(emails, vec!["alice@x", "bob@x"]);

        let mut pins = KeyPins::default();
        let v = pins.view(&people);
        assert_eq!(key_state(v[0].state.clone()), ApproverKeyState::New);
        assert_eq!(key_state(v[1].state.clone()), ApproverKeyState::NoKey);
        pins.trust(alice, "alice@x", &[1; 32]);
        assert_eq!(
            key_state(pins.view(&people)[0].state.clone()),
            ApproverKeyState::Seen
        );
        pins.set_checked(alice, true);
        assert_eq!(
            key_state(pins.view(&people)[0].state.clone()),
            ApproverKeyState::Compared
        );
        let swapped = vec![person(alice, "alice@x", Some([2; 32]))];
        assert_eq!(
            key_state(pins.view(&swapped)[0].state.clone()),
            ApproverKeyState::Changed {
                pinned: sa::fingerprint(&[1; 32])
            }
        );
        // Only the compared fingerprint's key is trusted.
        assert!(trusted_matches(&[2; 32], &sa::fingerprint(&[2; 32])));
        assert!(!trusted_matches(&[2; 32], &sa::fingerprint(&[1; 32])));
    }

    #[test]
    fn pins_are_saved_with_the_inbox() {
        let dir = tempfile::tempdir().unwrap();
        let a = AccountId(Uuid::new_v4());
        let alice = Uuid::new_v4();
        let mut s = Approvals::default();
        s.book(dir.path(), a).pins.trust(alice, "alice@x", &[1; 32]);
        s.book(dir.path(), a).pins.set_checked(alice, true);
        s.save(dir.path(), a);
        let mut again = Approvals::default();
        assert_eq!(
            again.book(dir.path(), a).pins.check(alice, Some(&[1; 32])),
            KeyState::Pinned { checked: true }
        );
    }
}
