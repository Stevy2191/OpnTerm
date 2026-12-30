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

use crate::terminal::{Bench, Questions, Terms};
use crate::text::{
    ServerState, clears, copied_note, rejected_text, status_text, unsynced_sign_out,
};
use leptos::prelude::*;
use opnterm_web_core::FetchTransport;
use opnterm_web_core::account::{SignInStep, WebAccount, finish_sign_in, start_sign_in};
use opnterm_web_core::browser;
use opnterm_web_core::cache::ItemCache;
use opnterm_web_core::connect::{PlanError, PlanFix};
use opnterm_web_core::core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_web_core::edit::Change;
use opnterm_web_core::lock::{AutoLock, CLIPBOARD_CLEAR_MS};
use opnterm_web_core::passkey::PasskeyRecord;
use opnterm_web_core::proto::hub::{HAND_OVER_MEANS, HAND_OVER_QUESTION};
use opnterm_web_core::proto::sharing::Invitation;
use opnterm_web_core::sync::{
    JoinToken, PendingAccountSetup, PendingSignIn, ServerClient, SyncError, check_server,
};
use opnterm_web_core::view::{self, CopyWhat, WorkspaceView};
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

/// Has the server set this browser's resume cookie (`HttpOnly`, so the
/// page never sees it), so a reload resumes the session locked instead of
/// signing out (#77). Without it a reload still works, from sign-in. With
/// `keep` ("Remember me", #78) the cookie outlives the browser for the
/// admin's period.
fn remember(shared: opnterm_web_core::sync::SharedSession, keep: bool) {
    leptos::task::spawn_local(async move {
        let _ = opnterm_web_core::sync::remember(&client(), &shared, keep).await;
    });
}

/// How many days "Remember me" lasts on this server; 0 when it is off or
/// the server predates it (the sign-in page then doesn't offer it).
fn remember_days(server: &ServerState) -> u32 {
    match server {
        ServerState::Ready(info) => info.remember_days.unwrap_or(0),
        _ => 0,
    }
}

/// On load: resumes this browser's session from its cookie, if it has one
/// and the page was not opened from an invitation.
async fn resume(ctx: Ctx) {
    if ctx.join.get_untracked().is_some() {
        ctx.starting.set(false);
        return;
    }
    // Neither screen shows until this is known, or sign-in, with its
    // passkey button, would flash by before the lock screen. A server that
    // takes long gets the sign-in screen, still waiting ("Signing in…").
    leptos::task::spawn_local(async move {
        browser::sleep_ms(8_000).await;
        ctx.starting.set(false);
    });
    ctx.busy.set(true);
    let res = opnterm_web_core::account::resume(&client(), client, &browser::origin()).await;
    if let Ok(Some(a)) = res {
        ctx.resumed(a).await;
    }
    ctx.starting.set(false);
    ctx.busy.set(false);
}

pub(crate) fn cache_key(user: uuid::Uuid) -> String {
    format!("items:{user}")
}

/// What is selected in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sel {
    Host(HostId),
    Folder(FolderId),
}

/// What the page shows when no session tab is shown. Editors are dialogs
/// over it (`Ctx::dialogs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pane {
    /// The Dashboard (the page's home).
    Empty,
    /// Every host the server checks, with its figures.
    Dashboard,
    /// A host's figures and graphs from the server's checks.
    Metrics(HostId),
    /// The Discovery tab: the server's network scans and inventory.
    Discovery,
    /// What runs and is kept on the server for this account (#76).
    Server,
    /// The shown workspace's script library (#18).
    Scripts,
    /// Scripts run on hosts from this browser, and new runs (#19).
    Runs,
    /// The account's notifications from the server (#111).
    Notices,
    /// The shown workspace's credentials: the list and the picked one (page 4).
    Credentials,
    /// Settings and About: the grouped pages with search (page 5).
    Settings,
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
    /// The first sign-in of the admin account the installer made: the
    /// master password is chosen now.
    ChooseMasterPassword,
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
    /// A temporary password was accepted: the master password is next.
    pub(crate) account_setup: StoredValue<Option<PendingAccountSetup>, LocalStorage>,
    pub(crate) autolock: StoredValue<AutoLock>,
    /// Lock as soon as the account is back (it was busy syncing).
    lock_when_back: StoredValue<bool>,
    /// Sign out as soon as the account is back.
    sign_out_when_back: StoredValue<bool>,
    pub(crate) screen: RwSignal<Screen>,
    /// The page has just opened and it is not known yet whether this
    /// browser is still signed in.
    starting: RwSignal<bool>,
    pub(crate) busy: RwSignal<bool>,
    pub(crate) error: RwSignal<Option<String>>,
    /// A button for the error showing now (the text it belongs to, so a
    /// later error never shows it): opens the host editor where the fix
    /// is.
    pub(crate) error_fix: RwSignal<Option<(String, WorkspaceId, PlanFix)>>,
    /// Why the workspaces are not handed to the server (#131), and whether
    /// the person said "Not now".
    pub(crate) hand_over: RwSignal<Option<(String, bool)>>,
    /// The tabs open before the page was refreshed, offered again (#150).
    pub(crate) reopen: RwSignal<Option<opnterm_web_core::open_tabs::SavedTabs>>,
    /// Invitations to shared workspaces waiting for an answer (#131).
    pub(crate) invitations: RwSignal<Vec<Invitation>>,
    /// Those the person said "Later" to: not asked about again by itself.
    pub(crate) later: StoredValue<HashSet<uuid::Uuid>>,
    pub(crate) asking_invitation: StoredValue<bool>,
    /// The question is open (or waits for another one to close).
    asking_hand_over: StoredValue<bool>,
    /// A short note in the status bar ("Address copied").
    pub(crate) note: RwSignal<Option<String>>,
    /// Shown on the sign-in screen (after a password reset).
    pub(crate) signin_note: RwSignal<Option<String>>,
    /// "Remember me" is ticked on the sign-in screen (#78).
    pub(crate) remember_me: RwSignal<bool>,
    pub(crate) email: RwSignal<String>,
    /// Bumped whenever the decrypted vault changes.
    pub(crate) rev: RwSignal<u64>,
    /// The workspace editors and new hosts act on (the one last used in
    /// the sidebar).
    pub(crate) workspace: RwSignal<Option<WorkspaceId>>,
    /// The sidebar's search.
    pub(crate) filter: RwSignal<String>,
    pub(crate) expanded: RwSignal<HashSet<FolderId>>,
    pub(crate) selected: RwSignal<Option<Sel>>,
    /// Hosts chosen together (Ctrl/Cmd-click, Shift-click, their tick
    /// boxes), all of one workspace; none: just `selected`.
    pub(crate) chosen: RwSignal<Option<(WorkspaceId, Vec<HostId>)>>,
    pub(crate) pane: RwSignal<Pane>,
    /// The open dialogs (editors), the newest on top.
    pub(crate) dialogs: RwSignal<Vec<crate::modal::Dialog>>,
    /// The host drawer is open (over the sessions; on a phone, over
    /// everything).
    pub(crate) side_open: RwSignal<bool>,
    /// The host drawer is kept open beside the page (not on a phone).
    pub(crate) side_pinned: RwSignal<bool>,
    /// The menu shows names, not only icons.
    pub(crate) menu_names: RwSignal<bool>,
    /// Who is signed in, for the account menu.
    pub(crate) me: RwSignal<Option<crate::nav::Me>>,
    /// The workspace the drawer shows, as kept in the browser ("all" on a
    /// older "all" falls back to the first; see `view::drawer_choice`).
    pub(crate) drawer_ws: RwSignal<Option<String>>,
    /// An open menu (right-click, or the account button).
    pub(crate) menu: RwSignal<Option<crate::frame::Menu>>,
    /// Counts sync requests, so only the latest one's timer syncs.
    sync_ticket: StoredValue<u32>,
    /// A password or key is on the clipboard; counts copies so only the
    /// latest one's timer clears it.
    secret_copies: RwSignal<u32>,
    secret_on_clipboard: RwSignal<bool>,
    /// The open terminals (here, not only in the context, so tasks that
    /// run outside a component can reach them).
    pub(crate) terms: Terms,
    /// A passkey set up in this browser.
    pub(crate) passkey: RwSignal<Option<PasskeyRecord>>,
    /// Passkey unlock with a sign-in passkey, set up in this browser (#91).
    pub(crate) device_unlock: RwSignal<Option<opnterm_web_core::device_unlock::DeviceUnlockRecord>>,
    /// Unlock with the account is on for the signed-in account (`None`:
    /// not asked yet).
    pub(crate) account_unlock: RwSignal<Option<bool>>,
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
    /// The person's own settings and the server's defaults (once fetched).
    pub(crate) prefs: RwSignal<Option<opnterm_web_core::proto::AccountPreferences>>,
    /// The hosts whose Metrics have a tab, in the order they were opened.
    pub(crate) metrics_tabs: RwSignal<Vec<HostId>>,
    /// The Discovery tab's state.
    pub(crate) disc: crate::discovery::Disc,
    /// The page Settings shows, the row a search hit asked to scroll to, and
    /// (on a phone) whether the list of pages is what shows.
    pub(crate) settings_at: RwSignal<opnterm_web_core::settings_page::SettingsPage>,
    pub(crate) settings_row: RwSignal<Option<String>>,
    pub(crate) settings_list: RwSignal<bool>,
    /// Admin recovery is on and this account is not enrolled: tell the
    /// person (then enroll).
    pub(crate) admin_notice: RwSignal<Option<opnterm_web_core::sync::AdminRecoveryNotice>>,
    /// The server's update check, as an admin last saw it (the version
    /// beside the OpnTerm name, and Settings, Server & updates).
    pub(crate) update: RwSignal<Option<opnterm_web_core::proto::UpdateStatus>>,
    /// What runs and is kept on the server for this account (#76).
    pub(crate) on_server: crate::server_page::OnServer,
    /// Hosts opened with quick connect (`user@host:port` in the search),
    /// not saved: their tabs' connections are planned from here.
    pub(crate) quick:
        RwSignal<std::collections::HashMap<HostId, opnterm_web_core::core::model::Host>>,
}

impl Ctx {
    /// Shows why `host` can't be opened, with the fix's button if there
    /// is one.
    pub(crate) fn plan_error(self, ws: WorkspaceId, e: &PlanError) {
        let text = e.to_string();
        self.error_fix.set(e.fix().map(|f| (text.clone(), ws, f)));
        self.error.set(Some(text));
    }

    /// The fix for the error showing now.
    fn fix_now(self) -> Option<(WorkspaceId, PlanFix)> {
        let error = self.error.get()?;
        self.error_fix
            .get()
            .filter(|(text, ..)| *text == error)
            .map(|(_, ws, f)| (ws, f))
    }

    /// Opens the host editor, whose first page has what `fix` names.
    fn open_fix(self, ws: WorkspaceId, fix: PlanFix) {
        self.error.set(None);
        crate::frame::open_in(
            self,
            ws,
            crate::modal::Dialog::Host {
                id: Some(fix.host()),
                folder: None,
            },
        );
    }

    fn new() -> Self {
        Ctx {
            account: StoredValue::new_local(None),
            shown: StoredValue::new_local(None),
            pending: StoredValue::new_local(None),
            account_setup: StoredValue::new_local(None),
            autolock: StoredValue::new({
                let mut l = AutoLock::new(browser::now_ms());
                l.idle_ms = f64::from(crate::look::lock_minutes()) * 60_000.0;
                l
            }),
            lock_when_back: StoredValue::new(false),
            sign_out_when_back: StoredValue::new(false),
            screen: RwSignal::new(Screen::SignIn),
            starting: RwSignal::new(true),
            busy: RwSignal::new(false),
            error: RwSignal::new(None),
            error_fix: RwSignal::new(None),
            hand_over: RwSignal::new(None),
            reopen: RwSignal::new(None),
            asking_hand_over: StoredValue::new(false),
            invitations: RwSignal::new(Vec::new()),
            later: StoredValue::new(HashSet::new()),
            asking_invitation: StoredValue::new(false),
            note: RwSignal::new(None),
            signin_note: RwSignal::new(None),
            remember_me: RwSignal::new(false),
            email: RwSignal::new(String::new()),
            rev: RwSignal::new(0),
            workspace: RwSignal::new(None),
            filter: RwSignal::new(String::new()),
            expanded: RwSignal::new(HashSet::new()),
            selected: RwSignal::new(None),
            chosen: RwSignal::new(None),
            pane: RwSignal::new(Pane::Empty),
            dialogs: RwSignal::new(Vec::new()),
            side_open: RwSignal::new(false),
            side_pinned: RwSignal::new(crate::nav::pinned_at_start()),
            menu_names: RwSignal::new(crate::nav::names_at_start()),
            me: RwSignal::new(None),
            drawer_ws: RwSignal::new(crate::frame::kept_drawer_choice()),
            menu: RwSignal::new(None),
            sync_ticket: StoredValue::new(0),
            secret_copies: RwSignal::new(0),
            secret_on_clipboard: RwSignal::new(false),
            terms: Terms::new(),
            passkey: RwSignal::new(None),
            device_unlock: RwSignal::new(None),
            account_unlock: RwSignal::new(None),
            server: RwSignal::new(ServerState::Checking),
            join: RwSignal::new(None),
            created: StoredValue::new_local(None),
            recovery: StoredValue::new_local(None),
            new_account: StoredValue::new(false),
            offer_two_factor: StoredValue::new(false),
            two_factor_open: RwSignal::new(false),
            prefs: RwSignal::new(None),
            settings_at: RwSignal::new(opnterm_web_core::settings_page::SettingsPage::General),
            settings_row: RwSignal::new(None),
            settings_list: RwSignal::new(false),
            metrics_tabs: RwSignal::new(Vec::new()),
            disc: crate::discovery::Disc::new(),
            on_server: crate::server_page::OnServer::new(),
            quick: RwSignal::new(std::collections::HashMap::new()),
            admin_notice: RwSignal::new(None),
            update: RwSignal::new(None),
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

    /// Whether the person's role allows changes in `ws` (#131), untracked.
    pub(crate) fn can_edit(&self, ws: WorkspaceId) -> bool {
        self.current_view().is_none_or(|v| v.can_edit(ws))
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
        self.me.set(None);
        self.metrics_tabs.set(Vec::new());
        self.disc.reset();
        self.on_server.clear();
        self.quick.set(std::collections::HashMap::new());
        self.dialogs.set(Vec::new());
        crate::modal::dismiss_question();
        self.selected.set(None);
        self.chosen.set(None);
        self.menu.set(None);
        self.filter.set(String::new());
        self.expanded.set(HashSet::new());
        self.note.set(None);
        self.hand_over.set(None);
        self.invitations.set(Vec::new());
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
        remember(shared.clone(), self.remember_me.get_untracked());
        crate::welcome::after_sign_in(self, shared);
        self.sync().await;
    }

    /// After a reload: this browser's session, resumed from its cookie,
    /// with the vault locked (#77). The stored items show once unlocked.
    async fn resumed(self, mut a: Account) {
        if let Some(c) = browser::load(&cache_key(a.user().id))
            .await
            .and_then(|j| ItemCache::from_json(&j, a.user().id))
        {
            a.use_cache(c);
        }
        crate::welcome::after_resume(self, a.shared()).await;
        // Someone started signing in meanwhile: theirs wins.
        if self.screen.get_untracked() != Screen::SignIn || self.account.with_value(Option::is_some)
        {
            return;
        }
        self.error.set(None);
        self.reset_view();
        self.account.set_value(Some(a));
        self.screen.set(Screen::Locked);
        self.rev.update(|r| *r += 1);
    }

    /// Signed in with a sign-in passkey (#70): the session, with the vault
    /// locked until the master password (or an unlock passkey) opens it.
    pub(crate) async fn passkey_signed_in(self, mut a: Account) {
        if let Some(c) = browser::load(&cache_key(a.user().id))
            .await
            .and_then(|j| ItemCache::from_json(&j, a.user().id))
        {
            a.use_cache(c);
        }
        self.signin_note.set(None);
        self.pending.set_value(None);
        self.error.set(None);
        self.reset_view();
        let shared = a.shared();
        self.account.set_value(Some(a));
        self.screen.set(Screen::Locked);
        self.rev.update(|r| *r += 1);
        remember(shared.clone(), self.remember_me.get_untracked());
        crate::welcome::after_resume(self, shared).await;
    }

    /// After unlocking: the vault again, and a sync.
    pub(crate) fn unlocked(self) {
        self.autolock
            .update_value(|l| l.activity(browser::now_ms()));
        self.screen.set(Screen::Vault);
        self.rev.update(|r| *r += 1);
        crate::welcome::after_unlock(self);
        leptos::task::spawn_local(self.sync());
        // This browser's runs, sent once to the account's history (#108).
        crate::runs::load(self);
        crate::run_book::kick(self);
        crate::notices::kick(self);
        crate::approvals::kick(self);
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
                // Locked meanwhile: the lock screen's own error stays.
                if self.screen.get_untracked() == Screen::Vault {
                    self.error
                        .set((!codes.is_empty()).then(|| rejected_text(&codes)));
                }
                self.hand_over.set(a.hand_over_note());
                let question = a.hand_over_question().map(str::to_string);
                let (told, invitations) = (a.take_told(), a.invitations().to_vec());
                self.put_back(a);
                if self.screen.get_untracked() == Screen::Vault {
                    self.after_shared(told, invitations);
                }
                if let Some(fp) = question {
                    leptos::task::spawn_local(self.ask_hand_over(fp));
                }
                crate::notices::kick(self);
                crate::approvals::kick(self);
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

    /// Asks whether to hand the workspaces to the server whose key has
    /// this fingerprint. The vault works meanwhile.
    async fn ask_hand_over(self, fingerprint: String) {
        if self.asking_hand_over.get_value() {
            return;
        }
        self.asking_hand_over.set_value(true);
        // Another question is answered first, not pushed aside.
        while crate::modal::asking() {
            browser::sleep_ms(300).await;
        }
        let yes = self.screen.get_untracked() == Screen::Vault
            && crate::modal::ask(
                crate::modal::Ask::new(
                    &format!("{HAND_OVER_QUESTION}{fingerprint}"),
                    HAND_OVER_MEANS,
                    "Hand over",
                    false,
                )
                .no("Not now")
                .careful(),
            )
            .await;
        self.asking_hand_over.set_value(false);
        // Locking closes the question: the next unlock asks again.
        if self.screen.get_untracked() != Screen::Vault {
            return;
        }
        let Some(mut a) = self.take_when_free().await else {
            return;
        };
        a.answer_hand_over(yes);
        self.hand_over.set(a.hand_over_note());
        self.put_back(a);
        if yes {
            self.sync().await;
        }
    }

    /// "Switch over…" after a "Not now".
    pub(crate) fn hand_over_again(self) {
        leptos::task::spawn_local(async move {
            let Some(mut a) = self.take_when_free().await else {
                return;
            };
            a.ask_hand_over_again();
            self.put_back(a);
            self.sync().await;
        });
    }

    pub(crate) fn lock(&self) {
        self.clear_clipboard_now();
        self.reset_view();
        crate::approvals::locked();
        crate::history::locked();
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
        // Open files with unsaved changes close (#157).
        if let Some((title, body)) = opnterm_web_core::core::code_text::unsaved_confirm_text(
            &self.terms.unsaved_files(),
            "Sign out",
        ) && !crate::modal::ask(crate::modal::Ask::new(&title, &body, "Sign out", true)).await
        {
            return;
        }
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
        if n > 0 {
            // Asked with the account back, so the page works meanwhile.
            self.busy.set(false);
            self.put_back(a);
            let yes = crate::modal::ask(crate::modal::Ask::new(
                "Sign out?",
                &unsynced_sign_out(n),
                "Sign out",
                true,
            ))
            .await;
            if !yes {
                return;
            }
            let Some(again) = self.take_when_free().await else {
                return;
            };
            a = again;
            self.busy.set(true);
        }
        // This browser's passkey unlock goes too, the server's part first.
        if let Some(rec) = self
            .device_unlock
            .get_untracked()
            .filter(|r| r.user == a.user().id)
        {
            let _ = a.device_unlock_remove(rec.id).await;
        }
        let _ = a.sign_out().await;
        self.busy.set(false);
        self.forget(a).await;
        // Signing out forgets this browser, passkeys included.
        crate::passkey::forget(self).await;
        crate::passkey::forget_device(self).await;
        // Unlock with the account stays on for the account: only this
        // page's note of it goes.
        self.account_unlock.set(None);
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

    /// Makes several changes at once (an import): all or none.
    pub(crate) fn change_all(
        self,
        changes: Vec<Change>,
        done: impl FnOnce(Result<(), String>) + 'static,
    ) {
        leptos::task::spawn_local(async move {
            let Some(mut a) = self.take_when_free().await else {
                done(Err("The page is busy. Try again.".into()));
                return;
            };
            let res = a.change_all(changes, browser::unix_ms());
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

    /// A host's Metrics, in its own tab (opened once per host).
    pub(crate) fn show_metrics(self, h: HostId) {
        self.metrics_tabs.update(|t| {
            if !t.contains(&h) {
                t.push(h);
            }
        });
        self.pane.set(Pane::Metrics(h));
        self.terms.show(None);
    }

    /// Closes a Metrics tab; the Dashboard shows if it was shown.
    pub(crate) fn close_metrics(self, h: HostId) {
        self.metrics_tabs.update(|t| t.retain(|x| *x != h));
        if self.pane.get_untracked() == Pane::Metrics(h) {
            self.pane.set(Pane::Dashboard);
        }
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
        self.terms.close_all(crate::server_page::net(self).as_ref());
        browser::remove(&cache_key(a.user().id)).await;
        crate::runs::forget(a.user().id).await;
        crate::notices::forget();
        crate::approvals::forget(a.user().id).await;
        crate::history::forget(a.user().id).await;
        crate::reopen::forget(self);
        drop(a);
        self.clear_clipboard_now();
        self.reset_view();
        self.workspace.set(None);
        crate::welcome::forget(self);
        self.screen.set(Screen::SignIn);
        self.rev.update(|r| *r += 1);
    }

    pub(crate) fn copy(&self, host: HostId, what: CopyWhat) {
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

/// The look follows the account's (#112): a look another device saved is
/// taken, the account's imported skins can be picked, and a look changed
/// here is saved for the account (unless this browser keeps its own).
fn follow_account_look(ctx: Ctx, look: crate::look::Look) {
    crate::look::on_publish(move |l| ctx.change(Change::Look(Box::new(l)), |_| {}));
    let synced = Memo::new(move |_| ctx.with_vault(|v| (v.look.clone(), v.skins.clone())));
    Effect::new(move |_| {
        let Some((l, skins)) = synced.get() else {
            return;
        };
        look.user_skins(&skins);
        if let Some(l) = l {
            look.take(&l);
        }
    });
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
    // Run history (#108): sent and read every minute while unlocked.
    crate::run_book::start(ctx);
    // Notifications (#111): read every minute while unlocked.
    crate::notices::start(ctx);
    // Approvals (#110): read every minute while unlocked.
    crate::approvals::start(ctx);
    crate::history::start(ctx);
    crate::reopen::start(ctx);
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

/// Closing the page ends its tabs' sessions on the server, as set (#116).
/// A page kept in the browser's back-forward cache isn't closed.
fn watch_page_close(ctx: Ctx) {
    window_event_listener(leptos::ev::pagehide, move |ev| {
        if ev.persisted() {
            return;
        }
        if let Some(net) = crate::server_page::net(ctx) {
            opnterm_web_core::server::end_on_unload(&net, &ctx.terms.ending_with_page());
        }
        crate::ending::flush_on_unload(ctx);
    });
}

#[component]
pub fn App() -> impl IntoView {
    let ctx = Ctx::new();
    provide_context(ctx);
    let terms = ctx.terms;
    provide_context(terms);
    let look = crate::look::Look::new();
    provide_context(look);
    follow_account_look(ctx, look);
    provide_context(crate::dashboard::Monitor::new());
    watch_activity(ctx);
    watch_page_close(ctx);
    watch_shortcuts(ctx);
    crate::commands::watch(ctx);
    watch_keyboard(ctx);
    leptos::task::spawn_local(crate::passkey::load(ctx));
    ctx.join.set(crate::join::token_from_address());
    leptos::task::spawn_local(resume(ctx));
    crate::join::watch_server(ctx);
    recheck_server(ctx);
    // The drawer is closed until asked for, unless it is pinned on a wider
    // screen (and again when the screen changes between them).
    Effect::new(move |_| {
        terms.phone.track();
        ctx.side_open.set(crate::frame::pinned(ctx));
    });
    crate::terminal::watch_sharing(terms);
    crate::welcome::keep_animation_choice(ctx);
    let in_vault = move || ctx.screen.get() == Screen::Vault;
    let wide = move || in_vault() && !terms.phone.get();
    let page_shown = move || in_vault() && terms.active.get().is_none();
    let terminal_shown = move || in_vault() && terms.active.get().is_some();
    view! {
        <div
            class="window"
            class:signed-in=in_vault
            class:phone=move || terms.phone.get()
            class:side-closed=move || !ctx.side_open.get()
            class:side-pinned=move || ctx.side_pinned.get() && !terms.phone.get()
            class:menu-named=move || ctx.menu_names.get()
        >
            <Show when=wide>
                <crate::frame::TitleBar />
            </Show>
            <div class="frame-body" class:hidden=move || !in_vault()>
            <Show when=wide>
                <crate::nav::Rail />
            </Show>
            <Show when=in_vault>
                <crate::frame::Sidebar />
            </Show>
            // A click in the tabs, sessions or status bar closes the drawer
            // over them (menus and dialogs are outside, and keep it open).
            <div
                class="main"
                on:mousedown=move |_| {
                    if !terms.phone.get_untracked() && ctx.side_open.get_untracked() {
                        crate::frame::close_drawer(ctx);
                    }
                }
            >
                <crate::frame::TabRow />
                <div class="content">
                    <Show when=move || ctx.error.get().is_some()>
                        <p class="banner err" role="alert">
                            {move || ctx.error.get()}
                            {move || ctx.fix_now().map(|(ws, fix)| view! {
                                <button
                                    type="button"
                                    class="secondary fix"
                                    on:click=move |_| ctx.open_fix(ws, fix)
                                >
                                    {fix.label()}
                                </button>
                            })}
                            <button
                                type="button"
                                class="link"
                                aria-label="Dismiss"
                                on:click=move |_| ctx.error.set(None)
                            >
                                "\u{d7}"
                            </button>
                        </p>
                    </Show>
                    {move || ctx.hand_over.get().map(|(note, again)| view! {
                        <p class="banner warn hand-over-note" role="status">
                            {note}
                            {again.then(|| view! {
                                <button
                                    type="button"
                                    class="secondary"
                                    on:click=move |_| ctx.hand_over_again()
                                >
                                    "Switch over\u{2026}"
                                </button>
                            })}
                        </p>
                    })}
                    <Show when=in_vault>
                        <crate::members::Invitations />
                        <crate::reopen::Reopen />
                    </Show>
                    <div class="work">
                        <Show when=page_shown>
                            <crate::frame::Page />
                        </Show>
                        // Mounted for as long as the tabs are open (locked too), so
                        // sessions and scrollback survive; shown only on their tab.
                        <div class="sessions" class:hidden=move || !terminal_shown()>
                            <crate::terminal::SharedStrip />
                            <crate::frame::HostStrip />
                            <Bench />
                        </div>
                        <Show when=move || terms.commands_shown()>
                            <crate::snippets::SnippetsPanel />
                        </Show>
                    </div>
                </div>
                <crate::frame::StatusBar />
            </div>
            </div>
            <Show when=move || !in_vault()>
                <div class="screen">
                    <TornEdge />
                    <div class="screen-side">
                    <div class="screen-brand">
                        <svg class="screen-mark" aria-hidden="true" viewBox="0 0 44 30">
                            <path d="M4 4 15 14 4 24" />
                            <path class="cursor" d="M22 25H38" />
                        </svg>
                        <span class="brand">"OpnTerm"</span>
                    </div>
                    <div class="screen-main">
                    // Sign-in and the lock screen show it under the password.
                    <Show when=move || {
                        !matches!(ctx.screen.get(), Screen::SignIn | Screen::Locked)
                    }>
                        <Refusal />
                    </Show>
                    {move || match ctx.screen.get() {
                        Screen::SignIn if ctx.starting.get() => view! {
                            // Shows only when it takes a while (style.css).
                            <p class="muted starting" role="status">"Connecting\u{2026}"</p>
                        }
                        .into_any(),
                        Screen::SignIn => view! { <SignIn /> }.into_any(),
                        Screen::Forgot => view! { <crate::recover::ForgotPassword /> }.into_any(),
                        Screen::Create => view! { <crate::join::CreateAccount /> }.into_any(),
                        Screen::Recovery => view! { <crate::join::RecoveryKey /> }.into_any(),
                        Screen::Code => view! { <Code /> }.into_any(),
                        Screen::TwoFactorSetup => view! { <crate::join::RequiredTwoFactor /> }.into_any(),
                        Screen::ChooseMasterPassword => {
                            view! { <crate::join::ChooseMasterPassword /> }.into_any()
                        }
                        Screen::Locked => view! { <Locked /> }.into_any(),
                        Screen::Vault => ().into_any(),
                    }}
                    </div>
                    <p class="muted small screen-note">
                        "Your master password never leaves this browser. "
                        <a
                            id="check-page"
                            href=crate::text::CHECK_PAGE_URL
                            target="_blank"
                            rel="noopener noreferrer"
                        >
                            "Check this page"
                        </a>
                        <br />
                        {format!("OpnTerm Web {}", opnterm_web_core::VERSION)}
                    </p>
                    </div>
                </div>
            </Show>
            <crate::modal::Dialogs />
            <crate::toast::Toast />
            <crate::approvals_view::WaitingBar />
            <crate::frame::MenuView />
            <Questions />
            <crate::join::TwoFactorDialog />
            <crate::recover::AdminRecoveryNoticeDialog />
        </div>
    }
}

/// Gives the keyboard back to the terminal on show when a click left it on
/// a button or on nothing (the Shared keyboard button, the gap between
/// panes), or when what had it is gone (a dialog closed), so typing goes
/// on (#132). Text fields, dialogs and menus keep it, and so does a button
/// reached with Tab. Not for touch, where it would open the on-screen
/// keyboard.
fn watch_keyboard(ctx: Ctx) {
    // After the page has acted on the click or key.
    let later = move |buttons: bool| {
        set_timeout(
            move || {
                if ctx.screen.get_untracked() == Screen::Vault && keyboard_is_idle(buttons) {
                    ctx.terms.focus_active();
                }
            },
            std::time::Duration::from_millis(0),
        );
    };
    window_event_listener(leptos::ev::click, move |ev| {
        use wasm_bindgen::JsCast;
        let touch = ev
            .dyn_ref::<web_sys::PointerEvent>()
            .is_some_and(|p| p.pointer_type() == "touch");
        // A button pressed with the keyboard clicks too, with no count.
        if ev.detail() > 0 && !touch {
            later(true);
        }
    });
    window_event_listener(leptos::ev::keyup, move |_| later(false));
}

/// Whether nothing on the page is using the keyboard: it is on the page
/// itself (or, with `buttons`, on a button), with no dialog or menu open
/// and no text selected to copy.
fn keyboard_is_idle(buttons: bool) -> bool {
    const HOLDS: &str = "[role=dialog], [role=alertdialog], [role=menu], .overlay, .menu-backdrop";
    let Some(window) = web_sys::window() else {
        return false;
    };
    let Some(doc) = window.document() else {
        return false;
    };
    let idle = doc.active_element().is_none_or(|e| {
        let tag = e.tag_name();
        tag == "BODY" || (buttons && tag == "BUTTON")
    });
    let selected = window
        .get_selection()
        .ok()
        .flatten()
        .is_some_and(|s| !s.is_collapsed());
    idle && !selected && doc.query_selector(HOLDS).ok().flatten().is_none()
}

/// Whether the keyboard is in a terminal.
fn in_terminal() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element())
        .is_some_and(|e| e.closest(".xterm").ok().flatten().is_some())
}

/// Whether the keyboard is in a text field (not a terminal).
fn in_field() -> bool {
    !in_terminal()
        && web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.active_element())
            .is_some_and(|e| matches!(e.tag_name().as_str(), "INPUT" | "TEXTAREA"))
}

/// The app's shortcuts, with Ctrl+Shift (or Cmd+Shift), as the app has them
/// on Linux and Windows: K opens the palette (as Ctrl+K outside a terminal), D and E split right and
/// down, [ and ] go to the previous and next tab, 0 shows the Dashboard,
/// comma opens Settings, B hides the sidebar, L locks; Ctrl+Alt+S shows the
/// Commands panel and Ctrl+Shift+Z opens the tab closed last again. Closing
/// a tab has none: browsers keep Ctrl+Shift+W.
fn watch_shortcuts(ctx: Ctx) {
    use opnterm_web_core::core::tabs::SplitDir;
    window_event_listener(leptos::ev::keydown, move |ev| {
        if ctx.screen.get_untracked() != Screen::Vault {
            return;
        }
        let mods = ev.ctrl_key() || ev.meta_key();
        let code = ev.code();
        // Ctrl+K: the palette, unless a terminal has the keyboard (where
        // Ctrl+K erases to the end of the line); Ctrl+Shift+K always.
        if mods && !ev.alt_key() && code == "KeyK" && (ev.shift_key() || !in_terminal()) {
            ev.prevent_default();
            crate::palette::open(ctx);
            return;
        }
        if mods && ev.alt_key() && !ev.shift_key() && code == "KeyS" {
            ev.prevent_default();
            ctx.terms.toggle_commands();
            return;
        }
        if !mods || !ev.shift_key() || ev.alt_key() {
            return;
        }
        // Over a dialog only the dialog's keys count.
        let dialog = !ctx.dialogs.get_untracked().is_empty();
        match code.as_str() {
            _ if dialog => return,
            // In a text field it is Redo.
            "KeyZ" if in_field() => return,
            "KeyZ" => crate::terminal::reopen_closed(ctx, ctx.terms),
            "KeyD" => crate::frame::split_active(ctx, SplitDir::Horizontal),
            "KeyE" => crate::frame::split_active(ctx, SplitDir::Vertical),
            "BracketLeft" => crate::frame::cycle_tab(ctx, -1),
            "BracketRight" => crate::frame::cycle_tab(ctx, 1),
            "Digit0" => {
                ctx.pane.set(Pane::Dashboard);
                ctx.terms.show(None);
            }
            "Comma" => ctx.settings_home(),
            "KeyB" => ctx.side_open.update(|o| *o = !*o),
            "KeyL" => ctx.lock(),
            _ => return,
        }
        ev.prevent_default();
    });
}

/// The moving torn edge beside the signed-out screens (`static/tear.js`).
#[component]
fn TornEdge() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    view! {
        <op-tear
            class="tear-art"
            attr:data-refused=move || ctx.error.get().is_some().then_some("")
        ></op-tear>
    }
}

/// Why signing in or unlocking did not work.
#[component]
fn Refusal() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    view! {
        <Show when=move || ctx.error.get().is_some()>
            <p class="banner err" role="alert">{move || ctx.error.get()}</p>
        </Show>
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
                Ok(SignInStep::NeedsMasterPassword(p)) => {
                    ctx.account_setup.set_value(Some(p));
                    ctx.screen.set(Screen::ChooseMasterPassword);
                }
                Err(e) => ctx.fail(&e),
            }
        });
    };
    let shown = RwSignal::new(false);
    view! {
        <section class="screen-panel">
            <div>
                <h1>"Sign in"</h1>
                <p
                    class="server-status"
                    class:err=move || matches!(server.get(), ServerState::Failed(_))
                    id="server-status"
                >
                    {move || status_text(&server.get())}
                </p>
            </div>
            <Show when=move || ctx.signin_note.get().is_some()>
                <p class="note" role="status" id="signin-note">{move || ctx.signin_note.get()}</p>
            </Show>
            <form on:submit=move |ev| {
                shown.set(false);
                submit(ev);
            }>
                <label>
                    "Email or user name"
                    <input
                        type="text"
                        id="signin-name"
                        autocomplete="username"
                        autocapitalize="none"
                        spellcheck="false"
                        required
                        prop:value=move || ctx.email.get()
                        on:input=move |ev| ctx.email.set(event_target_value(&ev))
                    />
                </label>
                <div class="password-field">
                    <label>
                        "Master password"
                        <input
                            type=move || if shown.get() { "text" } else { "password" }
                            autocomplete="current-password"
                            autocapitalize="none"
                            spellcheck="false"
                            required
                            node_ref=pw
                        />
                    </label>
                    <button
                        type="button"
                        class="ghost show-password"
                        aria-label=move || {
                            if shown.get() { "Hide master password" } else { "Show master password" }
                        }
                        // Keeps the cursor in the field.
                        on:mousedown=move |ev| ev.prevent_default()
                        on:click=move |_| shown.update(|s| *s = !*s)
                    >
                        {move || if shown.get() { "Hide" } else { "Show" }}
                    </button>
                </div>
                <Refusal />
                <button type="submit" class="primary wide" disabled=move || ctx.busy.get()>
                    {move || if ctx.busy.get() { "Signing in\u{2026}" } else { "Sign in" }}
                </button>
                <crate::passkey::SignInWithPasskey />
                <Show when=move || crate::join::can_create(ctx)>
                    <button
                        type="button"
                        class="secondary wide"
                        on:click=move |_| {
                            ctx.error.set(None);
                            ctx.screen.set(Screen::Create);
                        }
                    >
                        "Create an account"
                    </button>
                </Show>
                <div class="screen-foot">
                    <Show when=move || { remember_days(&server.get()) > 0 }>
                        <label class="check" title="This browser stays signed in, even after it is \
                                                    closed; the master password still unlocks the vault.">
                            <input
                                type="checkbox"
                                id="remember-me"
                                prop:checked=move || ctx.remember_me.get()
                                on:change=move |ev| ctx.remember_me.set(event_target_checked(&ev))
                            />
                            {move || match remember_days(&server.get()) {
                                1 => "Remember me for 1 day".to_string(),
                                n => format!("Remember me for {n} days"),
                            }}
                        </label>
                    </Show>
                    <span class="spacer"></span>
                    <button
                        type="button"
                        class="ghost"
                        on:click=move |_| {
                            ctx.error.set(None);
                            ctx.signin_note.set(None);
                            ctx.screen.set(Screen::Forgot);
                        }
                    >
                        "Forgot master password?"
                    </button>
                </div>
                <details class="first-time">
                    <summary>"First time here?"</summary>
                    <p class="caption">
                        "Just installed the server? Use the temporary password the installer \
                         printed; you choose your master password next."
                    </p>
                    <Show when=move || !crate::join::can_create(ctx)>
                        <p class="caption">"New to this server? Ask its admin for an invite link."</p>
                    </Show>
                    <p class="caption">
                        "A passkey from any passkey manager signs you in once you add it in \
                         Settings, Account and security. Your master password then unlocks the vault."
                    </p>
                </details>
            </form>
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
        <section class="screen-panel">
            <h1>"Two-factor sign-in"</h1>
            <p class="caption">"Enter the 6-digit code from your authenticator app, or a recovery code."</p>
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
                <div class="screen-foot">
                    <span class="spacer"></span>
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
                    <button type="submit" class="primary" disabled=move || ctx.busy.get()>"Continue"</button>
                </div>
            </form>
        </section>
    }
}

#[component]
fn Locked() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let look = expect_context::<crate::look::Look>();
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
        <section class="screen-panel">
            <h1>"Locked"</h1>
            <p class="caption locked-words">{move || look.word("vault_locked")}</p>
            <crate::passkey::UnlockWithPasskey />
            <form on:submit=submit>
                <label>
                    "Master password"
                    <input type="password" autocomplete="current-password" required node_ref=pw />
                </label>
                <Refusal />
                <div class="screen-foot">
                    <span class="spacer"></span>
                    <button type="submit" class="primary" disabled=move || ctx.busy.get()>
                        {move || if ctx.busy.get() { "Unlocking\u{2026}" } else { look.word("unlock") }}
                    </button>
                </div>
            </form>
        </section>
    }
}
