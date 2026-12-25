// SPDX-License-Identifier: GPL-3.0-or-later
//! Linking a server: sign in once, keep the session (its refresh token
//! sealed in the account's vault), and sync the account's workspaces, as
//! the desktop does. The calls block (network, Argon2): Kotlin runs them
//! off the main thread.

use std::collections::HashMap;
use std::sync::{Arc, MutexGuard};

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_metrics::Attention;
use opnterm_metrics::api::ServerMetrics;
use opnterm_proto::ErrorCode;
use opnterm_state::account::{apply_sign_in_again, workspace_of_account};
use opnterm_state::server_flow::{ServerStatus, server_workspace_name};
use opnterm_sync::hand_over::HandOver;
use opnterm_sync::hub_move::{HubNet, Move, MoveNet, MoveReport, MoveState, delete_workspace};
use opnterm_sync::shared::{self, SharedEnv, SharedHome, SharedRequest, SharedResponse};
use opnterm_sync::went_back::WentBack;
use opnterm_sync::{
    HttpTransport, NetRequest, NetResponse, PendingSignIn, Round, RoundReport, ServerAddress,
    ServerClient, SharedSession, SignInOutcome, SignedIn, SyncError, SyncStore, UrlSecurity,
    check_rollback, check_server, complete_totp, logout, pull_items, push_items, resume_session,
    sign_in, sign_out,
};
use uuid::Uuid;

use crate::core::Core;
use crate::error::MobileError;

pub(crate) type Client = ServerClient<HttpTransport>;

/// A signed-in session of an unlocked account.
pub(crate) struct Live {
    pub(crate) client: Arc<Client>,
    pub(crate) shared: SharedSession,
}

/// A sign-in in progress (address checked, maybe waiting for a code).
struct Link {
    base: String,
    client: Arc<Client>,
    device: String,
    /// The server's sessions key, pinned on first sign-in.
    sessions_key: Option<[u8; 32]>,
    pending: Option<PendingSignIn>,
}

/// The last sync of an account: when it worked, and what went wrong since.
#[derive(Default, Clone)]
struct Last {
    ok: Option<i64>,
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Servers {
    pub(crate) live: HashMap<AccountId, Live>,
    link: Option<Link>,
    last: HashMap<AccountId, Last>,
    /// Handing the workspaces to their server (#131).
    hand_over: HandOver,
    /// Servers that went back to before an update.
    went_back: WentBack,
}

impl Servers {
    /// The signed-in client of account `a`, if this phone has one now.
    pub(crate) fn live_client(&self, a: AccountId) -> Option<(Arc<Client>, SharedSession)> {
        self.live
            .get(&a)
            .map(|l| (l.client.clone(), l.shared.clone()))
    }

    /// Every signed-in client on this phone now.
    pub(crate) fn live_clients(&self) -> Vec<(Arc<Client>, SharedSession)> {
        self.live
            .values()
            .map(|l| (l.client.clone(), l.shared.clone()))
            .collect()
    }
}

/// The address after a check.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkCheck {
    /// The address as it will be stored ("https://opnterm.example.com").
    pub address: String,
    /// Plain http:// on the local network: ask the user before going on,
    /// then check again with `plain_http_ok`.
    pub needs_http_ok: bool,
}

/// What a sign-in step asks for next.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum LinkStep {
    /// Linked: the account's first workspace.
    Done { workspace_id: String },
    /// Enter a code from the authenticator app (or a recovery code).
    Code,
}

/// A linked server account, as the Servers screen shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerInfo {
    pub id: String,
    pub url: String,
    pub email: String,
    /// "locked", "connecting", "signed_in", "offline" or "signed_out".
    pub status: String,
    pub workspaces: Vec<WorkspaceInfo>,
    /// Unix seconds of the last sync that worked (since the app started).
    pub last_sync: Option<i64>,
    /// What went wrong in the last sync or sign-in, ready to show.
    pub error: Option<String>,
    /// Why its workspaces are not handed to the server (#131), ready to
    /// show.
    pub hand_over_note: Option<String>,
    /// The person said "Not now": offer [`Core::ask_hand_over_again`].
    pub can_hand_over: bool,
    /// The server went back to older data and the person said "Not now":
    /// offer [`Core::ask_went_back_again`]. It does not sync meanwhile.
    pub can_follow: bool,
}

/// A workspace hosts can be saved to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WorkspaceInfo {
    pub id: String,
    pub name: String,
    /// The server account it syncs with; `None` for the Local workspace.
    pub server: Option<String>,
    /// The person's role ("Editor") in a shared workspace (#131).
    #[uniffi(default = None)]
    pub role: Option<String>,
    /// Whether that role may change it.
    #[uniffi(default = true)]
    pub can_edit: bool,
    /// "Shared with me": other people's hosts, shared one by one.
    #[uniffi(default = false)]
    pub guest: bool,
}

/// A host the server monitors that needs attention.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerAlert {
    pub host_id: String,
    pub host: String,
    /// "Down", "Disk / 93 %", "container nginx unhealthy".
    pub text: String,
    pub critical: bool,
    /// Since when (Unix ms) the host has needed attention.
    pub since_ms: Option<i64>,
}

/// A linked server's status card.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerStatusCard {
    pub id: String,
    pub version: String,
    pub uptime_secs: u64,
    pub database_ok: bool,
    /// Failed sign-ins in the last 24 hours: every account's when
    /// `failed_sign_ins_all` (an admin), otherwise this account's own.
    pub failed_sign_ins: u32,
    pub failed_sign_ins_all: bool,
    /// The server checks this account's hosts.
    pub monitoring: bool,
    pub hosts_up: u32,
    pub hosts_down: u32,
    /// Most urgent first.
    pub alerts: Vec<ServerAlert>,
}

fn status_card(
    id: String,
    s: opnterm_proto::StatusResponse,
    metrics: Option<ServerMetrics>,
    names: &HashMap<String, String>,
    scopes: &crate::dashboard::Scopes,
) -> ServerStatusCard {
    let monitoring = metrics
        .as_ref()
        .is_some_and(|m| m.not_checking.is_none() && !m.monitoring_off);
    let (mut up, mut down, mut alerts) = (0u32, 0u32, Vec::new());
    for h in metrics.map(|m| m.hosts).unwrap_or_default() {
        // Metrics off and ignored mounts raise no alert (#127).
        let attention = crate::dashboard::scoped_attention(&h, scopes);
        let host_id = h.latest.host.0.to_string();
        let name = names
            .get(&host_id)
            .cloned()
            .unwrap_or_else(|| "A host".into());
        if attention.contains(&Attention::Down) {
            down += 1;
        } else {
            up += 1;
        }
        for a in &attention {
            let critical = matches!(
                a,
                Attention::Down
                    | Attention::HostKeyChanged
                    | Attention::DiskHigh { critical: true, .. }
            );
            alerts.push(ServerAlert {
                host_id: host_id.clone(),
                host: name.clone(),
                text: opnterm_state::dashboard::attention_text(a, None),
                critical,
                since_ms: h.alert_since_ms,
            });
        }
    }
    alerts.sort_by(|a, b| b.critical.cmp(&a.critical).then(a.host.cmp(&b.host)));
    ServerStatusCard {
        id,
        version: s.server_version,
        uptime_secs: s.uptime_secs,
        database_ok: s.database_ok,
        failed_sign_ins: s.failed_sign_ins,
        failed_sign_ins_all: s.failed_sign_ins_all,
        monitoring,
        hosts_up: up,
        hosts_down: down,
        alerts,
    }
}

fn local(e: opnterm_state::DataError) -> SyncError {
    SyncError::Protocol(format!("local data: {e}"))
}

pub(crate) fn server_err(e: SyncError) -> MobileError {
    MobileError::Invalid(e.user_message())
}

pub(crate) fn account_id(id: &str) -> Result<AccountId, MobileError> {
    Uuid::parse_str(id)
        .map(AccountId)
        .map_err(|_| MobileError::NotFound)
}

/// The person's role in a shared workspace, to show.
fn role_label(data: &opnterm_state::AppData, ws: WorkspaceId) -> Option<String> {
    Some(data.shared_mark(ws)?.role.label().into())
}

fn client_for(url: &str) -> Result<Arc<Client>, SyncError> {
    let addr = ServerAddress::parse(url)?;
    // The address was confirmed when the server was linked.
    Ok(Arc::new(ServerClient::new(HttpTransport::new(
        &addr, true,
    )?)))
}

fn now() -> i64 {
    opnterm_sync::unix_now() as i64
}

fn status_text(locked: bool, s: Option<ServerStatus>) -> &'static str {
    match (locked, s) {
        (true, _) => "locked",
        (false, None | Some(ServerStatus::Connecting)) => "connecting",
        (false, Some(ServerStatus::SignedIn)) => "signed_in",
        (false, Some(ServerStatus::Offline)) => "offline",
        (false, Some(ServerStatus::SignedOut)) => "signed_out",
    }
}

const TWO_FACTOR_ON_WEB: &str = "This server requires two-factor sign-in and your account \
     doesn\u{2019}t have it yet. Set it up on the server\u{2019}s web page, then link the server \
     here.";
const NOT_SET_UP: &str = "This server isn\u{2019}t set up yet. Open its web page to create the \
     first account, then link it here.";
const PUBLIC_HTTP: &str = "Plain http:// only works for a server on your own network. Use the \
     server\u{2019}s https:// address.";

impl Core {
    pub(crate) fn servers(&self) -> MutexGuard<'_, Servers> {
        self.servers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Serializes work that uses a refresh token (resume, rounds, sign
    /// out): a token is single-use, and two calls with the same one would
    /// make the server end the session.
    pub(crate) fn server_work(&self) -> MutexGuard<'_, ()> {
        self.server_work.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Locking forgets the sessions; the next unlock resumes them from the
    /// stored refresh tokens.
    pub(crate) fn forget_sessions(&self) {
        let mut s = self.servers();
        s.live.clear();
        s.link = None;
        // The next unlock asks again.
        s.hand_over = HandOver::default();
    }

    /// After the vault is unlocked with `password`: every locked account
    /// with the same password unlocks too.
    pub(crate) fn unlock_accounts_with(&self, password: &str) {
        let locked: Vec<(AccountId, opnterm_vault::VaultHeader)> = {
            let data = self.data();
            data.accounts()
                .iter()
                .filter(|r| !data.is_account_unlocked(r.id))
                .map(|r| (r.id, r.vault_header.clone()))
                .collect()
        };
        for (a, header) in locked {
            if let Ok(vault) = header.unlock(password)
                && self.data().unlock_account_with(a, vault).is_ok()
            {
                self.servers().hand_over.on_unlock(a);
            }
        }
    }

    fn set_error(&self, a: AccountId, error: Option<String>) {
        self.servers().last.entry(a).or_default().error = error;
    }

    fn set_status(&self, a: AccountId, s: ServerStatus) {
        self.data().set_account_status(a, s);
    }

    /// Stores a signed-in account: a new one gets its workspace, one that
    /// is here already (signed out, or locked) is signed in again.
    fn save_sign_in(&self, link: Link, s: SignedIn) -> Result<LinkStep, MobileError> {
        let record = ServerSessionRecord {
            email: s.session.user.email.clone(),
            user_id: s.session.user.id,
            refresh_token: s.session.refresh_token.clone(),
            device_name: link.device.clone(),
            sessions_key: link.sessions_key,
        };
        let SignedIn {
            vault,
            header,
            session,
        } = s;
        let saved = {
            let mut data = self.data();
            match workspace_of_account(&data, &header, record.user_id) {
                Some(ws) => apply_sign_in_again(&mut data, ws, vault, header, &record)
                    .map(|()| ws)
                    .map_err(MobileError::Invalid),
                None => data
                    .add_server_workspace(
                        &server_workspace_name(&record.email),
                        &link.base,
                        vault,
                        header,
                        &record,
                    )
                    .map_err(MobileError::from),
            }
            .map(|ws| (ws, data.account_of(ws)))
        };
        match saved {
            Ok((ws, Some(a))) => {
                let mut servers = self.servers();
                servers.live.insert(
                    a,
                    Live {
                        client: link.client,
                        shared: SharedSession::new(session),
                    },
                );
                servers.last.insert(a, Last::default());
                servers.hand_over.on_unlock(a);
                Ok(LinkStep::Done {
                    workspace_id: ws.0.to_string(),
                })
            }
            Ok((_, None)) => Err(MobileError::Storage("the account was not saved".into())),
            Err(e) => {
                // Not kept here: end the new session again.
                let client = link.client;
                self.runtime.spawn(async move {
                    let _ = logout(&client, &session).await;
                });
                Err(e)
            }
        }
    }

    fn after_auth(&self, mut link: Link, out: SignInOutcome) -> Result<LinkStep, MobileError> {
        match out {
            SignInOutcome::SignedIn(s) => self.save_sign_in(link, s),
            SignInOutcome::TotpRequired(p) => {
                link.pending = Some(p);
                self.servers().link = Some(link);
                Ok(LinkStep::Code)
            }
            SignInOutcome::TotpSetupRequired(_) => {
                Err(MobileError::Invalid(TWO_FACTOR_ON_WEB.into()))
            }
            SignInOutcome::AccountSetupRequired(_) => Err(server_err(SyncError::AccountSetupOnWeb)),
        }
    }

    /// For every unlocked account without a session: starts it again from
    /// the stored refresh token. Offline is not an error: the workspaces
    /// work without the server.
    fn resume_locked(&self) {
        let todo: Vec<(AccountId, String, ServerSessionRecord)> = {
            let data = self.data();
            let servers = self.servers();
            let mut v = Vec::new();
            for r in data.accounts() {
                let a = r.id;
                if !data.is_account_unlocked(a)
                    || servers.live.contains_key(&a)
                    || data.account_status(a) == Some(ServerStatus::SignedOut)
                {
                    continue;
                }
                if let Ok(Some(rec)) = data.account_session(a) {
                    v.push((a, r.url.clone(), rec));
                }
            }
            v
        };
        // Signed out here before: nothing to resume.
        let signed_out: Vec<AccountId> = {
            let data = self.data();
            data.accounts()
                .iter()
                .filter(|r| {
                    data.is_account_unlocked(r.id)
                        && data.account_status(r.id).is_none()
                        && matches!(data.account_session(r.id), Ok(None))
                })
                .map(|r| r.id)
                .collect()
        };
        for a in signed_out {
            self.set_status(a, ServerStatus::SignedOut);
        }
        for (a, url, mut rec) in todo {
            self.set_status(a, ServerStatus::Connecting);
            let client = match client_for(&url) {
                Ok(c) => c,
                Err(e) => {
                    self.set_status(a, ServerStatus::Offline);
                    self.set_error(a, Some(e.user_message()));
                    continue;
                }
            };
            let r = self
                .runtime
                .block_on(resume_session(&client, &rec.refresh_token));
            let mut data = self.data();
            if !data.is_account_unlocked(a) {
                // Locked meanwhile: the new token cannot be stored.
                if let Ok(Some(session)) = r {
                    self.runtime.spawn(async move {
                        let _ = logout(&client, &session).await;
                    });
                }
                continue;
            }
            match r {
                Ok(Some(session)) => {
                    rec.refresh_token = session.refresh_token.clone();
                    if data.save_account_session(a, &rec).is_ok() {
                        data.set_account_status(a, ServerStatus::SignedIn);
                        drop(data);
                        self.servers().live.insert(
                            a,
                            Live {
                                client,
                                shared: SharedSession::new(session),
                            },
                        );
                        self.set_error(a, None);
                    } else {
                        data.set_account_status(a, ServerStatus::SignedOut);
                        self.runtime.spawn(async move {
                            let _ = logout(&client, &session).await;
                        });
                    }
                }
                Ok(None) => {
                    let _ = data.clear_account_session(a);
                    data.set_account_status(a, ServerStatus::SignedOut);
                }
                Err(e) => {
                    data.set_account_status(a, ServerStatus::Offline);
                    drop(data);
                    self.set_error(a, Some(e.user_message()));
                }
            }
        }
    }

    /// After a call with the account's session: stores a rotated refresh
    /// token, or signs the account out here when the server ended it.
    pub(crate) fn settle(&self, a: AccountId, shared: &SharedSession) {
        if shared.is_signed_out() {
            self.signed_out_here(a);
            return;
        }
        let mut data = self.data();
        if let Ok(Some(mut rec)) = data.account_session(a) {
            let token = shared.refresh_token();
            if rec.refresh_token.expose() != token.expose() {
                rec.refresh_token = token;
                let _ = data.save_account_session(a, &rec);
            }
        }
    }

    /// Account `a`'s live session, for calls made alongside its sync.
    pub(crate) fn live_session(&self, a: AccountId) -> Option<(Arc<Client>, SharedSession)> {
        self.servers()
            .live
            .get(&a)
            .map(|l| (l.client.clone(), l.shared.clone()))
    }

    fn signed_out_here(&self, a: AccountId) {
        self.servers().live.remove(&a);
        let mut data = self.data();
        let _ = data.clear_account_session(a);
        data.set_account_status(a, ServerStatus::SignedOut);
    }

    /// Hands account `a`'s workspaces to its server (#131). `None`: the
    /// person is being asked first.
    fn run_move(
        &self,
        a: AccountId,
        client: &Client,
        shared: &SharedSession,
    ) -> Result<Option<MoveReport>, SyncError> {
        let input = self.data().move_input(a).map_err(local)?;
        let mut m = Move::new(input);
        loop {
            let state = {
                let data = self.data();
                let (_, vault) = data.account_store(a).ok_or(SyncError::SignedOut)?;
                m.next(vault)?
            };
            match state {
                MoveState::Send(req) => {
                    let net = HubNet { client, shared };
                    let resp = self.runtime.block_on(net.send(req));
                    self.settle(a, shared);
                    let resp = resp?;
                    let data = self.data();
                    let (_, vault) = data.account_store(a).ok_or(SyncError::SignedOut)?;
                    m.handle(vault, resp)?;
                }
                MoveState::NeedsConfirm { fingerprint } => {
                    let answer = self.servers().hand_over.answer(a, &fingerprint);
                    match answer {
                        Some(yes) => m.confirm(yes),
                        None => return Ok(None),
                    }
                }
                MoveState::Finished(r) => return Ok(Some(r)),
            }
        }
    }

    fn has_unregistered(&self, a: AccountId) -> bool {
        self.data().unregistered(a).is_ok_and(|w| !w.is_empty())
    }

    /// The shared workspaces' part of a round (#131).
    fn shared_env<'a>(
        &'a self,
        a: AccountId,
        client: &'a Client,
        shared: &'a SharedSession,
    ) -> Env<'a> {
        Env {
            core: self,
            a,
            client,
            shared,
        }
    }

    /// The move before a round, when one is due.
    fn move_first(
        &self,
        a: AccountId,
        client: &Client,
        shared: &SharedSession,
    ) -> Result<(), SyncError> {
        let unregistered = self.has_unregistered(a);
        if !self.servers().hand_over.due(a, unregistered) {
            return Ok(());
        }
        // A server that went back gets nothing before the person chose.
        let since = {
            let data = self.data();
            let (store, _) = data.account_store(a).ok_or(SyncError::SignedOut)?;
            store.server_revision().map_err(|e| local(e.into()))?
        };
        if since > 0 {
            let page = self.runtime.block_on(pull_items(client, shared, since));
            self.settle(a, shared);
            let page = page?;
            let data = self.data();
            let (mut store, _) = data.account_store(a).ok_or(SyncError::SignedOut)?;
            check_rollback(&mut store, &page)?;
        }
        match self.run_move(a, client, shared) {
            Ok(None) => Ok(()),
            Ok(Some(report)) => {
                self.servers().hand_over.finished(a, &report);
                self.data().finish_move(a, report).map_err(local)
            }
            Err(e) if self.servers().hand_over.failed(a, &e) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// One sync round of account `a`, as the desktop's runner does it.
    fn round(&self, a: AccountId) -> Result<RoundReport, SyncError> {
        let (client, shared) = {
            let s = self.servers();
            let l = s.live.get(&a).ok_or(SyncError::SignedOut)?;
            (l.client.clone(), l.shared.clone())
        };
        let follow = self.servers().went_back.take_agreed(a);
        let mut round = if follow {
            // Without the copy nothing is taken over.
            self.data().copy_before_following().map_err(local)?;
            Round::following()
        } else {
            Round::new()
        };
        let mut env = self.shared_env(a, &client, &shared);
        let listed = self.runtime.block_on(shared::listed(&mut env, follow))?;
        if !follow {
            self.move_first(a, &client, &shared)?;
        }
        let mut hooked = false;
        loop {
            let req = {
                let mut data = self.data();
                if !hooked && round.pull_done() {
                    hooked = true;
                    let vanished = round.report().vanished.clone();
                    data.drop_vanished(a, &vanished).map_err(local)?;
                    let infos = round.report().workspace_infos.clone();
                    data.sync_pull_done(a, &infos).map_err(local)?;
                }
                let (mut store, vault) = data.account_store(a).ok_or(SyncError::SignedOut)?;
                round.next(&mut store, vault)?
            };
            let Some(req) = req else {
                break;
            };
            let resp = self.runtime.block_on(async {
                match req {
                    NetRequest::Pull { since } => pull_items(&client, &shared, since)
                        .await
                        .map(NetResponse::Pull),
                    NetRequest::Push(r) => push_items(&client, &shared, &r)
                        .await
                        .map(NetResponse::Push),
                }
            });
            self.settle(a, &shared);
            let resp = resp?;
            let data = self.data();
            let (mut store, vault) = data.account_store(a).ok_or(SyncError::SignedOut)?;
            round.handle(&mut store, vault, resp)?;
        }
        let mut report = round.into_report();
        // The server removes what is left of deleted workspaces.
        let mut kept = Vec::new();
        let gone = self.data().deleted_workspaces(a).map_err(local)?;
        for ws in gone {
            let r = self
                .runtime
                .block_on(delete_workspace(&client, &shared, ws.0));
            self.settle(a, &shared);
            match r {
                Ok(()) => {}
                // It never knew it, or forgot it already.
                Err(SyncError::Api(e)) if e.code == ErrorCode::NotFound => {}
                Err(_) => kept.push(ws),
            }
        }
        self.data()
            .sync_round_done(a, &report.changed, &kept)
            .map_err(local)?;
        let rows = listed.unwrap_or_default();
        self.runtime
            .block_on(shared::rounds(&mut env, &rows, follow, &mut report))?;
        Ok(report)
    }

    fn account_url_email(&self, a: AccountId) -> Option<String> {
        self.data()
            .account(a)
            .map(|r| format!("{} on {}", r.email, r.url))
    }
}

/// See [`SharedEnv`].
struct Env<'a> {
    core: &'a Core,
    a: AccountId,
    client: &'a Client,
    shared: &'a SharedSession,
}

impl SharedEnv for Env<'_> {
    fn with<R>(&mut self, f: impl FnOnce(&mut dyn SharedHome) -> R) -> R {
        f(&mut self.core.data().shared_home(self.a))
    }

    async fn send(&mut self, r: SharedRequest) -> Result<SharedResponse, SyncError> {
        let r = shared::send(self.client, self.shared, r).await;
        self.core.settle(self.a, self.shared);
        r
    }
}

#[uniffi::export]
impl Core {
    /// Checks a server address. Call again with `plain_http_ok` after the
    /// user accepted plain http:// on the local network.
    pub fn link_check(&self, url: String, plain_http_ok: bool) -> Result<LinkCheck, MobileError> {
        let addr = ServerAddress::parse(&url).map_err(server_err)?;
        match addr.security() {
            UrlSecurity::PublicHttp => return Err(MobileError::Invalid(PUBLIC_HTTP.into())),
            UrlSecurity::PlainHttp if !plain_http_ok => {
                return Ok(LinkCheck {
                    address: addr.base,
                    needs_http_ok: true,
                });
            }
            _ => {}
        }
        let client = Arc::new(ServerClient::new(
            HttpTransport::new(&addr, plain_http_ok).map_err(server_err)?,
        ));
        let info = self
            .runtime
            .block_on(check_server(&client))
            .map_err(server_err)?;
        if info.setup_needed {
            return Err(MobileError::Invalid(NOT_SET_UP.into()));
        }
        let sessions_key = info
            .sessions_key
            .as_ref()
            .and_then(|k| k.as_bytes().try_into().ok());
        self.servers().link = Some(Link {
            base: addr.base.clone(),
            client,
            device: String::new(),
            sessions_key,
            pending: None,
        });
        Ok(LinkCheck {
            address: addr.base,
            needs_http_ok: false,
        })
    }

    /// Signs in to the checked server with the account's email or user
    /// name and password. `device`: the name the server lists this phone
    /// under ("Pixel 8").
    pub fn link_sign_in(
        &self,
        login: String,
        password: String,
        device: String,
    ) -> Result<LinkStep, MobileError> {
        let _work = self.server_work();
        let mut link = self.servers().link.take().ok_or(MobileError::Invalid(
            "Check the server address first.".into(),
        ))?;
        link.device = if device.trim().is_empty() {
            "Android".into()
        } else {
            device.trim().to_string()
        };
        let r = self
            .runtime
            .block_on(sign_in(&link.client, &login, &password, &link.device));
        match r {
            Ok(out) => self.after_auth(link, out),
            Err(e) => {
                // The address stays checked: try again.
                self.servers().link = Some(link);
                Err(server_err(e))
            }
        }
    }

    /// Sends the two-factor code after [`LinkStep::Code`].
    pub fn link_code(&self, code: String) -> Result<LinkStep, MobileError> {
        let _work = self.server_work();
        let mut link = self.servers().link.take().ok_or(MobileError::Invalid(
            "Sign in again: the sign-in ended.".into(),
        ))?;
        let pending = link.pending.take().ok_or(MobileError::Invalid(
            "Sign in again: the sign-in ended.".into(),
        ))?;
        let r = self
            .runtime
            .block_on(complete_totp(&link.client, pending, code.trim()));
        match r {
            Ok(s) => self.save_sign_in(link, s),
            Err((e, pending)) => {
                if pending.is_some() {
                    link.pending = pending;
                    self.servers().link = Some(link);
                }
                Err(server_err(e))
            }
        }
    }

    /// The request for Android's Credential Manager (WebAuthn JSON) to sign
    /// in to the checked server with a passkey, instead of the two-factor
    /// code. Then [`Core::link_passkey`].
    pub fn link_passkey_start(&self) -> Result<String, MobileError> {
        let _work = self.server_work();
        let (client, base) = self
            .servers()
            .link
            .as_ref()
            .map(|l| (l.client.clone(), l.base.clone()))
            .ok_or(MobileError::Invalid(
                "Check the server address first.".into(),
            ))?;
        let o = self
            .runtime
            .block_on(opnterm_sync::passkey::passkey_sign_in_start(&client))
            .map_err(server_err)?;
        // The app's passkey answers carry no web address, so the site must
        // be checked here: a server naming another site's passkeys could
        // pass their answers on and sign in there.
        if !rp_id_fits(&o.rp_id, &base) {
            return Err(MobileError::Invalid(
                "The server asked for another site's passkey. Sign in with the code instead."
                    .into(),
            ));
        }
        Ok(passkey_request_json(&o))
    }

    /// Signs in with the passkey's answer (Credential Manager's
    /// `authenticationResponseJson`); `password` (the master password)
    /// opens the account's vault, as a passkey proves only who signs in.
    pub fn link_passkey(
        &self,
        response_json: String,
        password: String,
        device: String,
    ) -> Result<LinkStep, MobileError> {
        let _work = self.server_work();
        let mut link = self.servers().link.take().ok_or(MobileError::Invalid(
            "Check the server address first.".into(),
        ))?;
        link.device = if device.trim().is_empty() {
            "Android".into()
        } else {
            device.trim().to_string()
        };
        let answer = match passkey_answer(&response_json) {
            Some(a) => a,
            None => {
                self.servers().link = Some(link);
                return Err(MobileError::Invalid(
                    "The passkey's answer couldn't be read.".into(),
                ));
            }
        };
        let r = self.runtime.block_on(async {
            let out =
                opnterm_sync::passkey::passkey_sign_in(&link.client, answer, &link.device, None)
                    .await?;
            match out.header.unlock(&password) {
                Ok(vault) => Ok(Ok(SignedIn {
                    vault,
                    header: out.header,
                    session: out.session,
                })),
                Err(_) => {
                    // Signed in, but the password doesn't open the vault: end
                    // that session again.
                    let _ = logout(&link.client, &out.session).await;
                    Ok(Err(MobileError::WrongPassword))
                }
            }
        });
        match r {
            Ok(Ok(s)) => self.save_sign_in(link, s),
            Ok(Err(e)) => {
                self.servers().link = Some(link);
                Err(e)
            }
            Err(e) => {
                self.servers().link = Some(link);
                Err(server_err(e))
            }
        }
    }

    /// Stops a sign-in in progress.
    pub fn link_cancel(&self) {
        self.servers().link = None;
    }

    /// The linked server accounts.
    pub fn linked_servers(&self) -> Vec<ServerInfo> {
        let data = self.data();
        let servers = self.servers();
        data.accounts()
            .iter()
            .map(|r| {
                let a = r.id;
                let locked = !data.is_account_unlocked(a);
                let last = servers.last.get(&a).cloned().unwrap_or_default();
                ServerInfo {
                    id: a.0.to_string(),
                    url: r.url.clone(),
                    email: r.email.clone(),
                    status: status_text(locked, data.account_status(a)).into(),
                    workspaces: data
                        .workspaces_of(a)
                        .into_iter()
                        .filter_map(|ws| data.workspace(ws))
                        .map(|w| WorkspaceInfo {
                            id: w.id.0.to_string(),
                            name: w.name.clone(),
                            server: Some(r.email.clone()),
                            role: role_label(&data, w.id),
                            can_edit: data.can_edit(w.id),
                            guest: opnterm_core::hub_target::server_only(w.id),
                        })
                        .collect(),
                    last_sync: last.ok,
                    error: last.error,
                    hand_over_note: servers.hand_over.note(a).map(str::to_string),
                    can_hand_over: servers.hand_over.declined(a),
                    can_follow: servers.went_back.declined(a),
                }
            })
            .collect()
    }

    /// A signed-in server's status card: the server's own state, its failed
    /// sign-ins, and the hosts it monitors for this account with what needs
    /// attention. Errors when the account isn't signed in here, or the
    /// server is older than 0.4.9 (no card then).
    pub fn server_status(&self, id: String) -> Result<ServerStatusCard, MobileError> {
        let a = account_id(&id)?;
        let (client, shared) = self
            .servers()
            .live
            .get(&a)
            .map(|l| (l.client.clone(), l.shared.clone()))
            .ok_or(MobileError::Locked)?;
        let status = self
            .runtime
            .block_on(opnterm_sync::hub_work::server_status(&client, &shared))
            .map_err(server_err)?;
        // Monitoring is optional: the card shows without it.
        let metrics = self
            .runtime
            .block_on(opnterm_sync::hub_work::server_metrics(&client, &shared))
            .ok()
            .and_then(|v| serde_json::from_value::<ServerMetrics>(v).ok());
        let names: HashMap<String, String> = self
            .hosts()
            .unwrap_or_default()
            .into_iter()
            .map(|h| (h.id, h.name))
            .collect();
        let scopes = crate::dashboard::alert_scopes(&self.data());
        Ok(status_card(id, status, metrics, &names, &scopes))
    }

    /// The unlocked workspaces (Local first), for choosing where a new
    /// host goes.
    pub fn workspaces(&self) -> Vec<WorkspaceInfo> {
        let data = self.data();
        let mut v: Vec<WorkspaceInfo> = data
            .workspaces()
            .iter()
            .filter(|w| data.is_unlocked(w.id))
            .map(|w| WorkspaceInfo {
                id: w.id.0.to_string(),
                name: w.name.clone(),
                server: data
                    .account_of(w.id)
                    .and_then(|a| data.account(a))
                    .map(|r| r.email.clone()),
                role: role_label(&data, w.id),
                can_edit: data.can_edit(w.id),
                guest: opnterm_core::hub_target::server_only(w.id),
            })
            .collect();
        v.sort_by_key(|w| w.server.is_some());
        v
    }

    /// Every workspace on this phone, locked or not (Local first): what the
    /// lock screen's "Switch workspace" lists. Only workspaces already on
    /// this phone; nothing is fetched.
    pub fn phone_workspaces(&self) -> Vec<WorkspaceInfo> {
        let data = self.data();
        let mut v: Vec<WorkspaceInfo> = data
            .workspaces()
            .iter()
            .map(|w| WorkspaceInfo {
                id: w.id.0.to_string(),
                name: w.name.clone(),
                server: data
                    .account_of(w.id)
                    .and_then(|a| data.account(a))
                    .map(|r| r.email.clone()),
                role: role_label(&data, w.id),
                can_edit: data.can_edit(w.id),
                guest: opnterm_core::hub_target::server_only(w.id),
            })
            .collect();
        v.sort_by_key(|w| w.server.is_some());
        v
    }

    /// Unlocks a server account whose password differs from the vault's.
    pub fn unlock_server(&self, id: String, password: String) -> Result<(), MobileError> {
        let a = account_id(&id)?;
        let header = self
            .data()
            .account(a)
            .map(|r| r.vault_header.clone())
            .ok_or(MobileError::NotFound)?;
        let vault = header.unlock(&password)?;
        self.data().unlock_account_with(a, vault)?;
        self.servers().hand_over.on_unlock(a);
        Ok(())
    }

    /// The server key to ask about before the account's workspaces are
    /// handed to its server (#131): show the question with it, then call
    /// [`Self::answer_hand_over`].
    pub fn pending_hand_over(&self, id: String) -> Option<String> {
        let a = account_id(&id).ok()?;
        self.servers().hand_over.question(a).map(str::to_string)
    }

    /// The answer; after a yes the next sync hands them over.
    pub fn answer_hand_over(&self, id: String, yes: bool) {
        let Ok(a) = account_id(&id) else { return };
        let mut s = self.servers();
        if yes {
            s.hand_over.agree(a);
        } else {
            s.hand_over.decline(a);
        }
    }

    /// What to ask when the account's server was put back to older data
    /// (`opnterm_sync::went_back`), then call [`Self::answer_went_back`].
    pub fn pending_went_back(&self, id: String) -> Option<String> {
        let a = account_id(&id).ok()?;
        let url = self.data().account(a)?.url.clone();
        let (_, at) = self.servers().went_back.questions().find(|q| q.0 == a)?;
        let when = at.map(opnterm_state::day_and_clock);
        let server = opnterm_state::server_host(&url);
        Some(opnterm_sync::went_back::question(
            &server,
            when.as_deref(),
            true,
        ))
    }

    /// The answer; after a yes the next sync takes the server's data.
    pub fn answer_went_back(&self, id: String, yes: bool) {
        if let Ok(a) = account_id(&id) {
            self.servers().went_back.answer(a, yes);
        }
    }

    /// Takes that "Not now" back.
    pub fn ask_went_back_again(&self, id: String) {
        if let Ok(a) = account_id(&id) {
            self.servers().went_back.ask_again(a);
        }
    }

    /// Takes "Not now" back: the next sync asks again.
    pub fn ask_hand_over_again(&self, id: String) {
        if let Ok(a) = account_id(&id) {
            self.servers().hand_over.ask_again(a);
        }
    }

    /// Resumes the sessions of unlocked accounts, then runs a sync round
    /// for each signed-in one. Returns true when local data changed (reload
    /// the host list).
    pub fn sync_servers(&self) -> bool {
        let _work = self.server_work();
        self.resume_locked();
        let ready: Vec<AccountId> = {
            let data = self.data();
            let servers = self.servers();
            servers
                .live
                .keys()
                .copied()
                .filter(|a| {
                    data.is_account_unlocked(*a)
                        && data.account_status(*a) == Some(ServerStatus::SignedIn)
                })
                .collect()
        };
        // Changes made here are pushed by these rounds.
        let _ = self.data().take_changed_accounts();
        let mut changed = false;
        for a in ready {
            let before = self.has_unregistered(a);
            let mut r = self.round(a);
            // The account's first workspace just got its name: hand it over
            // now, not with the next sync.
            if let Ok(first) = &r
                && !before
                && self.has_unregistered(a)
            {
                changed |= !first.changed.is_empty() || first.pulled > 0;
                r = self.round(a);
            }
            match r {
                Ok(report) => {
                    // Run history (#108), notices (#111) and approvals
                    // (#110) go with each round.
                    self.history_round(a);
                    self.notices_round(a);
                    self.approvals_round(a);
                    changed |= !report.changed.is_empty()
                        || report.pulled > 0
                        || !report.vanished.is_empty();
                    let mut s = self.servers();
                    s.went_back.clear(a);
                    let last = s.last.entry(a).or_default();
                    last.ok = Some(now());
                    last.error = None;
                }
                Err(e) if e.is_signed_out() => {
                    self.signed_out_here(a);
                    changed = true;
                }
                Err(e) => {
                    if let SyncError::ServerWentBack { at } = &e {
                        self.servers().went_back.noticed(a, *at);
                    }
                    if matches!(e, SyncError::Network(_)) {
                        self.set_status(a, ServerStatus::Offline);
                        // Reached again by the next resume.
                        self.servers().live.remove(&a);
                    }
                    self.set_error(a, Some(e.user_message()));
                }
            }
        }
        changed
    }

    /// Signs this phone out of a server account; its workspaces stay here
    /// (offline) until it is removed or signed in again.
    pub fn sign_out_server(&self, id: String) -> Result<(), MobileError> {
        let a = account_id(&id)?;
        let _work = self.server_work();
        let live = self.servers().live.remove(&a);
        if let Some(l) = live {
            let _ = self.runtime.block_on(sign_out(&l.client, &l.shared));
        }
        let mut data = self.data();
        if data.is_account_unlocked(a) {
            data.clear_account_session(a)?;
        }
        data.set_account_status(a, ServerStatus::SignedOut);
        Ok(())
    }

    /// Signs out and removes the account and its workspaces from this
    /// phone. The server keeps everything.
    pub fn remove_server(&self, id: String) -> Result<(), MobileError> {
        let a = account_id(&id)?;
        if self.data().account(a).is_none() {
            return Err(MobileError::NotFound);
        }
        self.sign_out_server(id)?;
        self.servers().last.remove(&a);
        self.data().remove_account(a)?;
        Ok(())
    }

    /// "email on https://server" of the account a workspace syncs with.
    pub fn workspace_server(&self, workspace_id: String) -> Option<String> {
        let ws = WorkspaceId(Uuid::parse_str(&workspace_id).ok()?);
        let a = self.data().account_of(ws)?;
        self.account_url_email(a)
    }
}

/// A scanned "Link a phone" code: the server's address and who signs in.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairInfo {
    pub server: String,
    pub login: Option<String>,
}

/// Reads a scanned code (`opnterm://link?…` from the server's Settings, or
/// a plain `https://` address); `None` when it is something else.
#[uniffi::export]
pub fn read_pair_code(text: String) -> Option<PairInfo> {
    opnterm_core::pair::parse_pair(&text).map(|c| PairInfo {
        server: c.server,
        login: c.login,
    })
}

/// Whether passkeys for site `rp_id` belong to the server at `base`: its
/// host name, or a domain it is under (as browsers allow).
fn rp_id_fits(rp_id: &str, base: &str) -> bool {
    // Read as the HTTP client reads it; passkeys are for names, never for
    // IP addresses.
    let Ok(url) = url::Url::parse(base) else {
        return false;
    };
    let Some(url::Host::Domain(host)) = url.host() else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let rp = rp_id.trim_end_matches('.').to_ascii_lowercase();
    // A parent domain needs a dot in it: never a bare top-level domain.
    !rp.is_empty()
        && !host.is_empty()
        && (host == rp || (rp.contains('.') && host.ends_with(&format!(".{rp}"))))
}

/// The server's passkey challenge as Credential Manager's request JSON
/// (`PublicKeyCredentialRequestOptions`, binary fields in base64url): any
/// of the account's passkeys for the site, the person verified.
fn passkey_request_json(o: &opnterm_proto::PasskeyLoginOptions) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    serde_json::json!({
        "challenge": b64.encode(&o.challenge.0),
        "rpId": o.rp_id,
        "timeout": o.timeout_ms,
        "allowCredentials": [],
        "userVerification": "required",
    })
    .to_string()
}

/// Credential Manager's `authenticationResponseJson` (a WebAuthn
/// `PublicKeyCredential` as JSON) as the passkey's answer.
fn passkey_answer(json: &str) -> Option<opnterm_sync::passkey::PasskeyAssertion> {
    use base64::Engine;
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let field = |s: &serde_json::Value| -> Option<Vec<u8>> {
        let t = s.as_str()?.trim_end_matches('=');
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(t)
            .ok()
    };
    let r = v.get("response")?;
    Some(opnterm_sync::passkey::PasskeyAssertion {
        credential_id: field(v.get("rawId").or(v.get("id"))?)?,
        client_data_json: field(r.get("clientDataJSON")?)?,
        authenticator_data: field(r.get("authenticatorData")?)?,
        signature: field(r.get("signature")?)?,
    })
}

#[cfg(test)]
mod passkey_tests {
    use super::*;

    #[test]
    fn the_status_card_counts_hosts_and_puts_the_worst_first() {
        let id = |n: u128| opnterm_core::ids::HostId(uuid::Uuid::from_u128(n));
        let sample = |n: u128| {
            serde_json::from_value::<opnterm_metrics::HostSample>(serde_json::json!({
                "host": id(n), "at_ms": 1, "source": "Server", "status": "Up", "rtt_ms": null,
            }))
            .unwrap()
        };
        let host = |n: u128, attention: Vec<Attention>| opnterm_metrics::api::HostMetrics {
            latest: sample(n),
            attention,
            alert_since_ms: Some(5),
        };
        let metrics = ServerMetrics {
            hosts: vec![
                host(1, vec![]),
                host(2, vec![Attention::CpuHigh]),
                host(3, vec![Attention::Down]),
            ],
            ..Default::default()
        };
        let names = HashMap::from([
            (id(2).0.to_string(), "web".to_string()),
            (id(3).0.to_string(), "db".to_string()),
        ]);
        let status = opnterm_proto::StatusResponse {
            server_version: "0.4.9".into(),
            uptime_secs: 60,
            database_ok: true,
            failed_sign_ins: 3,
            failed_sign_ins_all: true,
        };
        let card = status_card(
            "a".into(),
            status.clone(),
            Some(metrics),
            &names,
            &Default::default(),
        );
        assert_eq!(
            (card.hosts_up, card.hosts_down, card.monitoring),
            (2, 1, true)
        );
        assert_eq!(card.alerts.len(), 2);
        assert_eq!(
            (card.alerts[0].host.as_str(), card.alerts[0].critical),
            ("db", true)
        );
        assert_eq!(card.alerts[1].host, "web");
        assert_eq!(card.failed_sign_ins, 3);

        // No monitoring: the card still shows.
        let card = status_card("a".into(), status, None, &names, &Default::default());
        assert!(!card.monitoring && card.alerts.is_empty());
    }

    #[test]
    fn only_the_servers_own_site_is_asked_for() {
        assert!(rp_id_fits(
            "opnterm.example.com",
            "https://opnterm.example.com"
        ));
        assert!(rp_id_fits(
            "opnterm.example.com",
            "https://OpnTerm.example.com:8443/"
        ));
        assert!(rp_id_fits("example.com", "https://opnterm.example.com"));
        assert!(!rp_id_fits("bank.example", "https://opnterm.example.com"));
        assert!(!rp_id_fits(
            "opnterm.example.com",
            "https://evil-opnterm.example.com.attacker.net"
        ));
        assert!(!rp_id_fits("com", "https://opnterm.example.com"));
        assert!(!rp_id_fits("le.com", "https://example.com"));
        assert!(!rp_id_fits("", "https://example.com"));
        assert!(!rp_id_fits("10.0.0.5", "https://10.0.0.5"));
        assert!(!rp_id_fits("example.com", "not a url"));
    }

    #[test]
    fn credential_manager_json_both_ways() {
        let o = opnterm_proto::PasskeyLoginOptions {
            challenge: opnterm_proto::B64(vec![1, 2, 3, 250]),
            rp_id: "opnterm.example.com".into(),
            timeout_ms: 60_000,
        };
        let req: serde_json::Value = serde_json::from_str(&passkey_request_json(&o)).unwrap();
        assert_eq!(req["challenge"], "AQID-g");
        assert_eq!(req["rpId"], "opnterm.example.com");
        assert_eq!(req["userVerification"], "required");
        let answer = passkey_answer(
            r#"{"id":"AAE","rawId":"AAE","type":"public-key","response":{"clientDataJSON":"eyJ9","authenticatorData":"AQI=","signature":"MEU","userHandle":"dQ"}}"#,
        )
        .unwrap();
        assert_eq!(answer.credential_id, vec![0, 1]);
        assert_eq!(answer.client_data_json, b"{\"}".to_vec());
        assert_eq!(answer.authenticator_data, vec![1, 2]);
        assert_eq!(answer.signature, vec![0x30, 0x45]);
        assert!(passkey_answer("{}").is_none());
    }
}

#[cfg(test)]
mod tests {
    /// The app builds the question from its own copy of the text.
    #[test]
    fn the_apps_question_is_the_shared_text() {
        let kt = include_str!(
            "../../../apps/opnterm-android/app/src/main/java/io/github/stevy2191/opnterm/HandOverPrompt.kt"
        );
        for (name, text) in [
            ("HAND_OVER_QUESTION", opnterm_proto::hub::HAND_OVER_QUESTION),
            ("HAND_OVER_MEANS", opnterm_proto::hub::HAND_OVER_MEANS),
        ] {
            let want = format!("{name} = \"{text}\"");
            assert!(kt.contains(&want), "{want}");
        }
        let kt = include_str!(
            "../../../apps/opnterm-android/app/src/main/java/io/github/stevy2191/opnterm/WentBackPrompt.kt"
        );
        for (name, text) in [
            ("WENT_BACK_TITLE", opnterm_sync::went_back::TITLE),
            ("WENT_BACK_YES", opnterm_sync::went_back::YES),
            ("WENT_BACK_NO", opnterm_sync::went_back::NO),
        ] {
            let want = format!("{name} = \"{text}\"");
            assert!(kt.contains(&want), "{want}");
        }
        let kt = include_str!(
            "../../../apps/opnterm-android/app/src/main/java/io/github/stevy2191/opnterm/ui/OnServer.kt"
        );
        assert!(kt.contains(opnterm_proto::level2::OLD_COMMANDS));
    }
}
