// SPDX-License-Identifier: GPL-3.0-or-later
//! A signed-in account in the browser: the session, the vault header, the
//! encrypted items and, while unlocked, the vault key and what it decrypts.
//!
//! Locking drops the key and every decrypted item; the session and the
//! ciphertext stay, so unlocking needs only the master password (one Argon2
//! run, no network). Nothing here is written to browser storage except the
//! ciphertext cache ([`ItemCache`]), which also holds changes made here
//! until the server has them ([`crate::edit`]).

use crate::cache::ItemCache;
use crate::edit::{Change, Live};
use crate::shared::{WebEnv, WebHome};
use crate::view::VaultView;
use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::repo::KnownHostEntry;
use opnterm_proto::UserInfo;
use opnterm_proto::sharing::{Invitation, SharedRow};
use opnterm_sync::hand_over::HandOver;
use opnterm_sync::hub_move::{HubNet, Move, MoveInput, MoveNet, MoveState, delete_workspace};
use opnterm_sync::{
    NetRequest, NetResponse, PendingAccountSetup, PendingSignIn, Round, RoundReport, ServerClient,
    SharedSession, SignInOutcome, SignedIn, SyncError, Transport, complete_totp, pull_items,
    push_items, sign_in, sign_in_with_keys, sign_out,
};
use opnterm_vault::{ServerKeys, UnlockedVault, VaultHeader};
use std::collections::HashMap;
use std::sync::Arc;

/// The name the server lists this session under (admins see it).
pub const DEVICE_NAME: &str = "Web browser";

/// Where this browser keeps the server sessions key it pinned for `user`
/// (in [`crate::browser::save`]; a public key, so not secret).
pub fn sessions_pin_name(user: uuid::Uuid) -> String {
    format!("sessions-key:{user}")
}

/// The stored pin (64 hex digits) as a key.
pub fn decode_pin(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub fn encode_pin(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// Asks the server about server sessions and compares its key with the
/// pin this browser keeps, pinning it the first time. `None`: the server
/// predates server sessions.
#[cfg(target_arch = "wasm32")]
pub async fn check_sessions_key<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<Option<opnterm_sync::pin::SessionsKeyView>, String> {
    let st = match opnterm_sync::server_sessions(client, shared).await {
        Ok(st) => st,
        Err(SyncError::Api(e)) if e.code == opnterm_proto::ErrorCode::NotFound => return Ok(None),
        Err(e) => return Err(e.user_message()),
    };
    let name = sessions_pin_name(shared.user().id);
    let pinned = crate::browser::load(&name)
        .await
        .and_then(|s| decode_pin(&s));
    let view = opnterm_sync::pin::sessions_key_view(pinned.as_ref(), &st);
    if let Some(key) = view.pin {
        crate::browser::save(&name, &encode_pin(&key)).await;
    }
    Ok(Some(view))
}

/// "Trust the new key": pins `key` for `user` in this browser.
#[cfg(target_arch = "wasm32")]
pub async fn trust_sessions_key(user: uuid::Uuid, key: &[u8; 32]) {
    crate::browser::save(&sessions_pin_name(user), &encode_pin(key)).await;
}

/// The sessions key this browser pinned for `user`.
#[cfg(target_arch = "wasm32")]
pub async fn pinned_sessions_key(user: uuid::Uuid) -> Option<[u8; 32]> {
    decode_pin(&crate::browser::load(&sessions_pin_name(user)).await?)
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    /// Outside a browser (tests) pins are kept in memory.
    static PINS: std::cell::RefCell<std::collections::HashMap<uuid::Uuid, [u8; 32]>> =
        std::cell::RefCell::default();
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn trust_sessions_key(user: uuid::Uuid, key: &[u8; 32]) {
    PINS.with(|p| p.borrow_mut().insert(user, *key));
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn pinned_sessions_key(user: uuid::Uuid) -> Option<[u8; 32]> {
    PINS.with(|p| p.borrow().get(&user).copied())
}

/// Where a sign-in got to.
pub enum SignInStep<T> {
    Done(Box<WebAccount<T>>),
    /// Ask for a code from the authenticator app (or a recovery code).
    NeedsCode(PendingSignIn),
    /// The server requires two-factor and the account has none yet: set it
    /// up now ([`crate::join::start_required_two_factor`]).
    NeedsTwoFactorSetup(PendingSignIn),
    /// The temporary password of an account the installer made: choose the
    /// master password ([`crate::join::finish_account_setup`]).
    NeedsMasterPassword(PendingAccountSetup),
}

/// Signs in with the email or user name and master password (prelogin, one Argon2 run,
/// login, vault header). `client` is for the steps before the account
/// exists; the account gets its own.
pub async fn start_sign_in<T: Transport>(
    client: &ServerClient<T>,
    account_client: impl FnOnce() -> ServerClient<T>,
    email: &str,
    password: &str,
    server_url: &str,
) -> Result<SignInStep<T>, SyncError> {
    Ok(match sign_in(client, email, password, DEVICE_NAME).await? {
        SignInOutcome::SignedIn(s) => {
            SignInStep::Done(Box::new(WebAccount::new(account_client(), s, server_url)))
        }
        SignInOutcome::TotpRequired(p) => SignInStep::NeedsCode(p),
        SignInOutcome::TotpSetupRequired(p) => SignInStep::NeedsTwoFactorSetup(p),
        SignInOutcome::AccountSetupRequired(p) => SignInStep::NeedsMasterPassword(p),
    })
}

/// Signs in with keys a passkey gave back ([`crate::passkey`]), with no
/// Argon2 run. Two-factor still applies.
pub async fn start_sign_in_with_keys<T: Transport>(
    client: &ServerClient<T>,
    account_client: impl FnOnce() -> ServerClient<T>,
    record: &crate::passkey::PasskeyRecord,
    keys: ServerKeys,
    server_url: &str,
) -> Result<SignInStep<T>, SyncError> {
    let salt = record
        .salt()
        .ok_or_else(|| SyncError::Protocol("the passkey record has no salt".into()))?;
    let out = sign_in_with_keys(client, &record.email, keys, salt, record.kdf, DEVICE_NAME).await?;
    Ok(match out {
        SignInOutcome::SignedIn(s) => {
            SignInStep::Done(Box::new(WebAccount::new(account_client(), s, server_url)))
        }
        SignInOutcome::TotpRequired(p) => SignInStep::NeedsCode(p),
        SignInOutcome::TotpSetupRequired(p) => SignInStep::NeedsTwoFactorSetup(p),
        SignInOutcome::AccountSetupRequired(p) => SignInStep::NeedsMasterPassword(p),
    })
}

/// Signs in with a sign-in passkey's answer (#70): signed in, and locked
/// until the master password (or this browser's unlock passkey) opens the
/// vault. No code is asked: the passkey counts as two factors.
/// `device_unlock`: this browser's passkey unlock (#91), if it has one;
/// the server's part of it comes back when this passkey set it up. Also
/// what opens the vault when the account turned on unlocking with the
/// account.
#[allow(clippy::type_complexity)]
pub async fn passkey_sign_in<T: Transport>(
    client: &ServerClient<T>,
    account_client: impl FnOnce() -> ServerClient<T>,
    answer: opnterm_sync::passkey::PasskeyAssertion,
    device_unlock: Option<uuid::Uuid>,
    server_url: &str,
) -> Result<
    (
        Box<WebAccount<T>>,
        Option<zeroize::Zeroizing<Vec<u8>>>,
        Option<opnterm_proto::AccountUnlockSecret>,
    ),
    SyncError,
> {
    let out =
        opnterm_sync::passkey::passkey_sign_in(client, answer, DEVICE_NAME, device_unlock).await?;
    Ok((
        Box::new(WebAccount::locked(
            account_client(),
            out.session,
            out.header,
            server_url,
        )),
        out.device_unlock_secret,
        out.account_unlock,
    ))
}

/// Finishes a sign-in with a code. A refused code gives the pending
/// sign-in back (try again); `None` means start over.
pub async fn finish_sign_in<T: Transport>(
    client: ServerClient<T>,
    pending: PendingSignIn,
    code: &str,
    server_url: &str,
) -> Result<Box<WebAccount<T>>, (SyncError, Option<PendingSignIn>)> {
    let s = complete_totp(&client, pending, code).await?;
    Ok(Box::new(WebAccount::new(client, s, server_url)))
}

/// After a reload: the account of this browser's resume cookie, signed in
/// but locked (the page asks for the master password or a passkey).
/// `None`: nothing to resume, so the page shows sign-in. `client` asks the
/// server; the account gets its own.
pub async fn resume<T: Transport>(
    client: &ServerClient<T>,
    account_client: impl FnOnce() -> ServerClient<T>,
    server_url: &str,
) -> Result<Option<Box<WebAccount<T>>>, SyncError> {
    Ok(opnterm_sync::resume_from_cookie(client)
        .await?
        .map(|(session, header)| {
            Box::new(WebAccount::locked(
                account_client(),
                session,
                header,
                server_url,
            ))
        }))
}

pub struct WebAccount<T> {
    client: ServerClient<T>,
    shared: SharedSession,
    header: VaultHeader,
    vault: Option<UnlockedVault>,
    cache: ItemCache,
    /// Shared, so the page can keep showing it while a sync has the
    /// account.
    view: Arc<VaultView>,
    server_url: String,
    /// Handing the workspaces to the server (#131).
    hand_over: HandOver,
    /// Invitations to shared workspaces, as of the last sync.
    invitations: Vec<Invitation>,
    /// What to tell the person after a sync ([`Self::take_told`]).
    told: Vec<String>,
}

impl<T: Transport> WebAccount<T> {
    pub(crate) fn new(client: ServerClient<T>, s: SignedIn, server_url: &str) -> Self {
        let user = s.session.user.id;
        let mut hand_over = HandOver::default();
        hand_over.on_unlock(AccountId(user));
        WebAccount {
            hand_over,
            invitations: Vec::new(),
            told: Vec::new(),
            client,
            shared: SharedSession::new(s.session),
            header: s.header,
            vault: Some(s.vault),
            cache: ItemCache::new(user),
            view: Arc::default(),
            server_url: server_url.to_string(),
        }
    }

    /// Signed in, vault locked: a resumed session ([`resume`]).
    fn locked(
        client: ServerClient<T>,
        session: opnterm_sync::Session,
        header: VaultHeader,
        server_url: &str,
    ) -> Self {
        let user = session.user.id;
        WebAccount {
            hand_over: HandOver::default(),
            invitations: Vec::new(),
            told: Vec::new(),
            client,
            shared: SharedSession::new(session),
            header,
            vault: None,
            cache: ItemCache::new(user),
            view: Arc::default(),
            server_url: server_url.to_string(),
        }
    }

    /// The server API, for calls this type does not wrap.
    pub fn client(&self) -> &ServerClient<T> {
        &self.client
    }

    pub fn user(&self) -> UserInfo {
        self.shared.user()
    }

    /// The session, for calls made alongside this account (relay tickets).
    pub fn shared(&self) -> SharedSession {
        self.shared.clone()
    }

    /// A second handle to the account key, for calls made alongside this
    /// account that seal with it (run history, #108). `None` while locked.
    pub fn vault_handle(&self) -> Option<UnlockedVault> {
        self.vault.as_ref().map(UnlockedVault::duplicate)
    }

    /// The server ended this session (signed out elsewhere, disabled).
    pub fn is_signed_out(&self) -> bool {
        self.shared.is_signed_out()
    }

    pub fn is_locked(&self) -> bool {
        self.vault.is_none()
    }

    /// Seals `plaintext` with the account key, bound to `id`, as text to
    /// keep on this device only (the run history, #19); `None` while
    /// locked.
    pub fn seal_local(&self, id: uuid::Uuid, plaintext: &str) -> Option<String> {
        let v = self.vault.as_ref()?;
        serde_json::to_string(&opnterm_proto::B64(v.encrypt_item(
            id,
            0,
            plaintext.as_bytes(),
        )))
        .ok()
    }

    /// Opens what [`Self::seal_local`] sealed under `id`; `None` while
    /// locked or when it does not open.
    pub fn open_local(&self, id: uuid::Uuid, sealed: &str) -> Option<zeroize::Zeroizing<String>> {
        let v = self.vault.as_ref()?;
        let b: opnterm_proto::B64 = serde_json::from_str(sealed).ok()?;
        let plain = v.decrypt_item(id, 0, &b.0).ok()?;
        String::from_utf8(plain).ok().map(zeroize::Zeroizing::new)
    }

    /// The decrypted vault; empty while locked.
    pub fn view(&self) -> &VaultView {
        &self.view
    }

    /// The decrypted vault, for the page to hold on to (dropped when the
    /// vault locks).
    pub fn shared_view(&self) -> Arc<VaultView> {
        self.view.clone()
    }

    /// The encrypted items, to keep in browser storage.
    pub fn cache(&self) -> &ItemCache {
        &self.cache
    }

    /// Starts from items kept from an earlier visit (ignored if they belong
    /// to another account), so the next sync pulls only what changed.
    pub fn use_cache(&mut self, cache: ItemCache) {
        if cache.user == self.cache.user
            && (cache.revision > self.cache.revision || !cache.pending.is_empty())
        {
            self.cache = cache;
            self.redecrypt();
        }
    }

    /// Forgets the vault key and everything decrypted with it.
    pub fn lock(&mut self) {
        self.vault = None;
        self.view = Arc::default();
        self.invitations.clear();
        self.hand_over.on_lock(AccountId(self.user().id));
    }

    /// The account's vault header (for setting up a passkey).
    pub fn header(&self) -> &VaultHeader {
        &self.header
    }

    /// Unlocks with keys a passkey gave back, on this device only.
    pub fn unlock_with_keys(&mut self, keys: &ServerKeys) -> Result<(), SyncError> {
        let vault = self
            .header
            .unlock_with_server_keys(keys)
            .map_err(|_| SyncError::PasswordChangedElsewhere)?;
        self.opened(vault);
        Ok(())
    }

    fn opened(&mut self, vault: UnlockedVault) {
        self.vault = Some(vault);
        self.hand_over.on_unlock(AccountId(self.user().id));
        self.redecrypt();
    }

    /// Unlocks with the master password, on this device only.
    pub fn unlock(&mut self, password: &str) -> Result<(), SyncError> {
        let vault = self.header.unlock(password)?;
        self.opened(vault);
        Ok(())
    }

    fn redecrypt(&mut self) {
        if let Some(v) = &self.vault {
            self.view = Arc::new(VaultView::decrypt(v, &self.cache, &self.server_url));
        }
    }

    /// Changes made here that the server does not have yet.
    pub fn unsynced(&self) -> usize {
        self.cache.pending.len()
    }

    /// Makes a change (shown at once; [`Self::sync`] sends it). Needs the
    /// vault unlocked. The error is in plain words.
    pub fn change(&mut self, change: Change, now_ms: i64) -> Result<(), String> {
        let vault = self.vault.as_ref().ok_or("the vault is locked")?;
        crate::edit::apply(&mut self.cache, vault, &self.view, change, now_ms)?;
        self.redecrypt();
        Ok(())
    }

    /// Makes several changes at once (an import): all of them, or none if
    /// one is refused. A new workspace among them can hold the ones after
    /// it.
    pub fn change_all(&mut self, changes: Vec<Change>, now_ms: i64) -> Result<(), String> {
        let vault = self.vault.as_ref().ok_or("the vault is locked")?;
        let before = self.cache.clone();
        let mut view = self.view.clone();
        for change in changes {
            let new_ws = matches!(change, Change::NewWorkspace(..));
            if let Err(e) = crate::edit::apply(&mut self.cache, vault, &view, change, now_ms) {
                self.cache = before;
                return Err(e);
            }
            if new_ws {
                view = Arc::new(VaultView::decrypt(vault, &self.cache, &self.server_url));
            }
        }
        self.redecrypt();
        Ok(())
    }

    /// Invitations to shared workspaces waiting for an answer.
    pub fn invitations(&self) -> &[Invitation] {
        &self.invitations
    }

    /// One was answered on this page: not shown again before the next sync.
    pub fn answered_invitation(&mut self, id: uuid::Uuid) {
        self.invitations.retain(|i| i.id != id);
    }

    /// What the last syncs have to tell: shared workspaces that are gone.
    pub fn take_told(&mut self) -> Vec<String> {
        std::mem::take(&mut self.told)
    }

    /// Hand the workspaces to this server? The fingerprint to ask about,
    /// after [`Self::sync`]; [`Self::answer_hand_over`] settles it.
    pub fn hand_over_question(&self) -> Option<&str> {
        self.hand_over.question(AccountId(self.user().id))
    }

    /// The answer; after a yes the next sync hands them over.
    pub fn answer_hand_over(&mut self, yes: bool) {
        let a = AccountId(self.user().id);
        if yes {
            self.hand_over.agree(a);
        } else {
            self.hand_over.decline(a);
        }
    }

    /// Takes "Not now" back: the next sync asks again.
    pub fn ask_hand_over_again(&mut self) {
        self.hand_over.ask_again(AccountId(self.user().id));
    }

    /// Why the workspaces are not handed over, and whether the person said
    /// "Not now".
    pub fn hand_over_note(&self) -> Option<(String, bool)> {
        let a = AccountId(self.user().id);
        Some((
            self.hand_over.note(a)?.to_string(),
            self.hand_over.declined(a),
        ))
    }

    /// Before a round: hands over what the server has no key of, once the
    /// person agreed. Keys made here come back with the round's pull.
    async fn hand_over_first(&mut self) -> Result<(), SyncError> {
        let Some(vault) = self.vault.as_ref() else {
            return Ok(());
        };
        let user = self.shared.user().id;
        let a = AccountId(user);
        // The server has the shared ones already.
        let server_workspaces: Vec<WorkspaceId> = (self.view.workspaces.iter())
            .map(|w| w.id())
            .filter(|ws| !self.cache.shared.contains_key(&ws.0))
            .collect();
        let keys: HashMap<_, _> = self.cache.workspace_keys(vault).into_iter().collect();
        let unregistered = server_workspaces.iter().any(|w| !keys.contains_key(w));
        if !self.hand_over.due(a, unregistered) {
            return Ok(());
        }
        let mut m = Move::new(MoveInput {
            user,
            pinned: pinned_sessions_key(user).await,
            server_workspaces,
            keys,
        });
        let net = HubNet {
            client: &self.client,
            shared: &self.shared,
        };
        let ended: Result<_, SyncError> = async {
            loop {
                match m.next(vault)? {
                    MoveState::Send(r) => m.handle(vault, net.send(r).await?)?,
                    MoveState::NeedsConfirm { fingerprint } => {
                        match self.hand_over.answer(a, &fingerprint) {
                            Some(yes) => m.confirm(yes),
                            None => return Ok(None),
                        }
                    }
                    MoveState::Finished(r) => return Ok(Some(r)),
                }
            }
        }
        .await;
        match ended {
            Ok(None) => Ok(()),
            Ok(Some(r)) => {
                if let Some(pin) = &r.pin {
                    trust_sessions_key(user, pin).await;
                }
                self.hand_over.finished(a, &r);
                Ok(())
            }
            Err(e) if self.hand_over.failed(a, &e) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// After a round: the server removes what is left of deleted
    /// workspaces (`known`: those there might be a deletion of).
    async fn remove_deleted(&mut self, known: Vec<uuid::Uuid>) {
        let Some(vault) = self.vault.as_ref() else {
            return;
        };
        for ws in known {
            if self.cache.workspace_deleted(vault, ws) {
                self.cache.removing.insert(ws);
            }
        }
        for ws in self.cache.removing.clone() {
            match delete_workspace(&self.client, &self.shared, ws).await {
                Ok(()) => self.cache.workspace_removed(ws),
                // It never knew it, or forgot it already.
                Err(SyncError::Api(e)) if e.code == opnterm_proto::ErrorCode::NotFound => {
                    self.cache.workspace_removed(ws)
                }
                // With the next sync.
                Err(_) => {}
            }
        }
    }

    /// One sync round, as the apps run it: pull every item stored since
    /// the last one (merging into changes made here), then push those
    /// changes. While locked it only pulls, and not at all with changes
    /// waiting (they need the key to merge). A server that went back to
    /// older data (an update undone, a backup restored) is followed without
    /// asking: this page is that server's own, and keeps nothing it lacks.
    pub async fn sync(&mut self) -> Result<RoundReport, SyncError> {
        let before = self.cache.pending.len();
        let mut report = self.sync_once().await?;
        // A key it fetched for a shared workspace, to store for the
        // account's other devices.
        if before == 0 && !self.cache.pending.is_empty() && !self.is_locked() {
            report.add(self.sync_once().await?);
        }
        Ok(report)
    }

    async fn sync_once(&mut self) -> Result<RoundReport, SyncError> {
        let (shared, follow) = match self.list_shared(false).await {
            Err(SyncError::ServerWentBack { .. }) => (self.list_shared(true).await?, true),
            r => (r?, false),
        };
        self.hand_over_first().await?;
        let known: Vec<uuid::Uuid> = (self.view.workspaces.iter().map(|w| w.id().0))
            .chain(self.cache.pending.values().filter_map(|i| i.workspace))
            .filter(|ws| !self.cache.shared.contains_key(ws))
            .collect();
        let Some(vault) = self.vault.as_ref() else {
            if self.cache.pending.is_empty() {
                self.pull_locked().await?;
            }
            return Ok(RoundReport::default());
        };
        let mut round = if follow {
            Round::following()
        } else {
            Round::new()
        };
        let mut live = Live {
            cache: &mut self.cache,
            vault,
        };
        while let Some(req) = round.next(&mut live, vault)? {
            let resp = match req {
                NetRequest::Pull { since } => {
                    NetResponse::Pull(pull_items(&self.client, &self.shared, since).await?)
                }
                NetRequest::Push(r) => {
                    NetResponse::Push(push_items(&self.client, &self.shared, &r).await?)
                }
            };
            match round.handle(&mut live, vault, resp) {
                Err(SyncError::ServerWentBack { .. }) => round = Round::following(),
                r => r?,
            }
        }
        let mut report = round.into_report();
        self.remove_deleted(known).await;
        let done = self.sync_shared(&shared, follow, &mut report).await;
        self.redecrypt();
        done?;
        Ok(report)
    }

    /// Runs `f` with the shared workspaces' part of a sync; nothing while
    /// locked.
    async fn with_shared<R: Default>(
        &mut self,
        f: impl AsyncFnOnce(&mut WebEnv<'_, T>) -> Result<R, SyncError>,
    ) -> Result<R, SyncError> {
        let user = self.shared.user().id;
        let pinned = pinned_sessions_key(user).await;
        let Some(vault) = self.vault.as_ref() else {
            return Ok(R::default());
        };
        f(&mut WebEnv {
            client: &self.client,
            session: &self.shared,
            home: WebHome {
                cache: &mut self.cache,
                vault,
                view: &self.view,
                user,
                pinned,
                invitations: &mut self.invitations,
                told: &mut self.told,
                now_ms: opnterm_sync::unix_now() as i64 * 1000,
            },
        })
        .await
    }

    /// Which shared workspaces there are, and what is gone, before a round.
    async fn list_shared(&mut self, follow: bool) -> Result<Vec<SharedRow>, SyncError> {
        let had: Vec<_> = self.cache.shared.keys().copied().collect();
        let rows = self
            .with_shared(async |env| opnterm_sync::shared::listed(env, follow).await)
            .await?;
        // What is gone must not look like a workspace of its own to hand over.
        if had.iter().any(|ws| !self.cache.shared.contains_key(ws)) {
            self.redecrypt();
        }
        Ok(rows.unwrap_or_default())
    }

    /// The shared workspaces' rounds, after the account's.
    async fn sync_shared(
        &mut self,
        rows: &[SharedRow],
        follow: bool,
        report: &mut RoundReport,
    ) -> Result<(), SyncError> {
        self.with_shared(async |env| opnterm_sync::shared::rounds(env, rows, follow, report).await)
            .await
    }

    /// Pulls without the key: only ciphertext changes.
    async fn pull_locked(&mut self) -> Result<(), SyncError> {
        let mut fresh = self.cache.clone();
        loop {
            let page = pull_items(&self.client, &self.shared, fresh.revision).await?;
            let told = page.rolled_back.as_ref();
            let back = page.server_revision < fresh.revision.max(fresh.rollback.seen)
                || told.is_some_and(|r| fresh.rollback.is_new(&r.id, r.at));
            if fresh.revision > 0 && back {
                fresh = ItemCache::new(fresh.user);
                fresh.rollback.id = told.map(|r| r.id.clone());
                continue;
            }
            if fresh.rollback.id.is_none() {
                fresh.rollback.id = told.map(|r| r.id.clone());
            }
            if !fresh.apply_page(&page)? {
                break;
            }
        }
        self.cache = fresh;
        Ok(())
    }

    /// Saves a host key the user trusted (on first connection) for every
    /// device, as the apps do: a new known-host item, synced now. Needs the
    /// vault unlocked. The error is in plain words.
    pub async fn save_known_host(
        &mut self,
        workspace: WorkspaceId,
        entry: &KnownHostEntry,
        now_ms: i64,
    ) -> Result<(), String> {
        let already = self
            .view
            .workspace(workspace)
            .is_some_and(|w| w.known_hosts.iter().any(|k| same_key(k, entry)));
        if already {
            return Ok(());
        }
        self.change(Change::KnownHost(workspace, entry.clone()), now_ms)?;
        let report = self.sync().await.map_err(|e| e.user_message())?;
        match report.rejected.first() {
            Some((_, code)) => Err(format!("the server did not store it ({code:?})")),
            None => Ok(()),
        }
    }

    /// Starts two-factor set-up for this account: the master password is
    /// checked in this tab first (one Argon2 run). Returns the secret and
    /// the `otpauth://` link for the QR code.
    pub async fn start_two_factor(
        &self,
        password: &str,
    ) -> Result<opnterm_proto::TotpSetupResponse, SyncError> {
        opnterm_sync::start_two_factor(&self.client, &self.shared, &self.header, password).await
    }

    /// Confirms two-factor set-up with a code from the authenticator app;
    /// returns the one-time recovery codes (show them once).
    pub async fn confirm_two_factor(&self, code: &str) -> Result<Vec<String>, SyncError> {
        opnterm_sync::confirm_two_factor(&self.client, &self.shared, code).await
    }

    /// Changes the master password: checked in this tab against the
    /// account's header, the vault key sealed under the new one (two Argon2
    /// runs, both here), then sent in one request. The server never sees
    /// either password, and ends the account's other sessions. Keys a
    /// passkey kept for the old password no longer work.
    pub async fn change_password(&mut self, current: &str, new: &str) -> Result<(), SyncError> {
        let header =
            opnterm_sync::change_password(&self.client, &self.shared, &self.header, current, new)
                .await?;
        self.header = header;
        Ok(())
    }

    /// The account's sign-in passkeys (#70).
    pub async fn passkeys(&self) -> Result<Vec<opnterm_proto::PasskeyInfo>, SyncError> {
        opnterm_sync::passkey::passkeys(&self.client, &self.shared).await
    }

    /// What the browser needs to make a sign-in passkey, after the master
    /// password is checked in this tab.
    pub async fn add_passkey_start(
        &self,
        password: &str,
    ) -> Result<opnterm_proto::PasskeyCreateOptions, SyncError> {
        opnterm_sync::passkey::add_passkey_start(&self.client, &self.shared, &self.header, password)
            .await
    }

    /// Adds the passkey the browser made.
    pub async fn add_passkey(
        &self,
        password: &str,
        name: &str,
        passkey: opnterm_sync::passkey::NewPasskey,
    ) -> Result<Vec<opnterm_proto::PasskeyInfo>, SyncError> {
        opnterm_sync::passkey::add_passkey(
            &self.client,
            &self.shared,
            &self.header,
            password,
            name,
            passkey,
        )
        .await
    }

    pub async fn remove_passkey(
        &self,
        id: uuid::Uuid,
    ) -> Result<Vec<opnterm_proto::PasskeyInfo>, SyncError> {
        opnterm_sync::passkey::remove_passkey(&self.client, &self.shared, id).await
    }

    /// The challenge for a sign-in passkey's answer that sets up or opens
    /// this browser's passkey unlock (#91).
    pub async fn device_unlock_start(
        &self,
    ) -> Result<opnterm_proto::PasskeyLoginOptions, SyncError> {
        opnterm_sync::passkey::device_unlock_start(&self.client, &self.shared).await
    }

    /// Sets up passkey unlock in this browser: `keys` from the master
    /// password ([`crate::passkey::keys_for`]). The id and the server's
    /// part.
    pub async fn device_unlock_enroll(
        &self,
        keys: &opnterm_vault::ServerKeys,
        answer: opnterm_sync::passkey::PasskeyAssertion,
    ) -> Result<(uuid::Uuid, zeroize::Zeroizing<Vec<u8>>), SyncError> {
        opnterm_sync::passkey::device_unlock_enroll(&self.client, &self.shared, keys, answer).await
    }

    /// The server's part of this browser's passkey unlock, on the lock
    /// screen.
    pub async fn device_unlock_open(
        &self,
        id: uuid::Uuid,
        answer: opnterm_sync::passkey::PasskeyAssertion,
    ) -> Result<zeroize::Zeroizing<Vec<u8>>, SyncError> {
        opnterm_sync::passkey::device_unlock_open(&self.client, &self.shared, id, answer).await
    }

    pub async fn device_unlock_remove(&self, id: uuid::Uuid) -> Result<(), SyncError> {
        opnterm_sync::passkey::device_unlock_remove(&self.client, &self.shared, id).await
    }

    /// Whether unlocking with the account is on for it.
    pub async fn account_unlock_status(
        &self,
    ) -> Result<opnterm_proto::AccountUnlockStatus, SyncError> {
        opnterm_sync::passkey::account_unlock_status(&self.client, &self.shared).await
    }

    /// Turns unlocking with the account on with the master password's
    /// `keys`; `part` is 32 random bytes.
    pub async fn account_unlock_enroll(
        &self,
        keys: &opnterm_vault::ServerKeys,
        part: &[u8],
    ) -> Result<opnterm_proto::AccountUnlockStatus, SyncError> {
        let user = self.user().id;
        opnterm_sync::passkey::account_unlock_enroll(&self.client, &self.shared, &user, keys, part)
            .await
    }

    /// The vault's keys, with a sign-in passkey's answer (lock screen).
    pub async fn account_unlock_open(
        &self,
        answer: opnterm_sync::passkey::PasskeyAssertion,
    ) -> Result<opnterm_vault::ServerKeys, SyncError> {
        let secret =
            opnterm_sync::passkey::account_unlock_open(&self.client, &self.shared, answer).await?;
        opnterm_sync::passkey::account_unlock_keys(&secret, &self.user().id)
    }

    pub async fn account_unlock_remove(&self) -> Result<(), SyncError> {
        opnterm_sync::passkey::account_unlock_remove(&self.client, &self.shared).await
    }

    /// Turns two-factor sign-in off: the master password is checked in this
    /// tab, then the server wants a current code too.
    pub async fn disable_two_factor(&self, password: &str, code: &str) -> Result<(), SyncError> {
        opnterm_sync::disable_two_factor(&self.client, &self.shared, &self.header, password, code)
            .await
    }

    fn unlocked(&self) -> Result<&UnlockedVault, SyncError> {
        self.vault
            .as_ref()
            .ok_or_else(|| SyncError::Protocol("unlock the vault first".into()))
    }

    /// Admin recovery: `Some` when the person must be told (it is on and
    /// this account is not enrolled yet).
    pub async fn admin_recovery_notice(
        &self,
    ) -> Result<Option<opnterm_sync::AdminRecoveryNotice>, SyncError> {
        opnterm_sync::admin_recovery_notice(&self.client, &self.shared).await
    }

    /// Enrolls this account in admin recovery, after it was told.
    pub async fn enroll_admin_recovery(
        &self,
        notice: &opnterm_sync::AdminRecoveryNotice,
    ) -> Result<(), SyncError> {
        opnterm_sync::enroll_admin_recovery(&self.client, &self.shared, self.unlocked()?, notice)
            .await
    }

    /// Admins: the recovery settings (this admin's identity made, the key
    /// passed on to admins who lack it).
    pub async fn admin_recovery_prepare(
        &self,
    ) -> Result<opnterm_proto::AdminRecoveryStatus, SyncError> {
        opnterm_sync::admin_recovery_prepare(&self.client, &self.shared, self.unlocked()?).await
    }

    pub async fn admin_recovery_enable(&self, password: &str) -> Result<(), SyncError> {
        opnterm_sync::admin_recovery_enable(&self.client, &self.shared, &self.header, password)
            .await
    }

    pub async fn admin_recovery_disable(&self, password: &str) -> Result<(), SyncError> {
        opnterm_sync::admin_recovery_disable(&self.client, &self.shared, &self.header, password)
            .await
    }

    /// Approves a request; the one-time code to hand over.
    pub async fn admin_recovery_approve(
        &self,
        request: &opnterm_proto::RecoveryRequestRow,
    ) -> Result<opnterm_vault::RecoveryKey, SyncError> {
        opnterm_sync::admin_recovery_approve(&self.client, &self.shared, self.unlocked()?, request)
            .await
    }

    /// Ends the session on the server. The caller drops the account and its
    /// stored items afterwards, whatever this returns.
    pub async fn sign_out(&self) -> Result<(), SyncError> {
        sign_out(&self.client, &self.shared).await
    }
}

fn same_key(a: &KnownHostEntry, b: &KnownHostEntry) -> bool {
    a.host.eq_ignore_ascii_case(&b.host)
        && a.port == b.port
        && a.algorithm == b.algorithm
        && a.fingerprint_sha256 == b.fingerprint_sha256
}

#[cfg(test)]
mod tests {
    #[test]
    fn pins_round_trip() {
        let k = [0xa5u8; 32];
        assert_eq!(super::decode_pin(&super::encode_pin(&k)), Some(k));
        assert_eq!(super::decode_pin("zz"), None);
        assert_eq!(super::decode_pin(&"g".repeat(64)), None);
    }

    use super::*;

    #[test]
    fn same_key_ignores_the_case_of_the_host_only() {
        let k = KnownHostEntry {
            host: "router.lan".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "SHA256:abc".into(),
        };
        let mut other = k.clone();
        other.host = "ROUTER.lan".into();
        assert!(same_key(&k, &other));
        other.port = 2222;
        assert!(!same_key(&k, &other));
        other = KnownHostEntry {
            fingerprint_sha256: "SHA256:xyz".into(),
            ..k.clone()
        };
        assert!(!same_key(&k, &other));
    }
}
