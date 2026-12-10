// SPDX-License-Identifier: GPL-3.0-or-later
//! Approvals (#110) on the web page: the account's rules and requests, and
//! the gate the page's actions go through.
//!
//! - The rules and requests are read after unlocking, after each sync,
//!   every minute while the vault is open, and every few seconds while an
//!   action of this page waits for approval. The account's identity is
//!   made or opened once per unlock and kept in this page's memory only.
//!   A server that predates approvals answers 404: then nothing is held
//!   and nothing shows until the page reloads.
//! - The requests and the last rules read are kept in this browser, sealed
//!   with the account key: a page reloaded while the server is out of
//!   reach still holds what those rules hold.
//! - [`gate`] is awaited before an action runs. When a rule holds it for
//!   one of its hosts, a request is sent for each held host, the page says
//!   "Waiting for approval" (with Cancel), and it goes ahead once every
//!   request is approved. Denied, expired or cancelled: it says why and
//!   nothing runs.
//! - The rules hold OpnTerm's own apps back from running an action by
//!   mistake; they cannot stop someone with another SSH client.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::approvals::{
    Saved, Verdict, held, held_signature, place, rules_in_force, verdict,
};
use opnterm_web_core::browser;
use opnterm_web_core::core::approvals::{Details, held_by, request_entry, risky};
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::core::run_history::{Again, RunEntry};
use opnterm_web_core::proto::approvals::Person;
use opnterm_web_core::proto::approvals::{ActionKind, Request, Rule, RuleList};
use opnterm_web_core::sync::SharedSession;
use opnterm_web_core::sync::approvals::{self as sa, ApprovalsInbox, Ask, KeyPins};
use opnterm_web_core::vault::UnlockedVault;
use opnterm_web_core::vault::admin_recovery::KeyPair;
use uuid::Uuid;

use crate::app::{Ctx, Screen, client};

/// How often the account is read while an action here waits.
const WAITING_EVERY_MS: u32 = 5_000;
/// How often the kept hosts' rules are sent again even if nothing changed
/// here (a host kept from another device).
const HELD_EVERY_MS: i64 = 10 * 60_000;
/// The id the saved copy is sealed under.
const SAVED_ID: Uuid = Uuid::from_u128(0x6f70_6e74_6572_6d2d_6170_7072_0000_0001);

fn saved_key(user: Uuid) -> String {
    format!("approvals:{user}")
}

#[derive(Default)]
struct State {
    /// The account the copy is of.
    user: Option<Uuid>,
    /// The saved copy has been read in.
    loaded: bool,
    busy: bool,
    unsupported: bool,
    /// The last read of the rules failed.
    failed: bool,
    identity: Option<Rc<KeyPair>>,
    /// The last rules ever read (saved with the requests).
    last_rules: Option<RuleList>,
    held_sent: HashMap<HostId, Vec<Uuid>>,
    held_sig: Option<String>,
    held_at: i64,
    held_busy: bool,
    next_wait: u64,
    cancelled: HashSet<u64>,
}

/// An action of this page waiting for approval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Waiting {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) requests: Vec<Uuid>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static INBOX: ArcRwSignal<ApprovalsInbox> = ArcRwSignal::new(ApprovalsInbox::default());
    /// The rules as read this session (`None` until a read worked).
    static RULES: ArcRwSignal<Option<RuleList>> = ArcRwSignal::new(None);
    /// Each request's details as opened here (`None`: they don't open).
    static OPENED: ArcRwSignal<HashMap<Uuid, Option<Details>>> = ArcRwSignal::new(HashMap::new());
    /// The server has approvals (it answered once).
    static SUPPORTED: ArcRwSignal<bool> = ArcRwSignal::new(false);
    static WAITS: ArcRwSignal<Vec<Waiting>> = ArcRwSignal::new(Vec::new());
    /// The approvers' keys this browser pinned (saved with the requests).
    static PINS: ArcRwSignal<KeyPins> = ArcRwSignal::new(KeyPins::default());
    /// This account's key's fingerprint, once the identity is open.
    static MINE: ArcRwSignal<Option<String>> = ArcRwSignal::new(None);
}

pub(crate) fn pins() -> ArcRwSignal<KeyPins> {
    PINS.with(Clone::clone)
}

pub(crate) fn my_fingerprint() -> ArcRwSignal<Option<String>> {
    MINE.with(Clone::clone)
}

pub(crate) fn inbox() -> ArcRwSignal<ApprovalsInbox> {
    INBOX.with(Clone::clone)
}

pub(crate) fn rules() -> ArcRwSignal<Option<RuleList>> {
    RULES.with(Clone::clone)
}

pub(crate) fn opened() -> ArcRwSignal<HashMap<Uuid, Option<Details>>> {
    OPENED.with(Clone::clone)
}

pub(crate) fn supported() -> ArcRwSignal<bool> {
    SUPPORTED.with(Clone::clone)
}

pub(crate) fn waits() -> ArcRwSignal<Vec<Waiting>> {
    WAITS.with(Clone::clone)
}

/// The signed-in account, vault open: its id, session and a handle to its
/// key. `None` while locked, signed out, or a sync has it.
fn account(ctx: Ctx) -> Option<(Uuid, SharedSession, UnlockedVault)> {
    ctx.account.with_value(|a| {
        a.as_ref()
            .filter(|a| !a.is_locked())
            .and_then(|a| a.vault_handle().map(|v| (a.user().id, a.shared(), v)))
    })
}

/// [`account`], waiting (up to 15 s) while a sync has it.
async fn account_soon(ctx: Ctx) -> Option<(Uuid, SharedSession, UnlockedVault)> {
    for _ in 0..150 {
        if let Some(a) = account(ctx) {
            return Some(a);
        }
        if ctx.screen.get_untracked() != Screen::Vault {
            return None;
        }
        browser::sleep_ms(100).await;
    }
    None
}

fn reset() {
    STATE.with(|s| *s.borrow_mut() = State::default());
    inbox().set(ApprovalsInbox::default());
    rules().set(None);
    opened().set(HashMap::new());
    supported().set(false);
    waits().set(Vec::new());
    pins().set(KeyPins::default());
    my_fingerprint().set(None);
}

/// Locking: the identity, the opened details and the fresh rules go (the
/// last known rules stay, to hold what they hold after unlocking).
pub(crate) fn locked() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.identity = None;
        s.loaded = false;
    });
    my_fingerprint().set(None);
    opened().set(HashMap::new());
    rules().set(None);
}

/// Signing out of `user` on this device: the copy goes.
pub(crate) async fn forget(user: Uuid) {
    browser::remove(&saved_key(user)).await;
    if STATE.with(|s| s.borrow().user == Some(user)) {
        reset();
    }
}

/// Saves the requests and the last rules, sealed (best effort).
fn save(vault: &UnlockedVault, user: Uuid) {
    let saved = Saved {
        inbox: inbox().get_untracked(),
        rules: STATE.with(|s| s.borrow().last_rules.clone()),
        pins: pins().get_untracked(),
    };
    let text = saved.seal(vault, SAVED_ID);
    leptos::task::spawn_local(async move {
        browser::save(&saved_key(user), &text).await;
    });
}

async fn load_saved(vault: &UnlockedVault, user: Uuid) -> Saved {
    match browser::load(&saved_key(user)).await {
        Some(text) => Saved::open(vault, SAVED_ID, &text),
        None => Saved::default(),
    }
}

/// Reads the rules and requests now, unless a read is running.
pub(crate) fn kick(ctx: Ctx) {
    leptos::task::spawn_local(read(ctx));
}

/// Reads them every minute while the vault is open, and every few seconds
/// while an action here waits.
pub(crate) fn start(ctx: Ctx) {
    set_interval(
        move || {
            if ctx.screen.get_untracked() == Screen::Vault {
                kick(ctx);
            }
        },
        Duration::from_secs(60),
    );
    set_interval(
        move || {
            if ctx.screen.get_untracked() == Screen::Vault
                && waits().with_untracked(|w| !w.is_empty())
            {
                kick(ctx);
            }
        },
        Duration::from_millis(u64::from(WAITING_EVERY_MS)),
    );
}

async fn read(ctx: Ctx) {
    let Some((user, shared, vault)) = account(ctx) else {
        return;
    };
    // Another account: start over.
    if STATE.with(|s| s.borrow().user.is_some_and(|u| u != user)) {
        reset();
    }
    let first = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.busy || s.unsupported {
            return None;
        }
        s.busy = true;
        s.user = Some(user);
        Some(!s.loaded)
    });
    let Some(first) = first else { return };
    if first {
        let saved = load_saved(&vault, user).await;
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.loaded = true;
            if s.last_rules.is_none() {
                s.last_rules = saved.rules;
            }
        });
        inbox().update(|i| {
            if !i.filled {
                *i = saved.inbox;
            }
        });
        // Keys pinned here this session (none before the first load) win.
        pins().update(|p| {
            let mut loaded = saved.pins;
            loaded.pins.extend(std::mem::take(&mut p.pins));
            *p = loaded;
        });
    }
    let need_identity = STATE.with(|s| s.borrow().identity.is_none());
    let after = inbox().with_untracked(ApprovalsInbox::after);
    let c = client();
    let identity = if need_identity {
        Some(sa::ensure_identity(&c, &shared, &vault).await)
    } else {
        None
    };
    let read_rules = sa::rules(&c, &shared).await;
    let requests = match &read_rules {
        Err(e) if sa::not_supported(e) => Ok(Vec::new()),
        _ => sa::read_requests(&c, &shared, after).await,
    };
    if STATE.with(|s| s.borrow().user != Some(user)) {
        return;
    }
    let mut fresh_rules = None;
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.busy = false;
        if let Some(Ok(pair)) = identity {
            my_fingerprint().set(Some(sa::my_fingerprint(&pair)));
            s.identity = Some(Rc::new(pair));
        }
        match read_rules {
            Err(e) if sa::not_supported(&e) => {
                s.unsupported = true;
                false
            }
            Err(_) => {
                s.failed = true;
                false
            }
            Ok(r) => {
                s.failed = false;
                let changed = s.last_rules.as_ref() != Some(&r);
                s.last_rules = Some(r.clone());
                fresh_rules = Some(r);
                changed
            }
        }
    });
    if STATE.with(|s| s.borrow().unsupported) {
        supported().set(false);
        rules().set(None);
        return;
    }
    if let Some(r) = fresh_rules.clone() {
        supported().set(true);
        rules().set(Some(r));
    }
    let any = matches!(&requests, Ok(v) if !v.is_empty());
    if let Ok(new) = requests {
        took(ctx, user, &vault, new);
    }
    open_all(&vault);
    if changed || any || first {
        save(&vault, user);
    }
    if let Some(r) = fresh_rules {
        send_held(ctx, user, shared, r).await;
    }
}

/// Takes newly read requests into the copy, and says what is new.
fn took(ctx: Ctx, user: Uuid, vault: &UnlockedVault, new: Vec<Request>) {
    let mut fresh = sa::Fresh::default();
    inbox().update(|i| fresh = i.take(new, user));
    // Opened first, so the notes name what they are about.
    open_all(vault);
    let ours: Vec<Uuid> =
        waits().with_untracked(|w| w.iter().flat_map(|w| w.requests.iter().copied()).collect());
    for r in fresh.to_vote {
        let title = title_of(ctx, &r);
        let show: Rc<dyn Fn()> = Rc::new(move || crate::server_page::open(ctx));
        crate::toast::show(
            format!("{} asks: {title}", r.asked_email),
            Some(("Show", show)),
        );
    }
    for r in fresh.mine {
        // The gate says how its own requests ended.
        if ours.contains(&r.id) {
            continue;
        }
        let title = title_of(ctx, &r);
        let text = match verdict(&[Some(&r)]) {
            Verdict::Run => format!("Approved: {title}"),
            Verdict::Stop(why) => format!("Not run: {title}, {why}"),
            Verdict::Wait => continue,
        };
        crate::toast::show(text, None);
    }
}

/// Opens the details of the requests not opened yet.
fn open_all(vault: &UnlockedVault) {
    let identity = STATE.with(|s| s.borrow().identity.clone());
    let todo: Vec<Request> = inbox().with_untracked(|i| {
        opened().with_untracked(|o| {
            i.requests
                .iter()
                .filter(|r| !o.contains_key(&r.id))
                .cloned()
                .collect()
        })
    });
    if todo.is_empty() {
        return;
    }
    opened().update(|o| {
        for r in todo {
            let d = sa::open(&r, vault, identity.as_deref()).ok();
            // Without an identity yet, try again once there is one.
            if d.is_none() && identity.is_none() && r.own.is_none() {
                continue;
            }
            o.insert(r.id, d);
        }
    });
}

/// The vault's own name for host `h`.
pub(crate) fn host_name(ctx: Ctx, h: Uuid) -> Option<String> {
    let id = HostId(h);
    ctx.current_view().and_then(|v| {
        v.workspaces
            .iter()
            .find_map(|w| w.host(id).map(|h| h.name.clone()))
    })
}

/// "Restart nginx on db-1", or what the server knows when the details
/// don't open here.
pub(crate) fn title_of(ctx: Ctx, r: &Request) -> String {
    let d = opened().with_untracked(|o| o.get(&r.id).cloned().flatten());
    match d {
        Some(d) => {
            let host = r
                .host
                .and_then(|h| host_name(ctx, h))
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

// ----- the gate -----

/// One host's part of an action, for [`gate`].
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub(crate) workspace: WorkspaceId,
    pub(crate) host: HostId,
    pub(crate) kind: ActionKind,
    /// "Restart nginx", "Run snippet Backup", "Open a terminal".
    pub(crate) title: String,
    pub(crate) detail: String,
    /// A snippet's or script's full text.
    pub(crate) text: Option<String>,
    pub(crate) again: Option<Again>,
}

impl Item {
    pub(crate) fn new(workspace: WorkspaceId, host: HostId, kind: ActionKind, title: &str) -> Item {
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

    pub(crate) fn detail(mut self, d: &str) -> Item {
        self.detail = d.to_string();
        self
    }

    pub(crate) fn text(mut self, t: &str) -> Item {
        self.text = Some(t.to_string());
        self
    }

    pub(crate) fn again(mut self, a: Again) -> Item {
        self.again = Some(a);
        self
    }
}

/// Waits until no read is running (up to 15 s).
async fn read_settled() {
    for _ in 0..150 {
        if !STATE.with(|s| s.borrow().busy) {
            return;
        }
        browser::sleep_ms(100).await;
    }
}

/// Whether `items` may run now: `Ok` with the approved requests' ids (none
/// when no rule holds them), after waiting for approval when one does;
/// `Err` with why not (to show).
pub(crate) async fn gate(ctx: Ctx, items: Vec<Item>) -> Result<Vec<Uuid>, String> {
    let title = items.first().map(|i| i.title.clone()).unwrap_or_default();
    let Some((user, shared, vault)) = account_soon(ctx).await else {
        return Err(format!(
            "{title}: the vault is busy. Try again in a moment."
        ));
    };
    // Rules not read yet this session (just unlocked): read them first.
    let unknown = STATE.with(|s| {
        let s = s.borrow();
        !s.unsupported && !s.failed && s.user == Some(user)
    }) && rules().with_untracked(Option::is_none);
    if unknown || STATE.with(|s| s.borrow().user != Some(user)) {
        read_settled().await;
        read(ctx).await;
        read_settled().await;
    }
    let in_force = STATE.with(|s| {
        let s = s.borrow();
        rules().with_untracked(|fresh| {
            rules_in_force(fresh.as_ref(), s.last_rules.as_ref(), s.unsupported).cloned()
        })
    });
    let Some(in_force) = in_force else {
        return Ok(Vec::new());
    };
    let Some(view) = ctx.current_view() else {
        return Ok(Vec::new());
    };
    let held_items: Vec<(Item, Rule, String)> = items
        .into_iter()
        .filter_map(|i| {
            let ws = view.workspace(i.workspace)?;
            let p = place(ws, i.host)?;
            let rule = held(&in_force.rules, user, i.kind, i.again.as_ref(), i.host, p)?.clone();
            let name = ws.host(i.host).map(|h| h.name.clone()).unwrap_or_default();
            Some((i, rule, name))
        })
        .collect();
    if held_items.is_empty() {
        return Ok(Vec::new());
    }
    let c = client();
    let mut asked: Vec<Request> = Vec::new();
    for (i, rule, host_name) in held_items {
        let details = Details {
            kind: i.kind,
            host: Some(i.host),
            host_name,
            title: i.title.clone(),
            detail: i.detail.clone(),
            text: i.text.clone(),
            again: i.again.clone(),
            device: crate::run_book::DEVICE.into(),
            workspace: Some(i.workspace),
        };
        let known = pins().get_untracked();
        let r = sa::ask(
            &c,
            &shared,
            &vault,
            &known,
            Ask {
                rule: &rule,
                kind: i.kind,
                risky: risky(i.kind, i.again.as_ref()),
                host: Some(i.host),
                details: &details,
            },
        )
        .await;
        match r {
            Ok(a) => {
                if !a.new_pins.is_empty() {
                    pins().update(|p| p.add_new(a.new_pins));
                }
                asked.push(a.request);
            }
            Err(e) => {
                // Nothing is asked or run: take back what was asked.
                for r in &asked {
                    let _ = sa::cancel(&c, &shared, r.id).await;
                }
                return Err(format!("{title}: {}", e.user_message()));
            }
        }
    }
    let ids: Vec<Uuid> = asked.iter().map(|r| r.id).collect();
    let wid = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.next_wait += 1;
        s.next_wait
    });
    waits().update(|w| {
        w.push(Waiting {
            id: wid,
            title: title.clone(),
            requests: ids.clone(),
        })
    });
    took(ctx, user, &vault, asked);
    save(&vault, user);
    let done = |wid: u64| {
        waits().update(|w| w.retain(|x| x.id != wid));
        STATE.with(|s| s.borrow_mut().cancelled.remove(&wid));
    };
    loop {
        browser::sleep_ms(500).await;
        let cancelled = STATE.with(|s| s.borrow().cancelled.contains(&wid));
        let gone = account(ctx).is_none_or(|(u, _, _)| u != user)
            && ctx.screen.get_untracked() != Screen::Vault;
        if cancelled || gone {
            done(wid);
            if let Some((_, shared, _)) = account(ctx) {
                for id in &ids {
                    let still =
                        inbox().with_untracked(|i| i.get(*id).is_some_and(|r| !r.state.over()));
                    if still && let Ok(r) = sa::cancel(&c, &shared, *id).await {
                        inbox().update(|i| {
                            i.take(vec![r], user);
                        });
                    }
                }
            }
            return Err(format!("Cancelled: {title}"));
        }
        let found: Vec<Option<Request>> =
            inbox().with_untracked(|i| ids.iter().map(|id| i.get(*id).cloned()).collect());
        let refs: Vec<Option<&Request>> = found.iter().map(Option::as_ref).collect();
        match verdict(&refs) {
            Verdict::Wait => {}
            Verdict::Run => {
                done(wid);
                crate::toast::show(format!("Approved: {title}"), None);
                return Ok(ids);
            }
            Verdict::Stop(why) => {
                done(wid);
                for (id, r) in ids.iter().zip(&found) {
                    if r.as_ref().is_some_and(|q| !q.state.over()) {
                        let _ = sa::cancel(&c, &shared, *id).await;
                    }
                }
                return Err(format!("Not run: {title}, {why}"));
            }
        }
    }
}

/// Cancels a held action of this page (Cancel on "Waiting for approval").
pub(crate) fn cancel_wait(id: u64) {
    STATE.with(|s| s.borrow_mut().cancelled.insert(id));
}

/// Cancels one of this person's own requests (the Approvals list).
pub(crate) fn cancel_mine(ctx: Ctx, id: Uuid) {
    let wait =
        waits().with_untracked(|w| w.iter().find(|w| w.requests.contains(&id)).map(|w| w.id));
    if let Some(w) = wait {
        cancel_wait(w);
        return;
    }
    let Some((user, shared, _)) = account(ctx) else {
        return;
    };
    leptos::task::spawn_local(async move {
        match sa::cancel(&client(), &shared, id).await {
            Ok(r) => inbox().update(|i| {
                i.take(vec![r], user);
            }),
            Err(e) => crate::toast::show(e.user_message(), None),
        }
    });
}

/// Says the approved requests `ids` ran (a request the server already
/// took stays as it is).
pub(crate) fn ran(ctx: Ctx, ids: Vec<Uuid>) {
    if ids.is_empty() {
        return;
    }
    let Some((user, shared, _)) = account(ctx) else {
        return;
    };
    leptos::task::spawn_local(async move {
        for id in ids {
            if let Ok(r) = sa::done(&client(), &shared, id, true).await {
                inbox().update(|i| {
                    i.take(vec![r], user);
                });
            }
        }
    });
}

/// Approve (`yes`) or deny request `id`, with an optional reason.
pub(crate) async fn vote(ctx: Ctx, id: Uuid, yes: bool, reason: String) -> Result<(), String> {
    let Some((user, shared, vault)) = account_soon(ctx).await else {
        return Err("The vault is busy. Try again in a moment.".into());
    };
    let r = sa::vote(&client(), &shared, id, yes, Some(reason))
        .await
        .map_err(|e| e.user_message())?;
    inbox().update(|i| {
        i.take(vec![r], user);
    });
    save(&vault, user);
    Ok(())
}

/// Every request as a Run history row.
pub(crate) fn entries() -> Vec<RunEntry> {
    let o = opened().get();
    inbox().with(|i| {
        i.requests
            .iter()
            .map(|r| request_entry(r, o.get(&r.id).and_then(Option::as_ref)))
            .collect()
    })
}

/// How many requests wait for this person's vote.
pub(crate) fn waiting_count() -> usize {
    if !supported().get() {
        return 0;
    }
    inbox().with(ApprovalsInbox::waiting)
}

/// This person's id, while signed in.
pub(crate) fn me(ctx: Ctx) -> Option<Uuid> {
    STATE
        .with(|s| s.borrow().user)
        .or_else(|| ctx.account.with_value(|a| a.as_ref().map(|a| a.user().id)))
}

/// The people who may approve the rules that apply to this person (as the
/// server names them, with the keys it shows), this person included when
/// they approve their own from another device.
pub(crate) async fn approver_people(ctx: Ctx) -> Vec<Person> {
    let Some((_, shared, _)) = account_soon(ctx).await else {
        return Vec::new();
    };
    let ids: Vec<Uuid> = rules().with_untracked(|r| {
        r.as_ref()
            .map(|r| r.rules.iter().map(|r| r.id).collect())
            .unwrap_or_default()
    });
    let c = client();
    let mut out: Vec<Person> = Vec::new();
    for id in ids {
        // A rule that does not apply to this person answers NotFound.
        let Ok(people) = sa::approvers(&c, &shared, id).await else {
            continue;
        };
        for p in people.people {
            if !out.iter().any(|o| o.id == p.id) {
                out.push(p);
            }
        }
    }
    out.sort_by(|a, b| a.email.cmp(&b.email));
    out
}

/// Marks an approver's pinned key as compared (or not), and saves.
pub(crate) fn set_checked(ctx: Ctx, id: Uuid, checked: bool) {
    pins().update(|p| p.set_checked(id, checked));
    save_now(ctx);
}

/// Pins an approver's new key after the person compared it, and saves.
pub(crate) fn trust(ctx: Ctx, id: Uuid, email: &str, key: &[u8; 32]) {
    pins().update(|p| p.trust(id, email, key));
    save_now(ctx);
}

fn save_now(ctx: Ctx) {
    if let Some((user, _, vault)) = account(ctx) {
        save(&vault, user);
    }
}

/// Takes a changed rule list (after a change in the editor), and reads the
/// server's order again.
pub(crate) fn rules_changed(ctx: Ctx, list: RuleList) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.last_rules = Some(list.clone());
        s.held_sig = None;
    });
    rules().set(Some(list));
    kick(ctx);
}

// ----- kept hosts -----

/// Sends the rules that hold each kept host when they changed (or every
/// little while, for a host kept from another device).
async fn send_held(ctx: Ctx, user: Uuid, shared: SharedSession, rules: RuleList) {
    let Some(view) = ctx.current_view() else {
        return;
    };
    let want: Vec<(HostId, Vec<Uuid>)> = view
        .workspaces
        .iter()
        .flat_map(|w| {
            w.hosts
                .iter()
                .filter_map(|h| place(w, h.id).map(|p| (h.id, held_by(&rules.rules, user, &p))))
                .collect::<Vec<_>>()
        })
        .collect();
    let sig = held_signature(&want);
    let now = browser::unix_ms();
    let go = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.held_busy
            || (s.held_sig.as_deref() == Some(sig.as_str()) && now - s.held_at < HELD_EVERY_MS)
        {
            return None;
        }
        s.held_busy = true;
        Some(s.held_sent.clone())
    });
    let Some(sent) = go else { return };
    let want: HashMap<HostId, Vec<Uuid>> = want.into_iter().collect();
    let c = client();
    let r: Result<Vec<(HostId, Vec<Uuid>)>, _> = async {
        let kept = opnterm_web_core::sync::level2::stored_credentials(&c, &shared).await?;
        let mut out = Vec::new();
        for k in kept.credentials {
            let h = HostId(k.host);
            let Some(rules) = want.get(&h) else { continue };
            let before = sent.get(&h);
            if before == Some(rules) || (before.is_none() && rules.is_empty()) {
                continue;
            }
            sa::put_held(&c, &shared, h, rules.clone()).await?;
            out.push((h, rules.clone()));
        }
        Ok::<_, opnterm_web_core::sync::SyncError>(out)
    }
    .await;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.held_busy = false;
        s.held_at = browser::unix_ms();
        if let Ok(out) = r {
            for (h, rules) in out {
                s.held_sent.insert(h, rules);
            }
            s.held_sig = Some(sig);
        }
    });
}
