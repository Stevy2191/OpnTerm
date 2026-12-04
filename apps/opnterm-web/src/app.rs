// SPDX-License-Identifier: GPL-3.0-or-later
//! The page: sign in, unlock, and browse the vault's workspaces, folders and
//! hosts; copy an address, username, password or key; open SSH and Telnet
//! terminals (`terminal`); edit hosts, folders, credentials, snippets and
//! workspace defaults (`editors`), synced as the apps sync.
//!
//! The account lives in this tab's memory only. Locking (by hand, after
//! 15 minutes without activity, or 5 minutes in the background) drops the
//! vault key and everything decrypted (open terminals keep running, hidden);
//! reloading the page signs out of the tab. Only ciphertext is kept in
//! IndexedDB.

use crate::editors::{
    CredentialEditor, CredentialList, FolderEditor, HostEditor, SnippetEditor, SnippetList,
    WorkspacePane,
};
use crate::terminal::{Bench, Place, Questions, TabBar, Terms, open_host};
use crate::text::{
    ServerState, address_text, clears, copied_note, delete_text, notices, rejected_text,
    status_text, unsynced_note, unsynced_sign_out,
};
use leptos::prelude::*;
use opnterm_web_core::FetchTransport;
use opnterm_web_core::account::{SignInStep, WebAccount, finish_sign_in, start_sign_in};
use opnterm_web_core::browser;
use opnterm_web_core::cache::ItemCache;
use opnterm_web_core::core::ids::{CredentialId, FolderId, HostId, SnippetId, WorkspaceId};
use opnterm_web_core::edit::Change;
use opnterm_web_core::lock::{AutoLock, CLIPBOARD_CLEAR_MS};
use opnterm_web_core::passkey::PasskeyRecord;
use opnterm_web_core::sync::{JoinToken, PendingSignIn, ServerClient, SyncError, check_server};
use opnterm_web_core::view::{self, CopyWhat, Row, WorkspaceView};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;

pub(crate) type Account = Box<WebAccount<FetchTransport>>;

/// Asks the server about itself again (on opening the page, signing in and
/// unlocking): an admin may have turned browser terminals on or off. A
/// failure after the first answer keeps that answer.
pub(crate) fn recheck_server(ctx: Ctx) {
    let server = ctx.server;
    leptos::task::spawn_local(async move {
        match check_server(&client()).await {
            Ok(info) => server.set(ServerState::Ready(info)),
            Err(e) if !matches!(server.get_untracked(), ServerState::Ready(_)) => {
                server.set(ServerState::Failed(e.user_message()))
            }
            Err(_) => {}
        }
    });
}

pub(crate) fn client() -> ServerClient<FetchTransport> {
    ServerClient::new(FetchTransport::same_origin())
}

fn cache_key(user: uuid::Uuid) -> String {
    format!("items:{user}")
}

/// What the list on the left shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Dashboard,
    Hosts,
    Credentials,
    Snippets,
    Workspace,
}

/// What the pane on the right shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pane {
    Empty,
    /// Every host the server checks, with its figures.
    Dashboard,
    Host(HostId),
    /// A host's figures and graphs from the server's checks.
    Metrics(HostId),
    /// The host editor: a host, or a new one in `folder`.
    EditHost {
        id: Option<HostId>,
        folder: Option<FolderId>,
    },
    /// The folder editor: a folder, or a new one in `parent`.
    EditFolder {
        id: Option<FolderId>,
        parent: Option<FolderId>,
    },
    Credential(Option<CredentialId>),
    Snippet(Option<SnippetId>),
    Workspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Screen {
    SignIn,
    /// A new master password, set with the recovery key.
    Forgot,
    /// Creating an account: first set-up, an invite, or open registration.
    Create,
    /// The new account's recovery key, shown once.
    Recovery,
    Code,
    /// Two-factor the server requires before the first session.
    TwoFactorSetup,
    Locked,
    Vault,
}

/// The page's state, shared by every part of it.
#[derive(Clone, Copy)]
pub(crate) struct Ctx {
    pub(crate) account: StoredValue<Option<Account>, LocalStorage>,
    /// What the page shows while a sync has the account (cleared on lock
    /// and sign-out).
    shown: StoredValue<Option<Arc<view::VaultView>>, LocalStorage>,
    pub(crate) pending: StoredValue<Option<PendingSignIn>, LocalStorage>,
    pub(crate) autolock: StoredValue<AutoLock>,
    /// Lock as soon as the account is back (it was busy syncing).
    lock_when_back: StoredValue<bool>,
    /// Sign out as soon as the account is back.
    sign_out_when_back: StoredValue<bool>,
    pub(crate) screen: RwSignal<Screen>,
    pub(crate) busy: RwSignal<bool>,
    pub(crate) error: RwSignal<Option<String>>,
    note: RwSignal<Option<String>>,
    /// Shown on the sign-in screen (after a password reset).
    pub(crate) signin_note: RwSignal<Option<String>>,
    pub(crate) email: RwSignal<String>,
    /// Bumped whenever the decrypted vault changes.
    pub(crate) rev: RwSignal<u64>,
    workspace: RwSignal<Option<WorkspaceId>>,
    filter: RwSignal<String>,
    pub(crate) expanded: RwSignal<HashSet<FolderId>>,
    pub(crate) section: RwSignal<Section>,
    pub(crate) pane: RwSignal<Pane>,
    /// Counts sync requests, so only the latest one's timer syncs.
    sync_ticket: StoredValue<u32>,
    /// A password or key is on the clipboard; counts copies so only the
    /// latest one's timer clears it.
    secret_copies: RwSignal<u32>,
    secret_on_clipboard: RwSignal<bool>,
    /// The open terminals (here, not only in the context, so tasks that
    /// run outside a component can reach them).
    pub(crate) terms: Terms,
    /// A passkey set up in this browser, and its dialog.
    pub(crate) passkey: RwSignal<Option<PasskeyRecord>>,
    pub(crate) passkey_open: RwSignal<bool>,
    /// What the server said when the page opened.
    pub(crate) server: RwSignal<ServerState>,
    /// A setup or invite token from the link that opened the page.
    pub(crate) join: RwSignal<Option<JoinToken>>,
    /// A new account between its recovery key and the vault.
    pub(crate) created: StoredValue<Option<crate::join::Created>, LocalStorage>,
    pub(crate) recovery: StoredValue<Option<zeroize::Zeroizing<String>>, LocalStorage>,
    /// The account was made on this page: it gets its first workspace.
    pub(crate) new_account: StoredValue<bool>,
    /// Offer two-factor once the vault shows (after set-up).
    pub(crate) offer_two_factor: StoredValue<bool>,
    pub(crate) two_factor_open: RwSignal<bool>,
    /// The sign-in animation playing now, and which `start` it belongs to.
    pub(crate) anim: RwSignal<Option<opnterm_web_core::anim::Animation>>,
    pub(crate) anim_ticket: StoredValue<u32>,
    /// The person's own settings and the server's defaults (once fetched).
    pub(crate) prefs: RwSignal<Option<opnterm_web_core::proto::AccountPreferences>>,
    pub(crate) account_open: RwSignal<bool>,
    /// The admin area shows in place of the hosts (admins only).
    pub(crate) admin_open: RwSignal<bool>,
    /// Admin recovery is on and this account is not enrolled: tell the
    /// person (then enroll).
    pub(crate) admin_notice: RwSignal<Option<opnterm_web_core::sync::AdminRecoveryNotice>>,
}

impl Ctx {
    fn new() -> Self {
        Ctx {
            account: StoredValue::new_local(None),
            shown: StoredValue::new_local(None),
            pending: StoredValue::new_local(None),
            autolock: StoredValue::new(AutoLock::new(browser::now_ms())),
            lock_when_back: StoredValue::new(false),
            sign_out_when_back: StoredValue::new(false),
            screen: RwSignal::new(Screen::SignIn),
            busy: RwSignal::new(false),
            error: RwSignal::new(None),
            note: RwSignal::new(None),
            signin_note: RwSignal::new(None),
            email: RwSignal::new(String::new()),
            rev: RwSignal::new(0),
            workspace: RwSignal::new(None),
            filter: RwSignal::new(String::new()),
            expanded: RwSignal::new(HashSet::new()),
            section: RwSignal::new(Section::Hosts),
            pane: RwSignal::new(Pane::Empty),
            sync_ticket: StoredValue::new(0),
            secret_copies: RwSignal::new(0),
            secret_on_clipboard: RwSignal::new(false),
            terms: Terms::new(),
            passkey: RwSignal::new(None),
            passkey_open: RwSignal::new(false),
            server: RwSignal::new(ServerState::Checking),
            join: RwSignal::new(None),
            created: StoredValue::new_local(None),
            recovery: StoredValue::new_local(None),
            new_account: StoredValue::new(false),
            offer_two_factor: StoredValue::new(false),
            two_factor_open: RwSignal::new(false),
            anim: RwSignal::new(None),
            anim_ticket: StoredValue::new(0),
            prefs: RwSignal::new(None),
            account_open: RwSignal::new(false),
            admin_open: RwSignal::new(false),
            admin_notice: RwSignal::new(None),
        }
    }

    fn take(&self) -> Option<Account> {
        let a = self.account.try_update_value(Option::take).flatten()?;
        self.shown.set_value(Some(a.shared_view()));
        Some(a)
    }

    /// The decrypted vault the page shows: the account's, or the last one
    /// while a sync has the account.
    pub(crate) fn current_view(&self) -> Option<Arc<view::VaultView>> {
        self.account
            .with_value(|a| a.as_ref().map(|a| a.shared_view()))
            .or_else(|| self.shown.get_value())
    }

    /// Runs `f` on workspace `ws` as shown, untracked.
    pub(crate) fn with_workspace<R>(
        &self,
        ws: WorkspaceId,
        f: impl FnOnce(&WorkspaceView) -> R,
    ) -> Option<R> {
        let v = self.current_view()?;
        v.workspace(ws).map(f)
    }

    /// The account, once nothing else is using it (a sync, say); `None`
    /// when signed out meanwhile or still busy after a while.
    pub(crate) async fn take_when_free(&self) -> Option<Account> {
        for _ in 0..150 {
            if let Some(a) = self.take() {
                return Some(a);
            }
            if self.screen.get_untracked() == Screen::SignIn {
                return None;
            }
            browser::sleep_ms(100).await;
        }
        None
    }

    /// Puts the account back after an `await`, applying a sign-out or a
    /// lock that was asked for meanwhile.
    pub(crate) fn put_back(&self, mut a: Account) {
        self.shown.set_value(None);
        if self.sign_out_when_back.get_value() {
            self.sign_out_when_back.set_value(false);
            self.lock_when_back.set_value(false);
            self.account.set_value(Some(a));
            leptos::task::spawn_local(self.sign_out());
            return;
        }
        if self.lock_when_back.get_value() {
            self.lock_when_back.set_value(false);
            a.lock();
            self.screen.set(Screen::Locked);
        }
        self.account.set_value(Some(a));
        self.rev.update(|r| *r += 1);
    }

    pub(crate) fn fail(&self, e: &SyncError) {
        self.error.set(Some(e.user_message()));
    }

    fn reset_view(&self) {
        self.pane.set(Pane::Empty);
        self.section.set(Section::Hosts);
        self.filter.set(String::new());
        self.expanded.set(HashSet::new());
        self.note.set(None);
        self.admin_open.set(false);
    }

    /// Signed in: use the stored items, show the vault, then sync.
    pub(crate) async fn signed_in(self, mut a: Account) {
        self.signin_note.set(None);
        let key = cache_key(a.user().id);
        if let Some(c) = browser::load(&key)
            .await
            .and_then(|j| ItemCache::from_json(&j, a.user().id))
        {
            a.use_cache(c);
        }
        self.pending.set_value(None);
        self.error.set(None);
        self.reset_view();
        self.autolock
            .update_value(|l| l.activity(browser::now_ms()));
        let shared = a.shared();
        self.account.set_value(Some(a));
        self.screen.set(Screen::Vault);
        self.rev.update(|r| *r += 1);
        crate::welcome::after_sign_in(self, shared);
        self.sync().await;
    }

    /// After unlocking: the vault again, and a sync.
    pub(crate) fn unlocked(self) {
        self.autolock
            .update_value(|l| l.activity(browser::now_ms()));
        self.screen.set(Screen::Vault);
        self.rev.update(|r| *r += 1);
        crate::welcome::after_unlock(self);
        leptos::task::spawn_local(self.sync());
    }

    pub(crate) async fn sync(self) {
        let Some(mut a) = self.take_when_free().await else {
            return;
        };
        self.busy.set(true);
        let res = a.sync().await;
        self.busy.set(false);
        match res {
            Ok(report) => {
                browser::save(&cache_key(a.user().id), &a.cache().to_json()).await;
                let codes: Vec<_> = report.rejected.iter().map(|(_, c)| *c).collect();
                self.error
                    .set((!codes.is_empty()).then(|| rejected_text(&codes)));
                self.put_back(a);
            }
            Err(e) if a.is_signed_out() || e.is_signed_out() => {
                self.forget(a).await;
                self.error.set(Some(
                    "This browser was signed out by the server. Sign in again.".into(),
                ));
            }
            Err(e) => {
                self.fail(&e);
                self.put_back(a);
            }
        }
    }

    fn lock(&self) {
        self.clear_clipboard_now();
        self.reset_view();
        self.shown.set_value(None);
        match self
            .account
            .try_update_value(|a| a.as_mut().map(|a| a.lock()))
        {
            Some(Some(())) => {
                self.screen.set(Screen::Locked);
                self.rev.update(|r| *r += 1);
            }
            // Busy syncing: lock when it is back.
            _ if self.screen.get_untracked() == Screen::Vault => {
                self.lock_when_back.set_value(true);
                self.screen.set(Screen::Locked);
            }
            _ => {}
        }
    }

    pub(crate) async fn sign_out(self) {
        let Some(mut a) = self.take() else {
            // Busy syncing: sign out when it is back.
            if matches!(self.screen.get_untracked(), Screen::Vault | Screen::Locked) {
                self.sign_out_when_back.set_value(true);
            }
            return;
        };
        self.busy.set(true);
        // Changes the server does not have yet are lost on sign-out (the
        // stored items go): send them first, and ask if that fails.
        if a.unsynced() > 0 && !a.is_locked() {
            let _ = a.sync().await;
        }
        let n = a.unsynced();
        if n > 0 && !browser::confirm(&unsynced_sign_out(n)) {
            self.busy.set(false);
            self.put_back(a);
            return;
        }
        let _ = a.sign_out().await;
        self.busy.set(false);
        self.forget(a).await;
        // Signing out forgets this browser, passkey included.
        crate::passkey::forget(self).await;
    }

    /// Makes a change (shown at once, synced shortly after). `done` gets
    /// the outcome, the error in plain words.
    pub(crate) fn change(self, change: Change, done: impl FnOnce(Result<(), String>) + 'static) {
        leptos::task::spawn_local(async move {
            let Some(mut a) = self.take_when_free().await else {
                done(Err("The page is busy. Try again.".into()));
                return;
            };
            let res = a.change(change, browser::unix_ms());
            let stored = res
                .is_ok()
                .then(|| (cache_key(a.user().id), a.cache().to_json()));
            self.put_back(a);
            if let Some((key, json)) = stored {
                browser::save(&key, &json).await;
                self.sync_soon();
            }
            done(res);
        });
    }

    /// The dashboard, from anywhere: closes the admin area and the
    /// account dialog, and shows the vault instead of the sessions (they
    /// keep running).
    pub(crate) fn go_home(self) {
        self.admin_open.set(false);
        self.account_open.set(false);
        self.terms.show(None);
        self.section.set(Section::Dashboard);
        self.pane.set(Pane::Dashboard);
    }

    /// Syncs in a moment (several quick changes go in one round).
    fn sync_soon(self) {
        self.sync_ticket.update_value(|n| *n = n.wrapping_add(1));
        let mine = self.sync_ticket.get_value();
        set_timeout(
            move || {
                if self.sync_ticket.get_value() == mine
                    && self.screen.get_untracked() == Screen::Vault
                {
                    leptos::task::spawn_local(self.sync());
                }
            },
            Duration::from_millis(1500),
        );
    }

    /// Shows `to` once a change has gone through, unless the person has
    /// moved on from `here` (the pane the change was made in) meanwhile.
    pub(crate) fn move_from(&self, here: Pane, to: Pane) {
        if self.pane.get_untracked() == here {
            self.pane.set(to);
        }
    }

    /// Runs `f` on the shown workspace, without tracking (for editors,
    /// which read it once).
    pub(crate) fn with_ws<R>(&self, f: impl FnOnce(&WorkspaceView) -> R) -> Option<R> {
        let ws = untrack(|| self.workspace_id())?;
        self.with_workspace(ws, f)
    }

    /// Like [`Self::with_ws`], tracking changes to the vault.
    pub(crate) fn with_ws_tracked<R>(&self, f: impl FnOnce(&WorkspaceView) -> R) -> Option<R> {
        let ws = self.workspace_id()?;
        self.with_workspace(ws, f)
    }

    /// Runs `f` on the whole decrypted vault, tracking changes.
    pub(crate) fn with_vault<R>(&self, f: impl FnOnce(&view::VaultView) -> R) -> Option<R> {
        self.rev.track();
        self.current_view().map(|v| f(&v))
    }

    /// Drops the account and its stored items, and ends every session.
    async fn forget(self, a: Account) {
        self.shown.set_value(None);
        self.terms.close_all();
        browser::remove(&cache_key(a.user().id)).await;
        drop(a);
        self.clear_clipboard_now();
        self.reset_view();
        self.workspace.set(None);
        crate::welcome::forget(self);
        self.screen.set(Screen::SignIn);
        self.rev.update(|r| *r += 1);
    }

    fn copy(&self, host: HostId, what: CopyWhat) {
        let Some(ws) = self.workspace_id() else {
            return;
        };
        let text = self
            .with_workspace(ws, |w| view::copy_text(w, host, what))
            .flatten();
        let Some(text) = text else { return };
        let ctx = *self;
        leptos::task::spawn_local(async move {
            match browser::copy(&text).await {
                Ok(()) => {
                    ctx.note.set(Some(copied_note(what)));
                    if clears(what) {
                        ctx.secret_on_clipboard.set(true);
                        ctx.secret_copies.update(|n| *n += 1);
                        let mine = ctx.secret_copies.get_untracked();
                        set_timeout(
                            move || {
                                if ctx.secret_copies.get_untracked() == mine {
                                    ctx.clear_clipboard_now();
                                    ctx.note.set(None);
                                }
                            },
                            Duration::from_millis(CLIPBOARD_CLEAR_MS.into()),
                        );
                    }
                }
                Err(e) => ctx.note.set(Some(e)),
            }
        });
    }

    /// Overwrites a copied password or key (best effort: the browser allows
    /// it only while the page has focus).
    fn clear_clipboard_now(&self) {
        if self.secret_on_clipboard.get_untracked() {
            self.secret_on_clipboard.set(false);
            leptos::task::spawn_local(async {
                let _ = browser::copy("").await;
            });
        }
    }

    /// The shown workspace: the chosen one, else the first.
    pub(crate) fn workspace_id(&self) -> Option<WorkspaceId> {
        let chosen = self.workspace.get();
        self.rev.track();
        let v = self.current_view()?;
        chosen
            .filter(|id| v.workspace(*id).is_some())
            .or_else(|| v.workspaces.first().map(|w| w.id()))
    }
}

/// Locks after inactivity or a while in the background.
fn watch_activity(ctx: Ctx) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let touch = Closure::<dyn Fn()>::new(move || {
        ctx.autolock.update_value(|l| l.activity(browser::now_ms()));
    });
    for ev in ["keydown", "pointerdown", "wheel", "touchstart"] {
        let _ = window.add_event_listener_with_callback(ev, touch.as_ref().unchecked_ref());
    }
    touch.forget();
    let check = move || {
        if ctx.screen.get_untracked() == Screen::Vault
            && ctx.autolock.with_value(|l| l.due(browser::now_ms()))
        {
            ctx.lock();
        }
    };
    if let Some(doc) = window.document() {
        let d = doc.clone();
        let vis = Closure::<dyn Fn()>::new(move || {
            ctx.autolock
                .update_value(|l| l.visibility(d.hidden(), browser::now_ms()));
            check();
        });
        let _ =
            doc.add_event_listener_with_callback("visibilitychange", vis.as_ref().unchecked_ref());
        vis.forget();
    }
    set_interval(check, Duration::from_secs(15));
    // Changes from other devices, as the apps pick them up (every minute
    // while unlocked).
    set_interval(
        move || {
            if ctx.screen.get_untracked() == Screen::Vault && !ctx.busy.get_untracked() {
                leptos::task::spawn_local(ctx.sync());
            }
        },
        Duration::from_secs(60),
    );
}

#[component]
pub fn App() -> impl IntoView {
    let ctx = Ctx::new();
    provide_context(ctx);
    let terms = ctx.terms;
    provide_context(terms);
    provide_context(crate::look::Look::new());
    provide_context(crate::dashboard::Monitor::new());
    watch_activity(ctx);
    crate::welcome::watch_keys(ctx);
    leptos::task::spawn_local(crate::passkey::load(ctx));
    ctx.join.set(crate::join::token_from_address());
    crate::join::watch_server(ctx);
    recheck_server(ctx);
    let signed_in = move || matches!(ctx.screen.get(), Screen::Locked | Screen::Vault);
    let email = move || {
        ctx.rev.track();
        ctx.account
            .with_value(|a| a.as_ref().map(|a| a.user().email))
            .unwrap_or_default()
    };
    let in_vault = move || ctx.screen.get() == Screen::Vault;
    let is_admin = move || {
        ctx.rev.track();
        ctx.account
            .with_value(|a| a.as_ref().is_some_and(|a| a.user().is_admin))
    };
    // A memo: putting the account back after a sync (or any work) bumps
    // `rev`; the admin area must not be rebuilt (and lose its tab) for that.
    let admin_shown = Memo::new(move |_| ctx.admin_open.get() && is_admin());
    let terminal_shown = move || in_vault() && terms.active.get().is_some();
    view! {
        <div class="page" class:wide=terminal_shown>
            <header class="top">
                <span class="brand">"OpnTerm"</span>
                <span class="tag">"Web"</span>
                <span class="spacer"></span>
                <crate::look::SkinPicker />
                <Show when=signed_in>
                    <span class="muted who">{email}</span>
                    <Show when=move || ctx.screen.get() == Screen::Vault>
                        <button
                            class="secondary"
                            class:current=move || {
                                !ctx.admin_open.get()
                                    && terms.active.get().is_none()
                                    && ctx.section.get() == Section::Dashboard
                            }
                            title="Back to the dashboard, from anywhere"
                            on:click=move |_| ctx.go_home()
                        >
                            "Dashboard"
                        </button>
                        <button
                            class="secondary"
                            disabled=move || ctx.busy.get()
                            on:click=move |_| leptos::task::spawn_local(ctx.sync())
                        >
                            {move || if ctx.busy.get() { "Syncing\u{2026}" } else { "Refresh" }}
                        </button>
                        <button
                            class="secondary"
                            title="Unlock with a passkey in this browser"
                            on:click=move |_| ctx.passkey_open.set(true)
                        >
                            "Passkey"
                        </button>
                        <button
                            class="secondary"
                            title="Your master password, two-factor and sign-in animation"
                            on:click=move |_| ctx.account_open.set(true)
                        >
                            "Account"
                        </button>
                        <Show when=is_admin>
                            <button
                                class="secondary"
                                class:current=move || ctx.admin_open.get()
                                title="Users, invites, backups and server features"
                                on:click=move |_| ctx.admin_open.update(|o| *o = !*o)
                            >
                                "Admin"
                            </button>
                        </Show>
                        <button class="secondary" on:click=move |_| ctx.lock()>"Lock"</button>
                    </Show>
                    <button
                        class="secondary"
                        on:click=move |_| leptos::task::spawn_local(ctx.sign_out())
                    >
                        "Sign out"
                    </button>
                </Show>
            </header>
            <Show when=move || ctx.error.get().is_some()>
                <p class="banner err" role="alert">{move || ctx.error.get()}</p>
            </Show>
            <Show when=move || in_vault() && !terms.tabs.get().is_empty()>
                <TabBar />
            </Show>
            {move || match ctx.screen.get() {
                Screen::SignIn => view! { <SignIn /> }.into_any(),
                Screen::Forgot => view! { <crate::recover::ForgotPassword /> }.into_any(),
                Screen::Create => view! { <crate::join::CreateAccount /> }.into_any(),
                Screen::Recovery => view! { <crate::join::RecoveryKey /> }.into_any(),
                Screen::Code => view! { <Code /> }.into_any(),
                Screen::TwoFactorSetup => view! { <crate::join::RequiredTwoFactor /> }.into_any(),
                Screen::Locked => view! { <Locked /> }.into_any(),
                Screen::Vault if terms.active.get().is_none() && admin_shown.get() => {
                    view! { <crate::admin::AdminArea /> }.into_any()
                }
                Screen::Vault if terms.active.get().is_none() => view! { <Vault /> }.into_any(),
                Screen::Vault => ().into_any(),
            }}
            // Mounted for as long as the tabs are open (locked too), so
            // sessions and scrollback survive; shown only on their tab.
            <div class="sessions" class:hidden=move || !terminal_shown()>
                <Bench />
                <Show when=move || terms.snippets_open.get()>
                    <crate::snippets::SnippetsPanel />
                </Show>
            </div>
            <Questions />
            <crate::passkey::PasskeyDialog />
            <crate::join::TwoFactorDialog />
            <crate::recover::AdminRecoveryNoticeDialog />
            <crate::welcome::AccountDialog />
            <crate::welcome::SignInAnimation />
            <footer class="muted">
                {format!("OpnTerm Web {}", opnterm_web_core::VERSION)}
                " \u{b7} Your master password, credentials and sessions are encrypted in this \
                 tab; the server stores only encrypted data and passes on encrypted \
                 connections."
            </footer>
        </div>
    }
}

#[component]
fn SignIn() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let server = ctx.server;
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(input) = pw.get() else { return };
        let password = zeroize::Zeroizing::new(input.value());
        input.set_value("");
        let email = ctx.email.get_untracked();
        ctx.busy.set(true);
        ctx.error.set(None);
        leptos::task::spawn_local(async move {
            let res = start_sign_in(&client(), client, &email, &password, &browser::origin()).await;
            drop(password);
            ctx.busy.set(false);
            match res {
                Ok(SignInStep::Done(a)) => ctx.signed_in(a).await,
                Ok(SignInStep::NeedsCode(p)) => {
                    ctx.pending.set_value(Some(p));
                    ctx.screen.set(Screen::Code);
                }
                Ok(SignInStep::NeedsTwoFactorSetup(p)) => {
                    ctx.pending.set_value(Some(p));
                    ctx.screen.set(Screen::TwoFactorSetup);
                }
                Err(e) => ctx.fail(&e),
            }
        });
    };
    view! {
        <section class="card narrow">
            <h1>"Sign in"</h1>
            <Show when=move || ctx.signin_note.get().is_some()>
                <p class="note" role="status" id="signin-note">{move || ctx.signin_note.get()}</p>
            </Show>
            <crate::passkey::SignInWithPasskey />
            <p
                class="status"
                class:ok=move || matches!(server.get(), ServerState::Ready(_))
                class:err=move || matches!(server.get(), ServerState::Failed(_))
                id="server-status"
            >
                {move || status_text(&server.get())}
            </p>
            <form on:submit=submit>
                <label>
                    "Email"
                    <input
                        type="email"
                        autocomplete="username"
                        required
                        prop:value=move || ctx.email.get()
                        on:input=move |ev| ctx.email.set(event_target_value(&ev))
                    />
                </label>
                <label>
                    "Master password"
                    <input type="password" autocomplete="current-password" required node_ref=pw />
                </label>
                <button type="submit" disabled=move || ctx.busy.get()>
                    {move || if ctx.busy.get() { "Signing in\u{2026}" } else { "Sign in" }}
                </button>
                <button
                    type="button"
                    class="link"
                    on:click=move |_| {
                        ctx.error.set(None);
                        ctx.signin_note.set(None);
                        ctx.screen.set(Screen::Forgot);
                    }
                >
                    "Forgot master password?"
                </button>
            </form>
            <Show
                when=move || crate::join::can_create(ctx)
                fallback=|| view! {
                    <p class="muted small">"New here? Ask this server's admin for an invite link."</p>
                }
            >
                <button
                    type="button"
                    class="secondary"
                    on:click=move |_| {
                        ctx.error.set(None);
                        ctx.screen.set(Screen::Create);
                    }
                >
                    "Create an account"
                </button>
            </Show>
            <p class="muted small">
                "The master password is checked in this browser; only a key derived from it is \
                 sent."
            </p>
        </section>
    }
}

#[component]
fn Code() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let code = RwSignal::new(String::new());
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(p) = ctx.pending.try_update_value(Option::take).flatten() else {
            ctx.screen.set(Screen::SignIn);
            return;
        };
        let c = code.get_untracked();
        ctx.busy.set(true);
        ctx.error.set(None);
        leptos::task::spawn_local(async move {
            let res = finish_sign_in(client(), p, &c, &browser::origin()).await;
            ctx.busy.set(false);
            match res {
                Ok(a) => ctx.signed_in(a).await,
                Err((e, Some(p))) => {
                    ctx.pending.set_value(Some(p));
                    code.set(String::new());
                    ctx.fail(&e);
                }
                Err((e, None)) => {
                    ctx.fail(&e);
                    ctx.screen.set(Screen::SignIn);
                }
            }
        });
    };
    view! {
        <section class="card narrow">
            <h1>"Two-factor sign-in"</h1>
            <p>"Enter the 6-digit code from your authenticator app, or a recovery code."</p>
            <form on:submit=submit>
                <label>
                    "Code"
                    <input
                        type="text"
                        inputmode="numeric"
                        autocomplete="one-time-code"
                        required
                        prop:value=move || code.get()
                        on:input=move |ev| code.set(event_target_value(&ev))
                    />
                </label>
                <button type="submit" disabled=move || ctx.busy.get()>"Continue"</button>
                <button
                    type="button"
                    class="secondary"
                    on:click=move |_| {
                        ctx.pending.set_value(None);
                        ctx.screen.set(Screen::SignIn);
                    }
                >
                    "Cancel"
                </button>
            </form>
        </section>
    }
}

#[component]
fn Locked() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(input) = pw.get() else { return };
        let password = zeroize::Zeroizing::new(input.value());
        input.set_value("");
        ctx.busy.set(true);
        ctx.error.set(None);
        // Let the page show "Unlocking" before the key derivation holds it.
        set_timeout(
            move || {
                let res = ctx
                    .account
                    .try_update_value(|a| a.as_mut().map(|a| a.unlock(&password)))
                    .flatten();
                ctx.busy.set(false);
                match res {
                    Some(Ok(())) => ctx.unlocked(),
                    Some(Err(e)) => ctx.fail(&e),
                    None => {}
                }
            },
            Duration::from_millis(30),
        );
    };
    view! {
        <section class="card narrow">
            <h1>"Locked"</h1>
            <crate::passkey::UnlockWithPasskey />
            <p>"Enter your master password to unlock. It is checked in this browser."</p>
            <form on:submit=submit>
                <label>
                    "Master password"
                    <input type="password" autocomplete="current-password" required node_ref=pw />
                </label>
                <button type="submit" disabled=move || ctx.busy.get()>
                    {move || if ctx.busy.get() { "Unlocking\u{2026}" } else { "Unlock" }}
                </button>
            </form>
        </section>
    }
}

/// Indentation by class: the page's CSP allows no inline styles.
fn depth_class(depth: u8) -> &'static str {
    const D: [&str; 9] = ["d0", "d1", "d2", "d3", "d4", "d5", "d6", "d7", "d8"];
    D[usize::from(depth).min(D.len() - 1)]
}

#[component]
fn Vault() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let workspaces = move || {
        ctx.with_vault(|v| {
            v.workspaces
                .iter()
                .map(|w| (w.id(), w.name().to_string()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    let notes = move || {
        ctx.with_vault(|v| {
            let mut n = notices(v.unreadable, v.newer);
            n.extend(unsynced_note(v.pending));
            n
        })
        .unwrap_or_default()
    };
    let conflicts = move || {
        let ws = ctx.workspace_id();
        ctx.with_vault(|v| v.notices.iter().filter(|n| Some(n.workspace) == ws).count())
            .unwrap_or(0)
    };
    // On a phone the details are under the list: bring them up when
    // something is picked (not when the page first shows).
    let terms = expect_context::<Terms>();
    Effect::new(move |seen: Option<()>| {
        let pane = ctx.pane.get();
        if seen.is_some()
            && pane != Pane::Empty
            && terms.phone.get_untracked()
            && let Some(d) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.query_selector(".details").ok().flatten())
        {
            d.scroll_into_view();
        }
    });
    let tab = move |section: Section, label: &'static str| {
        view! {
            <button
                class="seg"
                class:current=move || ctx.section.get() == section
                aria-pressed=move || (ctx.section.get() == section).to_string()
                on:click=move |_| {
                    ctx.section.set(section);
                    ctx.pane.set(match section {
                        Section::Workspace => Pane::Workspace,
                        Section::Dashboard => Pane::Dashboard,
                        _ => Pane::Empty,
                    });
                }
            >
                {label}
                {(section == Section::Workspace).then(|| view! {
                    <Show when=move || { conflicts() > 0 }>
                        <span class="badge" title="Conflicts">{conflicts}</span>
                    </Show>
                })}
            </button>
        }
    };
    view! {
        <div class="vault">
            <aside class="card list">
                <Show when=move || { workspaces().len() > 1 }>
                    <select
                        aria-label="Workspace"
                        on:change=move |ev| {
                            let v = event_target_value(&ev);
                            ctx.workspace.set(uuid::Uuid::parse_str(&v).ok().map(WorkspaceId));
                            ctx.pane.set(Pane::Empty);
                            ctx.section.set(Section::Hosts);
                            ctx.expanded.set(HashSet::new());
                        }
                    >
                        {move || {
                            let current = ctx.workspace_id();
                            workspaces()
                                .into_iter()
                                .map(|(id, name)| {
                                    view! {
                                        <option value=id.0.to_string() selected=Some(id) == current>
                                            {name}
                                        </option>
                                    }
                                })
                                .collect_view()
                        }}
                    </select>
                </Show>
                <nav class="segs" aria-label="Show">
                    {tab(Section::Dashboard, "Dashboard")}
                    {tab(Section::Hosts, "Hosts")}
                    {tab(Section::Credentials, "Credentials")}
                    {tab(Section::Snippets, "Snippets")}
                    {tab(Section::Workspace, "Workspace")}
                </nav>
                {move || match ctx.section.get() {
                    Section::Dashboard => view! { <crate::dashboard::DashboardSide /> }.into_any(),
                    Section::Hosts => view! { <HostList /> }.into_any(),
                    Section::Credentials => view! { <CredentialList /> }.into_any(),
                    Section::Snippets => view! { <SnippetList /> }.into_any(),
                    Section::Workspace => view! {
                        <p class="muted small empty">
                            "Defaults for every host in this workspace, and what sync could not combine."
                        </p>
                    }
                    .into_any(),
                }}
                <Show when=move || ctx.section.get() == Section::Hosts>
                    <crate::running::RunningOnServer />
                    <crate::kept::KeptOnServer />
                </Show>
                {move || {
                    notes()
                        .into_iter()
                        .map(|n| view! { <p class="muted small">{n}</p> })
                        .collect_view()
                }}
            </aside>
            <section class="card details">
                <Details />
            </section>
        </div>
    }
}

/// The folder tree with its hosts.
#[component]
fn HostList() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let rows = move || {
        let ws = ctx.workspace_id();
        let filter = ctx.filter.get();
        let expanded = ctx.expanded.get();
        ws.and_then(|ws| ctx.with_workspace(ws, |w| view::rows(w, &filter, &expanded)))
            .unwrap_or_default()
    };
    // New hosts and folders go in the folder of what is selected.
    let here = move || match ctx.pane.get_untracked() {
        Pane::Host(h) | Pane::EditHost { id: Some(h), .. } => {
            ctx.with_ws(|w| w.host(h).and_then(|h| h.folder)).flatten()
        }
        Pane::EditFolder { id: Some(f), .. } => Some(f),
        _ => None,
    };
    let row_view = move |r: Row| {
        match r {
        Row::Folder {
            id,
            depth,
            name,
            expanded,
        } => {
            let label = format!("Edit folder {name}");
            view! {
                <li class="folder-line">
                    <button
                        class=format!("row folder {}", depth_class(depth))
                        class:selected=move || matches!(ctx.pane.get(), Pane::EditFolder { id: Some(f), .. } if f == id)
                        aria-expanded=expanded.to_string()
                        on:click=move |_| {
                            ctx.expanded.update(|e| {
                                if !e.remove(&id) {
                                    e.insert(id);
                                }
                            })
                        }
                    >
                        <span class="chev">{if expanded { "\u{25be}" } else { "\u{25b8}" }}</span>
                        {name}
                    </button>
                    <button
                        class="icon"
                        title="Edit folder"
                        aria-label=label
                        on:click=move |_| ctx.pane.set(Pane::EditFolder { id: Some(id), parent: None })
                    >
                        "\u{270e}"
                    </button>
                </li>
            }
            .into_any()
        }
        Row::Host {
            id,
            depth,
            name,
            address,
            protocol,
            badge,
        } => view! {
            <li>
                <button
                    class=format!("row host {}", depth_class(depth))
                    class:selected=move || matches!(ctx.pane.get(), Pane::Host(h) | Pane::Metrics(h) | Pane::EditHost { id: Some(h), .. } if h == id)
                    on:click=move |_| {
                        ctx.note.set(None);
                        ctx.pane.set(Pane::Host(id));
                    }
                >
                    <span class="name">
                        {name}
                        {badge.map(|b| view! {
                            <span
                                class="tag-server"
                                title="Server sessions: the server runs this host\u{2019}s sessions when it can be reached"
                            >
                                {b}
                            </span>
                        })}
                    </span>
                    <span class="muted small">{format!("{protocol} \u{b7} {address}")}</span>
                </button>
            </li>
        }
        .into_any(),
    }
    };
    view! {
        <div class="toolbar">
            <button
                class="secondary"
                on:click=move |_| ctx.pane.set(Pane::EditHost { id: None, folder: here() })
            >
                "New host"
            </button>
            <button
                class="secondary"
                on:click=move |_| ctx.pane.set(Pane::EditFolder { id: None, parent: here() })
            >
                "New folder"
            </button>
        </div>
        <input
            type="search"
            placeholder="Search hosts"
            aria-label="Search hosts"
            prop:value=move || ctx.filter.get()
            on:input=move |ev| ctx.filter.set(event_target_value(&ev))
        />
        <ul class="rows">{move || rows().into_iter().map(row_view).collect_view()}</ul>
        <Show when=move || rows().is_empty()>
            <p class="muted small empty">
                {move || {
                    if ctx.busy.get() {
                        "Loading\u{2026}"
                    } else if ctx.filter.get().trim().is_empty() {
                        "No hosts yet. Add one with New host."
                    } else {
                        "No hosts match."
                    }
                }}
            </p>
        </Show>
    }
}

#[component]
fn Details() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    move || match ctx.pane.get() {
        Pane::Empty => {
            let hint = match ctx.section.get_untracked() {
                Section::Credentials => "Choose a credential to edit it, or add a new one.",
                Section::Snippets => "Choose a snippet to edit it, or add a new one.",
                _ => "Choose a host to see its details.",
            };
            view! { <p class="muted">{hint}</p> }.into_any()
        }
        Pane::Dashboard => view! { <crate::dashboard::DashboardTable /> }.into_any(),
        Pane::Host(id) => view! { <HostDetails id=id /> }.into_any(),
        Pane::Metrics(id) => view! { <crate::dashboard::HostMetrics id=id /> }.into_any(),
        Pane::EditHost { id, folder } => view! { <HostEditor id=id folder=folder /> }.into_any(),
        Pane::EditFolder { id, parent } => {
            view! { <FolderEditor id=id parent=parent /> }.into_any()
        }
        Pane::Credential(id) => view! { <CredentialEditor id=id /> }.into_any(),
        Pane::Snippet(id) => view! { <SnippetEditor id=id /> }.into_any(),
        Pane::Workspace => view! { <WorkspacePane /> }.into_any(),
    }
}

#[component]
fn HostDetails(id: HostId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let details = move || {
        let ws = ctx.workspace_id()?;
        ctx.with_workspace(ws, |w| view::host_details(w, id))
            .flatten()
    };
    move || match details() {
        None => view! { <p class="muted">"This host was deleted."</p> }.into_any(),
        Some(d) => {
            let copy = move |what| move |_| ctx.copy(id, what);
            let field = |label: &'static str, value: String| {
                view! {
                    <dt>{label}</dt>
                    <dd>{value}</dd>
                }
            };
            let terminals = ctx.server.get().browser_terminals();
            let name = d.name.clone();
            let delete = move |_| {
                let Some(ws) = ctx.workspace_id() else { return };
                if !browser::confirm(&delete_text("host", &name)) {
                    return;
                }
                let here = ctx.pane.get_untracked();
                ctx.change(Change::Delete(ws, id.0), move |r| match r {
                    Ok(()) => ctx.move_from(here, Pane::Empty),
                    Err(e) => ctx.error.set(Some(format!("Not deleted: {e}."))),
                });
            };
            view! {
                <h2>{d.name.clone()}</h2>
                <dl>
                    {field("Address", address_text(&d.address, d.port))}
                    {field("Protocol", d.protocol.to_string())}
                    {(!d.folder_path.is_empty()).then(|| field("Folder", d.folder_path.clone()))}
                    {d.username.clone().map(|u| field("Username", u))}
                    {field("Signs in with", format!("{} ({})", d.sign_in, d.sign_in_from))}
                    {d.jump_host.clone().map(|j| field("Through", j))}
                    {(!d.host_keys.is_empty()).then(|| field("Host key", d.host_keys.join("\n")))}
                </dl>
                {(!terminals).then(|| view! {
                    <p class="muted small terminals-off">{crate::text::TERMINALS_OFF}</p>
                })}
                <div class="actions">
                    {(d.connectable && terminals).then(|| view! {
                        <button on:click=move |_| {
                            if let Some(ws) = ctx.workspace_id() {
                                open_host(ctx, ctx.terms, ws, id, Place::Here);
                            }
                        }>"Connect"</button>
                    })}
                    {(d.has_files && terminals).then(|| view! {
                        <button class="secondary" on:click=move |_| {
                            if let Some(ws) = ctx.workspace_id() {
                                crate::files::open_files(ctx, ctx.terms, ws, id, Place::Here);
                            }
                        }>"Files"</button>
                    })}
                    <button class="secondary" on:click=move |_| ctx.pane.set(Pane::Metrics(id))>
                        "Metrics"
                    </button>
                    <button class="secondary" on:click=move |_| ctx.pane.set(Pane::EditHost { id: Some(id), folder: None })>
                        "Edit"
                    </button>
                    <button class="secondary" on:click=copy(CopyWhat::Address)>"Copy address"</button>
                    {d.username.is_some().then(|| view! {
                        <button class="secondary" on:click=copy(CopyWhat::Username)>"Copy username"</button>
                    })}
                    {d.has_password.then(|| view! {
                        <button class="secondary" on:click=copy(CopyWhat::Password)>"Copy password"</button>
                    })}
                    {d.has_key.then(|| view! {
                        <button class="secondary" on:click=copy(CopyWhat::PrivateKey)>"Copy private key"</button>
                    })}
                    <span class="spacer"></span>
                    <button class="danger" on:click=delete>"Delete"</button>
                </div>
                <Show when=move || ctx.note.get().is_some()>
                    <p class="note" role="status">{move || ctx.note.get()}</p>
                </Show>
            }
            .into_any()
        }
    }
}
