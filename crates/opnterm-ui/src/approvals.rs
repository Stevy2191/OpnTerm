// SPDX-License-Identifier: GPL-3.0-or-later
//! Approvals (#110) on the desktop: each server account's rules and
//! requests, the system notifications for them, and the gate every action
//! goes through.
//!
//! - [`tick`] (with sync, about every second) reads each signed-in
//!   account's rules and requests about every minute (every few seconds
//!   while an action of this computer waits for approval). The account's
//!   identity is made or opened once per unlock and kept in memory only.
//!   A server that predates approvals answers 404: nothing is held and
//!   nothing shows until the app restarts. The requests are saved as
//!   `approvals-<account>.json` in the data folder.
//! - [`guard`] is called before an action runs. When a rule of the
//!   workspace's server holds it for one of its hosts, it does not run: a
//!   request is sent for each held host, the window says "Waiting for
//!   approval" (with Cancel), and it runs once every request is approved.
//!   Denied, expired or cancelled: it says why and nothing runs.
//! - The rules hold OpnTerm's own apps back from running an action by
//!   mistake; they cannot stop someone with another SSH client.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AsyncApp, Entity, Global};
use opnterm_core::approvals::{Action, Details, HostPlace, folder_chain, held_by, risky};
use opnterm_core::ids::{AccountId, HostId, WorkspaceId};
use opnterm_core::run_history::{Again, RunEntry};
use opnterm_proto::ErrorCode;
use opnterm_proto::approvals::{ActionKind, Person, Request, Rule, RuleList, State};
use opnterm_state::{AppData, ServerStatus, now_ms};
use opnterm_sync::SyncError;
use opnterm_sync::approvals::{self as sa, ApprovalsInbox, Ask, KeyPins, PersonKey};
use opnterm_vault::admin_recovery::KeyPair;
use uuid::Uuid;

use crate::server_close::toast;
use crate::server_notices::server_label;
use crate::server_sessions::{ServerSessions, account_call};

/// How often an account is read.
pub const EVERY_MS: i64 = 60_000;
/// How often while an action here waits for approval.
pub const WAITING_EVERY_MS: i64 = 5_000;
/// How long after a failed read it is tried again.
pub const RETRY_MS: i64 = 30_000;
/// How often the kept hosts' rules are sent again even if nothing changed
/// here (a host kept from another device).
const HELD_EVERY_MS: i64 = 10 * 60_000;

/// The empty state of the Approvals lists.
pub const EMPTY_TEXT: &str = "Nothing is waiting. Actions a rule holds for approval show up here.";
/// A request whose details do not open here.
pub const UNREADABLE_TEXT: &str = "This request's details do not open on this device";

/// One account's rules, requests and how its reads stand.
#[derive(Default)]
struct Book {
    inbox: ApprovalsInbox,
    loaded: bool,
    busy: bool,
    last: i64,
    failed_at: Option<i64>,
    /// The server has no approvals (404).
    unsupported: bool,
    /// The rules as read this session (`None` until a read worked).
    rules: Option<RuleList>,
    /// The last rules ever read, saved with the inbox: used when a fresh
    /// read fails, so an unreachable server never lets a held action run.
    last_rules: Option<RuleList>,
    /// This account's identity, opened (memory only).
    identity: Option<Arc<KeyPair>>,
    /// Approvers' keys pinned on this device (saved with the inbox).
    pins: KeyPins,
    /// The approvers of the rules that apply to this person, for Keys.
    keys: Vec<Person>,
    keys_busy: bool,
    /// Each request's details as this device opened them (`None`: they do
    /// not open here).
    opened: HashMap<Uuid, Option<Details>>,
    /// The rules last sent for each kept host.
    held_sent: HashMap<HostId, Vec<Uuid>>,
    held_sig: Option<String>,
    held_at: i64,
    held_busy: bool,
}

/// What runs once a held action is approved; `true`: report it done now
/// (`false`: the server takes the approval itself).
type Run = Box<dyn FnOnce(&[Uuid], &mut App) -> bool>;

enum Stage {
    /// The rules of these accounts are being read first.
    Checking(Vec<AccountId>),
    /// Requests are being sent.
    Asking,
    /// Waiting for these requests.
    Waiting(Vec<(AccountId, Uuid)>),
}

struct Group {
    id: u64,
    title: String,
    items: Vec<Item>,
    stage: Stage,
    run: Option<Run>,
}

/// The approvals of this computer's server accounts.
#[derive(Default)]
pub struct Approvals {
    books: HashMap<AccountId, Book>,
    /// Notifications to show: (title, body).
    fresh: Vec<(String, String)>,
    groups: Vec<Group>,
    next_group: u64,
    /// Bumped on every change, for views.
    rev: u64,
}

impl Global for Approvals {}

/// One host's part of an action, for [`guard`].
#[derive(Clone, Debug)]
pub struct Item {
    pub workspace: WorkspaceId,
    pub host: HostId,
    pub kind: ActionKind,
    /// "Restart nginx", "Run snippet Backup", "Open a terminal".
    pub title: String,
    pub detail: String,
    /// A snippet's or script's full text.
    pub text: Option<String>,
    pub again: Option<Again>,
}

impl Item {
    pub fn new(workspace: WorkspaceId, host: HostId, kind: ActionKind, title: &str) -> Item {
        Item {
            workspace,
            host,
            kind,
            title: title.to_string(),
            detail: String::new(),
            text: None,
            again: None,
        }
    }

    pub fn detail(mut self, d: &str) -> Item {
        self.detail = d.to_string();
        self
    }

    pub fn text(mut self, t: &str) -> Item {
        self.text = Some(t.to_string());
        self
    }

    pub fn again(mut self, a: Again) -> Item {
        self.again = Some(a);
        self
    }
}

fn path(a: AccountId) -> Option<PathBuf> {
    opnterm_state::paths::data_dir().map(|d| d.join(format!("approvals-{}.json", a.0)))
}

/// What is saved per account: the inbox, and the last rules read in its
/// `rules` field (files from before the rules were kept load with none).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub inbox: ApprovalsInbox,
    pub rules: Option<RuleList>,
    /// Approvers' keys pinned here (`pins`; none in older files).
    pub pins: KeyPins,
}

/// A saved account; a missing or damaged one reads as empty.
pub fn saved_from_text(text: Option<&str>) -> Saved {
    let Some(v) = text.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok()) else {
        return Saved::default();
    };
    Saved {
        rules: v
            .get("rules")
            .and_then(|r| serde_json::from_value(r.clone()).ok()),
        pins: v
            .get("pins")
            .and_then(|r| serde_json::from_value(r.clone()).ok())
            .unwrap_or_default(),
        inbox: serde_json::from_value(v).unwrap_or_default(),
    }
}

/// [`Saved`] as written to the file.
pub fn saved_text(s: &Saved) -> Option<String> {
    let mut v = serde_json::to_value(&s.inbox).ok()?;
    if let (Some(o), Some(r)) = (v.as_object_mut(), &s.rules) {
        o.insert("rules".into(), serde_json::to_value(r).ok()?);
    }
    if let Some(o) = v.as_object_mut()
        && !s.pins.pins.is_empty()
    {
        o.insert("pins".into(), serde_json::to_value(&s.pins).ok()?);
    }
    serde_json::to_string(&v).ok()
}

/// A saved inbox (see [`saved_from_text`]).
pub fn inbox_from_text(text: Option<&str>) -> ApprovalsInbox {
    saved_from_text(text).inbox
}

fn save(a: AccountId, cx: &mut App) {
    let b = book(a, cx);
    let saved = Saved {
        inbox: b.inbox.clone(),
        rules: b.last_rules.clone(),
        pins: b.pins.clone(),
    };
    let Some(p) = path(a) else { return };
    if let Some(dir) = p.parent() {
        let _ = opnterm_state::paths::ensure_private_dir(dir);
    }
    if let Some(json) = saved_text(&saved) {
        let _ = std::fs::write(p, json);
    }
}

/// The rules [`guard`] goes by: the fresh ones, else the last known ones
/// (a read failed: the server may be unreachable), else none (never read:
/// a new install, or a server without approvals).
pub fn rules_in_force<'a>(
    fresh: Option<&'a RuleList>,
    last: Option<&'a RuleList>,
    unsupported: bool,
) -> Option<&'a RuleList> {
    if unsupported {
        return None;
    }
    fresh.or(last)
}

/// Whether an account is due to be read now.
pub fn due(now: i64, last: i64, failed_at: Option<i64>, waiting: bool) -> bool {
    match failed_at {
        Some(f) => now - f >= RETRY_MS,
        None => now - last >= if waiting { WAITING_EVERY_MS } else { EVERY_MS },
    }
}

/// How a held action's requests stand, for [`guard`]'s waiting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Not all approved yet.
    Wait,
    /// Every request is approved: run it now.
    Run,
    /// One ended without approval: why.
    Stop(String),
}

/// Whether a held action may run, from its requests as read (`None`: not
/// listed yet).
pub fn verdict(reqs: &[Option<&Request>]) -> Verdict {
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
                return Verdict::Stop(why);
            }
            State::Expired => return Verdict::Stop("not approved in time".into()),
            State::Cancelled => return Verdict::Stop("cancelled".into()),
            State::Done | State::Failed | State::Other => {
                return Verdict::Stop("already used".into());
            }
            State::Waiting | State::Approved => {}
        }
    }
    if !reqs.is_empty()
        && reqs
            .iter()
            .all(|r| r.is_some_and(|r| r.state == State::Approved))
    {
        Verdict::Run
    } else {
        Verdict::Wait
    }
}

/// The rule holding each item (index), for person `me`.
pub fn held_items<'a>(
    rules: &'a [Rule],
    me: Uuid,
    items: &[(ActionKind, Option<Again>, HostId, HostPlace)],
) -> Vec<(usize, &'a Rule)> {
    items
        .iter()
        .enumerate()
        .filter_map(|(i, (kind, again, host, place))| {
            let action = Action {
                kind: *kind,
                risky: risky(*kind, again.as_ref()),
                host: Some(*host),
                place: place.clone(),
            };
            opnterm_core::approvals::holding(rules, &action, me).map(|r| (i, r))
        })
        .collect()
}

fn all(cx: &mut App) -> &mut Approvals {
    cx.default_global::<Approvals>()
}

fn book(a: AccountId, cx: &mut App) -> &mut Book {
    let b = all(cx).books.entry(a).or_default();
    if !b.loaded {
        b.loaded = true;
        let text = path(a).and_then(|p| std::fs::read_to_string(p).ok());
        let saved = saved_from_text(text.as_deref());
        b.inbox = saved.inbox;
        b.last_rules = saved.rules;
        b.pins = saved.pins;
    }
    b
}

fn bump(cx: &mut App) {
    all(cx).rev += 1;
}

/// Changes whenever anything here changes.
pub fn rev(cx: &App) -> u64 {
    cx.try_global::<Approvals>().map_or(0, |a| a.rev)
}

/// Who this computer is signed in as on account `a`.
fn me(a: AccountId, cx: &App) -> Option<opnterm_proto::UserInfo> {
    ServerSessions::live(a, cx).map(|(_, s)| s.user())
}

fn ready_accounts(data: &Entity<AppData>, cx: &App) -> Vec<AccountId> {
    let d = data.read(cx);
    d.accounts()
        .iter()
        .map(|r| r.id)
        .filter(|a| {
            d.is_account_unlocked(*a)
                && d.account_status(*a) == Some(ServerStatus::SignedIn)
                && ServerSessions::live(*a, cx).is_some()
        })
        .collect()
}

/// Called about every second (with sync): reads the accounts that are due.
pub fn tick(data: &Entity<AppData>, cx: &mut App) {
    let now = now_ms();
    let ready = ready_accounts(data, cx);
    // A lock or a sign-out forgets the identity.
    let gone: Vec<AccountId> = all(cx)
        .books
        .iter()
        .filter(|(a, b)| b.identity.is_some() && !ready.contains(a))
        .map(|(a, _)| *a)
        .collect();
    for a in gone {
        let b = book(a, cx);
        b.identity = None;
        b.opened.clear();
        b.rules = None;
    }
    for a in ready {
        let waiting = all(cx).groups.iter().any(|g| match &g.stage {
            Stage::Waiting(ids) => ids.iter().any(|(x, _)| *x == a),
            Stage::Checking(accts) => accts.contains(&a),
            Stage::Asking => false,
        });
        let b = book(a, cx);
        if b.busy || b.unsupported || !due(now, b.last, b.failed_at, waiting) {
            continue;
        }
        read(data, a, cx);
    }
}

/// What one read brings back.
struct Read {
    identity: Option<Result<KeyPair, SyncError>>,
    rules: Result<RuleList, SyncError>,
    requests: Result<Vec<Request>, SyncError>,
}

fn read(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let Some(vault) = data.read(cx).account_vault(a).map(|v| v.duplicate()) else {
        return;
    };
    let b = book(a, cx);
    let need_identity = b.identity.is_none();
    let after = b.inbox.after();
    let rx = account_call(data, a, cx, move |client, shared| async move {
        let identity = if need_identity {
            Some(sa::ensure_identity(&client, &shared, &vault).await)
        } else {
            None
        };
        let rules = sa::rules(&client, &shared).await;
        let requests = match &rules {
            Err(e) if sa::not_supported(e) => Ok(Vec::new()),
            _ => sa::read_requests(&client, &shared, after).await,
        };
        Read {
            identity,
            rules,
            requests,
        }
    });
    let Some(rx) = rx else { return };
    book(a, cx).busy = true;
    let data = data.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let r = rx.recv().await;
        cx.update(|cx| {
            let now = now_ms();
            let b = book(a, cx);
            b.busy = false;
            b.last = now;
            let Ok(r) = r else {
                b.failed_at = Some(now);
                return;
            };
            match r.rules {
                Err(e) if sa::not_supported(&e) => {
                    b.unsupported = true;
                    b.rules = None;
                }
                Err(_) => b.failed_at = Some(now),
                Ok(rules) => {
                    b.failed_at = None;
                    let changed = b.last_rules.as_ref() != Some(&rules);
                    b.last_rules = Some(rules.clone());
                    b.rules = Some(rules);
                    if changed {
                        save(a, cx);
                    }
                }
            }
            let b = book(a, cx);
            if let Some(Ok(pair)) = r.identity {
                b.identity = Some(Arc::new(pair));
            }
            if let Ok(new) = r.requests {
                took(&data, a, new, cx);
            }
            settle_groups(&data, cx);
            send_held(&data, a, cx);
            bump(cx);
        });
    })
    .detach();
}

/// Takes newly read requests into account `a`'s inbox: opens their
/// details, queues notifications.
fn took(data: &Entity<AppData>, a: AccountId, new: Vec<Request>, cx: &mut App) {
    let Some(user) = me(a, cx) else { return };
    let was_filled = book(a, cx).inbox.filled;
    let any = !new.is_empty();
    let fresh = book(a, cx).inbox.take(new, user.id);
    if any || !was_filled {
        save(a, cx);
    }
    open_all(data, a, cx);
    let server = {
        let d = data.read(cx);
        d.accounts()
            .iter()
            .find(|r| r.id == a)
            .map(|r| server_label(&r.url))
            .unwrap_or_default()
    };
    let mut texts = Vec::new();
    for r in &fresh.to_vote {
        let title = title_of(data, a, r, cx);
        texts.push((
            format!("{} asks: {title}", r.asked_email),
            format!("Approve or deny it in the Server tab \u{b7} {server}"),
        ));
    }
    for r in &fresh.mine {
        let title = title_of(data, a, r, cx);
        let head = match r.state {
            State::Approved => format!("Approved: {title}"),
            State::Denied => match verdict(&[Some(r)]) {
                Verdict::Stop(why) => format!("Not run: {title}, {why}"),
                _ => format!("Denied: {title}"),
            },
            State::Expired => format!("Expired: {title}"),
            _ => continue,
        };
        texts.push((head, format!("OpnTerm \u{b7} {server}")));
    }
    all(cx).fresh.extend(texts);
}

/// Opens the details of the requests not opened yet.
fn open_all(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let Some(vault) = data.read(cx).account_vault(a).map(|v| v.duplicate()) else {
        return;
    };
    let b = book(a, cx);
    let identity = b.identity.clone();
    let todo: Vec<Request> = b
        .inbox
        .requests
        .iter()
        .filter(|r| !b.opened.contains_key(&r.id))
        .cloned()
        .collect();
    for r in todo {
        let d = sa::open(&r, &vault, identity.as_deref()).ok();
        // Without an identity yet, try again once there is one.
        if d.is_none() && identity.is_none() && r.own.is_none() {
            continue;
        }
        book(a, cx).opened.insert(r.id, d);
    }
}

/// What a request runs, as this computer names it: its title, with this
/// computer's name for the host when it differs.
fn title_of(data: &Entity<AppData>, a: AccountId, r: &Request, cx: &mut App) -> String {
    let d = book(a, cx).opened.get(&r.id).cloned().flatten();
    match d {
        Some(d) => {
            let host = r
                .host
                .and_then(|h| host_name(data, a, HostId(h), cx))
                .unwrap_or(d.host_name.clone());
            if host.is_empty() {
                d.title
            } else {
                format!("{} on {host}", d.title)
            }
        }
        None => format!("{} ({})", r.kind.short(), r.rule_name),
    }
}

/// This computer's name for host `h` in account `a`'s workspaces.
pub fn host_name(data: &Entity<AppData>, a: AccountId, h: HostId, cx: &App) -> Option<String> {
    let d = data.read(cx);
    d.workspaces_of(a).iter().find_map(|ws| {
        d.snapshot(*ws)?
            .hosts
            .iter()
            .find(|x| x.id == h)
            .map(|x| x.name.clone())
    })
}

/// Where host `h` of workspace `ws` is, for the rules.
fn place(data: &Entity<AppData>, ws: WorkspaceId, h: HostId, cx: &App) -> HostPlace {
    let d = data.read(cx);
    let Some(snap) = d.snapshot(ws) else {
        return HostPlace {
            workspace: Some(ws),
            ..Default::default()
        };
    };
    let host = snap.hosts.iter().find(|x| x.id == h);
    HostPlace {
        tags: host
            .map(|x| x.settings.about.tags.clone())
            .unwrap_or_default(),
        folders: folder_chain(&snap.folders, host.and_then(|x| x.folder)),
        workspace: Some(ws),
    }
}

// ----- the gate -----

/// Runs `run` now when no rule holds any of `items`; else asks for
/// approval and runs it once every held host is approved (with the
/// approved requests' ids). Items of workspaces without a signed-in server
/// account are never held.
pub fn guard(
    data: &Entity<AppData>,
    items: Vec<Item>,
    cx: &mut App,
    run: impl FnOnce(&[Uuid], &mut App) -> bool + 'static,
) {
    let accounts: Vec<AccountId> = {
        let mut v: Vec<AccountId> = items
            .iter()
            .filter_map(|i| data.read(cx).account_of(i.workspace))
            .filter(|a| ServerSessions::live(*a, cx).is_some())
            .collect();
        v.sort_by_key(|a| a.0);
        v.dedup();
        v
    };
    // Rules not read yet (just unlocked): read them first.
    let unknown: Vec<AccountId> = accounts
        .iter()
        .copied()
        .filter(|a| {
            let b = book(*a, cx);
            b.rules.is_none() && !b.unsupported && b.failed_at.is_none()
        })
        .collect();
    let title = items.first().map(|i| i.title.clone()).unwrap_or_default();
    let id = {
        let s = all(cx);
        s.next_group += 1;
        s.next_group
    };
    let group = Group {
        id,
        title,
        items,
        stage: Stage::Checking(unknown.clone()),
        run: Some(Box::new(run)),
    };
    all(cx).groups.push(group);
    if unknown.is_empty() {
        check(data, id, cx);
    } else {
        for a in unknown {
            let b = book(a, cx);
            if !b.busy {
                b.last = 0;
                read(data, a, cx);
            }
        }
    }
}

/// Takes group `id` out (to run or drop it).
fn take_group(id: u64, cx: &mut App) -> Option<Group> {
    let s = all(cx);
    let i = s.groups.iter().position(|g| g.id == id)?;
    Some(s.groups.remove(i))
}

/// The answers to a group's requests, as they come.
type Asked = Vec<(AccountId, Result<Request, SyncError>)>;

/// The rules are known: runs the group, or asks for what is held.
fn check(data: &Entity<AppData>, id: u64, cx: &mut App) {
    let Some(mut group) = take_group(id, cx) else {
        return;
    };
    // (item index, account, rule)
    let mut held: Vec<(usize, AccountId, Rule)> = Vec::new();
    for (i, item) in group.items.iter().enumerate() {
        let Some(a) = data.read(cx).account_of(item.workspace) else {
            continue;
        };
        let Some(user) = me(a, cx) else { continue };
        let b = book(a, cx);
        let Some(rules) =
            rules_in_force(b.rules.as_ref(), b.last_rules.as_ref(), b.unsupported).cloned()
        else {
            continue;
        };
        let p = place(data, item.workspace, item.host, cx);
        let found = held_items(
            &rules.rules,
            user.id,
            &[(item.kind, item.again.clone(), item.host, p)],
        );
        if let Some((_, r)) = found.first() {
            held.push((i, a, (*r).clone()));
        }
    }
    if held.is_empty() {
        // Deferred: the caller (a window or a view) is usually being
        // updated right now.
        if let Some(run) = group.run.take() {
            cx.defer(move |cx| {
                run(&[], cx);
            });
        }
        return;
    }
    group.stage = Stage::Asking;
    let title = group.title.clone();
    let wanted = held.len();
    let results: Rc<std::cell::RefCell<Asked>> = Rc::default();
    let mut started = 0;
    for (i, a, rule) in held {
        let item = group.items[i].clone();
        let Some(vault) = data.read(cx).account_vault(a).map(|v| v.duplicate()) else {
            continue;
        };
        let details = Details {
            kind: item.kind,
            host: Some(item.host),
            host_name: host_name(data, a, item.host, cx).unwrap_or_default(),
            title: item.title.clone(),
            detail: item.detail.clone(),
            text: item.text.clone(),
            again: item.again.clone(),
            device: crate::run_books::device_name(),
            workspace: Some(item.workspace),
        };
        let is_risky = risky(item.kind, item.again.as_ref());
        let host = item.host;
        let kind = item.kind;
        let pins = book(a, cx).pins.clone();
        let rx = account_call(data, a, cx, move |client, shared| async move {
            sa::ask(
                &client,
                &shared,
                &vault,
                &pins,
                Ask {
                    rule: &rule,
                    kind,
                    risky: is_risky,
                    host: Some(host),
                    details: &details,
                },
            )
            .await
        });
        let Some(rx) = rx else { continue };
        started += 1;
        let results = results.clone();
        let data = data.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            cx.update(|cx| {
                // Keys seen for the first time are pinned from now on.
                let r = r.map(|asked| {
                    if !asked.new_pins.is_empty() {
                        book(a, cx).pins.add_new(asked.new_pins);
                        save(a, cx);
                    }
                    asked.request
                });
                results.borrow_mut().push((a, r));
                if results.borrow().len() == wanted {
                    let done = std::mem::take(&mut *results.borrow_mut());
                    asked(&data, id, done, cx);
                }
            });
        })
        .detach();
    }
    if started < wanted {
        // An account could not be reached: nothing is asked or run.
        toast(
            format!("{title}: could not ask for approval (is the server reachable?)"),
            None,
            cx,
        );
        if started == 0 {
            return;
        }
    }
    all(cx).groups.push(group);
}

/// Every request of group `id` was sent (or failed).
fn asked(
    data: &Entity<AppData>,
    id: u64,
    results: Vec<(AccountId, Result<Request, SyncError>)>,
    cx: &mut App,
) {
    let Some(mut group) = take_group(id, cx) else {
        // Cancelled meanwhile: take back what was asked.
        for (a, r) in results {
            if let Ok(r) = r {
                cancel_request(data, a, r.id, cx);
            }
        }
        return;
    };
    let failed = results.iter().find_map(|(_, r)| r.as_ref().err().cloned());
    if let Some(e) = failed {
        for (a, r) in &results {
            if let Ok(r) = r {
                cancel_request(data, *a, r.id, cx);
            }
        }
        toast(format!("{}: {}", group.title, e.user_message()), None, cx);
        bump(cx);
        return;
    }
    let mut ids = Vec::new();
    for (a, r) in results {
        let Ok(r) = r else { continue };
        ids.push((a, r.id));
        if let Some(user) = me(a, cx) {
            let _ = book(a, cx).inbox.take(vec![r], user.id);
            save(a, cx);
        }
        open_all(data, a, cx);
    }
    group.stage = Stage::Waiting(ids);
    let title = group.title.clone();
    all(cx).groups.push(group);
    let data2 = data.clone();
    let cancel: crate::server_close::Action =
        Rc::new(move |cx: &mut App| cancel_group(&data2, id, cx));
    toast(
        format!("Waiting for approval: {title}"),
        Some(("Cancel", cancel)),
        cx,
    );
    bump(cx);
}

fn cancel_request(data: &Entity<AppData>, a: AccountId, id: Uuid, cx: &mut App) {
    let rx = account_call(data, a, cx, move |client, shared| async move {
        sa::cancel(&client, &shared, id).await
    });
    let Some(rx) = rx else { return };
    let data = data.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let r = rx.recv().await;
        cx.update(|cx| {
            if let (Ok(Ok(r)), Some(user)) = (r, me(a, cx)) {
                let _ = book(a, cx).inbox.take(vec![r], user.id);
                save(a, cx);
                let _ = &data;
                bump(cx);
            }
        });
    })
    .detach();
}

/// Cancels a held action of this computer (Cancel on "Waiting for
/// approval").
pub fn cancel_group(data: &Entity<AppData>, id: u64, cx: &mut App) {
    let Some(group) = take_group(id, cx) else {
        return;
    };
    if let Stage::Waiting(ids) = group.stage {
        for (a, r) in ids {
            cancel_request(data, a, r, cx);
        }
    }
    toast(format!("Cancelled: {}", group.title), None, cx);
    bump(cx);
}

/// Cancels one of this person's own requests (the Approvals view).
pub fn cancel_mine(data: &Entity<AppData>, a: AccountId, id: Uuid, cx: &mut App) {
    let group = all(cx)
        .groups
        .iter()
        .find(|g| matches!(&g.stage, Stage::Waiting(ids) if ids.iter().any(|(_, r)| *r == id)))
        .map(|g| g.id);
    match group {
        Some(g) => cancel_group(data, g, cx),
        None => cancel_request(data, a, id, cx),
    }
}

/// Runs the groups whose requests are all approved, drops those one of
/// whose requests ended without approval, checks those whose rules are
/// now known.
fn settle_groups(data: &Entity<AppData>, cx: &mut App) {
    let ids: Vec<u64> = all(cx).groups.iter().map(|g| g.id).collect();
    for id in ids {
        let Some(g) = all(cx).groups.iter().find(|g| g.id == id) else {
            continue;
        };
        match &g.stage {
            Stage::Checking(accts) => {
                let accts = accts.clone();
                let known = accts.iter().all(|a| {
                    let b = book(*a, cx);
                    b.rules.is_some() || b.unsupported || b.failed_at.is_some()
                });
                if known {
                    check(data, id, cx);
                }
            }
            Stage::Asking => {}
            Stage::Waiting(reqs) => {
                let reqs = reqs.clone();
                let found: Vec<Option<Request>> = reqs
                    .iter()
                    .map(|(a, r)| book(*a, cx).inbox.get(*r).cloned())
                    .collect();
                let refs: Vec<Option<&Request>> = found.iter().map(|r| r.as_ref()).collect();
                match verdict(&refs) {
                    Verdict::Wait => {}
                    Verdict::Run => {
                        let Some(mut g) = take_group(id, cx) else {
                            continue;
                        };
                        let ids: Vec<Uuid> = reqs.iter().map(|(_, r)| *r).collect();
                        toast(format!("Approved: {}", g.title), None, cx);
                        if let Some(run) = g.run.take() {
                            let data = data.clone();
                            cx.defer(move |cx| {
                                if run(&ids, cx) {
                                    for (a, r) in reqs {
                                        report_done(&data, a, r, cx);
                                    }
                                }
                            });
                        }
                    }
                    Verdict::Stop(why) => {
                        let Some(g) = take_group(id, cx) else {
                            continue;
                        };
                        for ((a, r), req) in reqs.iter().zip(&found) {
                            if req.as_ref().is_some_and(|q| !q.state.over()) {
                                cancel_request(data, *a, *r, cx);
                            }
                        }
                        toast(format!("Not run: {}, {why}", g.title), None, cx);
                    }
                }
            }
        }
    }
}

/// Says the approved requests `ids` of workspace `ws`'s account ran (for
/// an action reported later than [`guard`]'s run, such as a terminal once
/// it connected). A request the server already took stays as it is.
pub fn ran(data: &Entity<AppData>, ws: WorkspaceId, ids: &[Uuid], cx: &mut App) {
    let Some(a) = data.read(cx).account_of(ws) else {
        return;
    };
    for id in ids {
        report_done(data, a, *id, cx);
    }
}

fn report_done(data: &Entity<AppData>, a: AccountId, id: Uuid, cx: &mut App) {
    let rx = account_call(data, a, cx, move |client, shared| async move {
        sa::done(&client, &shared, id, true).await
    });
    let Some(rx) = rx else { return };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let r = rx.recv().await;
        cx.update(|cx| {
            if let (Ok(Ok(r)), Some(user)) = (r, me(a, cx)) {
                let _ = book(a, cx).inbox.take(vec![r], user.id);
                save(a, cx);
                bump(cx);
            }
        });
    })
    .detach();
}

// ----- kept hosts -----

/// Sends the rules that hold each kept host of account `a` when they
/// changed (or every little while, for a host kept from another device).
fn send_held(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let Some(user) = me(a, cx) else { return };
    let Some(rules) = book(a, cx).rules.clone() else {
        return;
    };
    let mut want: HashMap<HostId, Vec<Uuid>> = HashMap::new();
    let workspaces = data.read(cx).workspaces_of(a);
    for ws in workspaces {
        let hosts: Vec<HostId> = data
            .read(cx)
            .snapshot(ws)
            .map(|s| s.hosts.iter().map(|h| h.id).collect())
            .unwrap_or_default();
        for h in hosts {
            let p = place(data, ws, h, cx);
            want.insert(h, held_by(&rules.rules, user.id, &p));
        }
    }
    let mut sig_parts: Vec<String> = want.iter().map(|(h, r)| format!("{}:{r:?}", h.0)).collect();
    sig_parts.sort();
    let sig = sig_parts.join(";");
    let now = now_ms();
    let b = book(a, cx);
    if b.held_busy
        || (b.held_sig.as_deref() == Some(sig.as_str()) && now - b.held_at < HELD_EVERY_MS)
    {
        return;
    }
    let sent = b.held_sent.clone();
    let rx = account_call(data, a, cx, move |client, shared| async move {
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
    });
    let Some(rx) = rx else { return };
    let b = book(a, cx);
    b.held_busy = true;
    cx.spawn(async move |cx: &mut AsyncApp| {
        let r = rx.recv().await;
        cx.update(|cx| {
            let b = book(a, cx);
            b.held_busy = false;
            b.held_at = now_ms();
            if let Ok(Ok(out)) = r {
                for (h, rules) in out {
                    b.held_sent.insert(h, rules);
                }
                b.held_sig = Some(sig);
            }
        });
    })
    .detach();
}

// ----- for the views -----

/// The notifications to show now (each once).
pub fn take_fresh(cx: &mut App) -> Vec<(String, String)> {
    if cx
        .try_global::<Approvals>()
        .is_some_and(|n| !n.fresh.is_empty())
    {
        std::mem::take(&mut all(cx).fresh)
    } else {
        Vec::new()
    }
}

/// How many requests wait for this person's vote, on every account.
pub fn waiting_count(cx: &App) -> usize {
    cx.try_global::<Approvals>().map_or(0, |s| {
        s.books
            .values()
            .filter(|b| !b.unsupported)
            .map(|b| b.inbox.waiting())
            .sum()
    })
}

/// Whether account `a`'s server has approvals (as far as is known).
pub fn supported(a: AccountId, cx: &App) -> bool {
    cx.try_global::<Approvals>()
        .and_then(|s| s.books.get(&a))
        .is_none_or(|b| !b.unsupported)
}

/// Account `a`'s rules, when read.
pub fn rules(a: AccountId, cx: &App) -> Option<RuleList> {
    cx.try_global::<Approvals>()?.books.get(&a)?.rules.clone()
}

/// Account `a`'s requests (newest asked first), each with its details as
/// opened here (`None`: they do not open on this device).
pub fn requests(a: AccountId, cx: &App) -> Vec<(Request, Option<Details>)> {
    let Some(b) = cx.try_global::<Approvals>().and_then(|s| s.books.get(&a)) else {
        return Vec::new();
    };
    b.inbox
        .requests
        .iter()
        .map(|r| (r.clone(), b.opened.get(&r.id).cloned().flatten()))
        .collect()
}

/// Every account's requests as Run history rows.
pub fn entries(cx: &App) -> Vec<RunEntry> {
    let Some(s) = cx.try_global::<Approvals>() else {
        return Vec::new();
    };
    s.books
        .values()
        .flat_map(|b| {
            b.inbox.requests.iter().map(|r| {
                let d = b.opened.get(&r.id).cloned().flatten();
                opnterm_core::approvals::request_entry(r, d.as_ref())
            })
        })
        .collect()
}

/// Reads account `a` again now (after a vote or a rule change).
pub fn refresh(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let b = book(a, cx);
    if b.busy {
        return;
    }
    b.last = 0;
    b.failed_at = None;
    read(data, a, cx);
}

/// Takes a request the server sent back after a vote (shows at once).
pub fn took_one(data: &Entity<AppData>, a: AccountId, r: Request, cx: &mut App) {
    if let Some(user) = me(a, cx) {
        let _ = book(a, cx).inbox.take(vec![r], user.id);
        save(a, cx);
        open_all(data, a, cx);
        settle_groups(data, cx);
        bump(cx);
    }
}

/// Replaces account `a`'s rules after a change (shows at once; the next
/// read brings the server's order).
pub fn set_rules(a: AccountId, rules: RuleList, cx: &mut App) {
    book(a, cx).rules = Some(rules);
    book(a, cx).held_sig = None;
    bump(cx);
}

// --- Keys (approvers' fingerprints) ---

/// The rules whose approvers matter to `me`: those that apply to me (a
/// personal rule of mine, or a server rule for everyone or naming me).
pub fn rules_for_me(rules: &[Rule], me: Uuid) -> Vec<Uuid> {
    rules
        .iter()
        .filter(|r| match r.owner {
            Some(owner) => owner == me,
            None => r.applies_to.is_empty() || r.applies_to.contains(&me),
        })
        .map(|r| r.id)
        .collect()
}

/// The approvers of several rules, once each, without `me`, by email.
pub fn key_people(lists: Vec<Vec<Person>>, me: Uuid) -> Vec<Person> {
    let mut out: Vec<Person> = Vec::new();
    for p in lists.into_iter().flatten() {
        if p.id != me && !out.iter().any(|o| o.id == p.id) {
            out.push(p);
        }
    }
    out.sort_by(|a, b| a.email.cmp(&b.email));
    out
}

/// This account's own key's fingerprint, once its identity is open.
pub fn my_fingerprint(a: AccountId, cx: &App) -> Option<String> {
    let b = cx.try_global::<Approvals>()?.books.get(&a)?;
    b.identity.as_deref().map(sa::my_fingerprint)
}

/// The Keys list of account `a`: the approvers read by [`load_keys`],
/// compared with the keys pinned here.
pub fn keys(a: AccountId, cx: &App) -> Vec<PersonKey> {
    let Some(b) = cx.try_global::<Approvals>().and_then(|s| s.books.get(&a)) else {
        return Vec::new();
    };
    b.pins.view(&b.keys)
}

/// Reads the approvers of the rules that apply to this person, for Keys.
pub fn load_keys(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let Some(user) = me(a, cx) else { return };
    let Some(rules) = book(a, cx).rules.clone().or(book(a, cx).last_rules.clone()) else {
        return;
    };
    let ids = rules_for_me(&rules.rules, user.id);
    let b = book(a, cx);
    if b.keys_busy {
        return;
    }
    b.keys_busy = true;
    let rx = account_call(data, a, cx, move |client, shared| async move {
        let mut lists = Vec::new();
        for id in ids {
            match sa::approvers(&client, &shared, id).await {
                Ok(p) => lists.push(p.people),
                Err(e) if e.code() == Some(ErrorCode::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        Ok::<_, SyncError>(lists)
    });
    let Some(rx) = rx else {
        book(a, cx).keys_busy = false;
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let r = rx.recv().await;
        cx.update(|cx| {
            let b = book(a, cx);
            b.keys_busy = false;
            if let Ok(Ok(lists)) = r {
                b.keys = key_people(lists, user.id);
            }
            bump(cx);
        });
    })
    .detach();
}

/// Pins `key` for person `id` after the person compared it.
pub fn trust_key(a: AccountId, id: Uuid, email: &str, key: &[u8; 32], cx: &mut App) {
    book(a, cx).pins.trust(id, email, key);
    save(a, cx);
    bump(cx);
}

/// Marks person `id`'s pinned key as compared, or not.
pub fn set_key_checked(a: AccountId, id: Uuid, checked: bool, cx: &mut App) {
    book(a, cx).pins.set_checked(id, checked);
    save(a, cx);
    bump(cx);
}

/// Whether a request's failure is the server asking for approval first.
pub fn approval_needed(e: &SyncError) -> bool {
    e.code() == Some(ErrorCode::ApprovalNeeded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::B64;
    use opnterm_proto::approvals::{Approvers, DEFAULT_WAIT, Scope, Vote};

    fn req(state: State) -> Request {
        Request {
            id: Uuid::new_v4(),
            rule: Uuid::nil(),
            rule_name: "Prod".into(),
            asked_by: Uuid::nil(),
            asked_email: "a@x".into(),
            asked_from: "Laptop".into(),
            from_here: true,
            asked_at: 1,
            expires_at: 2,
            kind: ActionKind::Service,
            risky: true,
            host: None,
            sealed: B64(vec![]),
            own: None,
            boxed: None,
            votes: vec![],
            count: 1,
            state,
            updated: 1,
            can_vote: false,
            by_server: false,
        }
    }

    #[test]
    fn a_held_action_runs_once_every_request_is_approved() {
        let a = req(State::Approved);
        let w = req(State::Waiting);
        assert_eq!(verdict(&[Some(&a), Some(&w)]), Verdict::Wait);
        assert_eq!(verdict(&[Some(&a), None]), Verdict::Wait, "not listed yet");
        assert_eq!(verdict(&[Some(&a), Some(&a)]), Verdict::Run);
        assert_eq!(verdict(&[]), Verdict::Wait);
    }

    #[test]
    fn one_denial_stops_it_and_says_why() {
        let a = req(State::Approved);
        let mut d = req(State::Denied);
        d.votes.push(Vote {
            by: Uuid::nil(),
            email: "boss@x".into(),
            from: "Phone".into(),
            yes: false,
            reason: Some("not during business hours".into()),
            at: 3,
        });
        assert_eq!(
            verdict(&[Some(&a), Some(&d)]),
            Verdict::Stop("denied by boss@x: not during business hours".into())
        );
        assert_eq!(
            verdict(&[Some(&req(State::Expired))]),
            Verdict::Stop("not approved in time".into())
        );
        assert_eq!(
            verdict(&[Some(&req(State::Done))]),
            Verdict::Stop("already used".into()),
            "an approval is used once"
        );
    }

    #[test]
    fn only_held_hosts_are_asked_for() {
        let me = Uuid::new_v4();
        let rule = Rule {
            id: Uuid::new_v4(),
            name: "Prod".into(),
            on: true,
            order: 0,
            owner: None,
            kinds: vec![ActionKind::Snippet],
            risky_only: false,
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
        };
        let at = |tags: &[&str]| HostPlace {
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Default::default()
        };
        let items = vec![
            (
                ActionKind::Snippet,
                None,
                HostId(Uuid::new_v4()),
                at(&["dev"]),
            ),
            (
                ActionKind::Snippet,
                None,
                HostId(Uuid::new_v4()),
                at(&["prod"]),
            ),
            (
                ActionKind::Terminal,
                None,
                HostId(Uuid::new_v4()),
                at(&["prod"]),
            ),
        ];
        let rules = [rule];
        let held = held_items(&rules, me, &items);
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].0, 1);
        assert!(
            held_items(&[], me, &items).is_empty(),
            "no rules: never held"
        );
    }

    #[test]
    fn reads_are_quicker_while_something_waits() {
        assert!(due(EVERY_MS, 0, None, false));
        assert!(!due(WAITING_EVERY_MS, 0, None, false));
        assert!(due(WAITING_EVERY_MS, 0, None, true));
        assert!(!due(100, 0, Some(90), true));
    }

    #[test]
    fn known_rules_hold_even_when_the_server_cannot_be_read() {
        let fresh = RuleList {
            rules: vec![],
            admin: true,
        };
        let last = RuleList {
            rules: vec![],
            admin: false,
        };
        // A read worked: the fresh rules.
        assert_eq!(
            rules_in_force(Some(&fresh), Some(&last), false),
            Some(&fresh)
        );
        // It failed (unreachable): the last rules ever read, so a held
        // action still asks (and does not run if asking fails).
        assert_eq!(rules_in_force(None, Some(&last), false), Some(&last));
        // Never read (a new install), or a server without approvals: none.
        assert_eq!(rules_in_force(None, None, false), None);
        assert_eq!(rules_in_force(Some(&fresh), Some(&last), true), None);
    }

    #[test]
    fn the_last_rules_are_saved_and_old_files_still_load() {
        let mut i = ApprovalsInbox::default();
        let _ = i.take(vec![req(State::Waiting)], Uuid::nil());
        // A file from before the rules were kept: the inbox alone.
        let old = serde_json::to_string(&i).unwrap();
        let s = saved_from_text(Some(&old));
        assert_eq!(s.inbox, i);
        assert_eq!(s.rules, None);
        let saved = Saved {
            inbox: i.clone(),
            rules: Some(RuleList::default()),
            pins: KeyPins::default(),
        };
        let text = saved_text(&saved).unwrap();
        assert_eq!(saved_from_text(Some(&text)), saved);
    }

    #[test]
    fn a_saved_inbox_reads_back() {
        let mut i = ApprovalsInbox::default();
        let _ = i.take(vec![req(State::Waiting)], Uuid::nil());
        let text = serde_json::to_string(&i).unwrap();
        assert_eq!(inbox_from_text(Some(&text)), i);
        assert_eq!(inbox_from_text(Some("{x")), ApprovalsInbox::default());
    }

    #[test]
    fn keys_come_from_the_rules_that_apply_to_me_once_each() {
        let me = Uuid::new_v4();
        let other = Uuid::new_v4();
        let rule = |owner: Option<Uuid>, applies_to: Vec<Uuid>| Rule {
            id: Uuid::new_v4(),
            name: "r".into(),
            on: true,
            order: 0,
            owner,
            kinds: vec![ActionKind::Snippet],
            risky_only: false,
            scope: opnterm_proto::approvals::Scope::All,
            applies_to,
            approvers: Default::default(),
            count: 1,
            self_ok: false,
            other_device: false,
            wait_secs: 3600,
        };
        let everyone = rule(None, vec![]);
        let named = rule(None, vec![me]);
        let not_me = rule(None, vec![other]);
        let mine = rule(Some(me), vec![]);
        let theirs = rule(Some(other), vec![]);
        let ids = rules_for_me(
            &[
                everyone.clone(),
                named.clone(),
                not_me,
                mine.clone(),
                theirs,
            ],
            me,
        );
        assert_eq!(ids, vec![everyone.id, named.id, mine.id]);

        let p = |id: Uuid, email: &str| Person {
            id,
            email: email.into(),
            admin: false,
            public_key: None,
        };
        let bob = Uuid::new_v4();
        let people = key_people(
            vec![
                vec![p(bob, "bob@x"), p(me, "me@x")],
                vec![p(other, "ann@x"), p(bob, "bob@x")],
            ],
            me,
        );
        let emails: Vec<&str> = people.iter().map(|p| p.email.as_str()).collect();
        assert_eq!(emails, vec!["ann@x", "bob@x"]);
    }

    #[test]
    fn pinned_keys_are_saved_and_old_files_still_load() {
        let mut pins = KeyPins::default();
        pins.trust(Uuid::new_v4(), "ann@x", &[7; 32]);
        let saved = Saved {
            inbox: ApprovalsInbox::default(),
            rules: None,
            pins: pins.clone(),
        };
        let back = saved_from_text(Some(&saved_text(&saved).unwrap()));
        assert_eq!(back.pins, pins);
        // A file from before pins: none.
        let old = serde_json::to_string(&ApprovalsInbox::default()).unwrap();
        assert!(saved_from_text(Some(&old)).pins.pins.is_empty());
    }
}
