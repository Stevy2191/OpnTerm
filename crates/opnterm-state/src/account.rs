// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings → Workspaces: the forms and steps for a signed-in server
//! account (change the master password, two-factor on and off), signing in
//! again to a signed-out workspace, and the admin view. The network calls
//! run in `opnterm-sync` on the app's runtime; these only take results.

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::model::WorkspaceKind;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_proto::{AdminUser, ErrorCode};
use opnterm_sync::SyncError;
use opnterm_vault::{UnlockedVault, VaultHeader};
use uuid::Uuid;

use crate::appdata::AppData;
use crate::server_flow::{ServerStatus, totp_digits};
use crate::unlock::check_new_password;
use crate::vault_flow::password_issue_text;

const ENTER_CURRENT: &str = "Enter your current master password.";

/// How a status dot looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    /// Green: signed in.
    Good,
    /// Grey: offline.
    Neutral,
    /// Amber: connecting.
    Busy,
    /// Red: signed out.
    Bad,
}

impl ServerStatus {
    pub fn tone(self) -> StatusTone {
        match self {
            Self::SignedIn => StatusTone::Good,
            Self::Offline => StatusTone::Neutral,
            Self::Connecting => StatusTone::Busy,
            Self::SignedOut => StatusTone::Bad,
        }
    }

    /// The status dot's tooltip.
    pub fn tooltip(self) -> &'static str {
        match self {
            Self::SignedIn => "Signed in",
            Self::Offline => "Server not reachable \u{2014} working offline",
            Self::Connecting => "Connecting to the server\u{2026}",
            Self::SignedOut => "Signed out \u{2014} sign in again",
        }
    }
}

/// The account's state in Settings → Workspaces.
pub fn account_state_text(status: Option<ServerStatus>, locked: bool) -> &'static str {
    match (locked, status) {
        (true, _) => "Locked",
        (false, Some(ServerStatus::SignedIn)) => "Signed in",
        (false, Some(ServerStatus::Offline)) => "Offline \u{2014} the server is not reachable",
        (false, Some(ServerStatus::SignedOut)) => "Signed out",
        (false, Some(ServerStatus::Connecting) | None) => "Connecting\u{2026}",
    }
}

/// Change master password (server workspace).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerPasswordFlow {
    pub busy: bool,
    pub error: Option<String>,
    pub done: bool,
}

impl ServerPasswordFlow {
    /// Checks the form. `true`: change it now.
    pub fn submit(&mut self, current: &str, new: &str, confirm: &str) -> bool {
        if self.busy || self.done {
            return false;
        }
        if current.is_empty() {
            self.error = Some(ENTER_CURRENT.into());
            return false;
        }
        if let Err(issue) = check_new_password(new, confirm) {
            self.error = Some(password_issue_text(issue));
            return false;
        }
        if new == current {
            self.error = Some("The new password is the same as the current one.".into());
            return false;
        }
        self.error = None;
        self.busy = true;
        true
    }

    pub fn result(&mut self, r: Result<(), SyncError>) {
        self.busy = false;
        match r {
            Ok(()) => {
                self.done = true;
                self.error = None;
            }
            Err(e) => self.error = Some(e.user_message()),
        }
    }

    pub fn done_text(&self) -> &'static str {
        "Your master password is changed. Use the new one to unlock this workspace on \
         every computer. OpnTerm on your other computers was signed out of this account: \
         sign in there again with the new password. Your recovery key keeps working."
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TotpSetupStep {
    /// The master password (the server wants proof, not just a session).
    Password,
    /// The QR code and key; then a code from the app.
    Scan,
    /// The 10 recovery codes, shown once.
    Codes {
        stored: bool,
    },
    Done,
}

/// Turning two-factor on from Settings.
#[derive(Clone, Debug, PartialEq)]
pub struct TotpSetupFlow {
    pub step: TotpSetupStep,
    pub busy: bool,
    pub error: Option<String>,
}

impl Default for TotpSetupFlow {
    fn default() -> Self {
        TotpSetupFlow {
            step: TotpSetupStep::Password,
            busy: false,
            error: None,
        }
    }
}

impl TotpSetupFlow {
    /// `true`: start the setup with this password now.
    pub fn submit_password(&mut self, password: &str) -> bool {
        if self.busy || self.step != TotpSetupStep::Password {
            return false;
        }
        if password.is_empty() {
            self.error = Some(ENTER_CURRENT.into());
            return false;
        }
        self.error = None;
        self.busy = true;
        true
    }

    fn failed(&mut self, e: SyncError) {
        if e.is_signed_out() {
            self.step = TotpSetupStep::Done;
        }
        self.error = Some(e.user_message());
    }

    /// The server returned the secret (or refused).
    pub fn started(&mut self, r: Result<(), SyncError>) {
        self.busy = false;
        match r {
            Ok(()) => {
                self.error = None;
                self.step = TotpSetupStep::Scan;
            }
            Err(e) => self.failed(e),
        }
    }

    /// `Some(code)`: confirm with it now.
    pub fn submit_code(&mut self, input: &str) -> Option<String> {
        if self.busy || self.step != TotpSetupStep::Scan {
            return None;
        }
        match totp_digits(input) {
            Some(c) => {
                self.error = None;
                self.busy = true;
                Some(c)
            }
            None => {
                self.error = Some("Enter the 6-digit code from your authenticator app.".into());
                None
            }
        }
    }

    pub fn confirmed(&mut self, r: Result<(), SyncError>) {
        self.busy = false;
        match r {
            Ok(()) => {
                self.error = None;
                self.step = TotpSetupStep::Codes { stored: false };
            }
            Err(e) => self.failed(e),
        }
    }

    pub fn toggle_stored(&mut self) {
        if let TotpSetupStep::Codes { stored } = &mut self.step {
            *stored = !*stored;
        }
    }

    /// "Done" after the codes: needs "I've stored them".
    pub fn finish(&mut self) -> bool {
        if self.step == (TotpSetupStep::Codes { stored: true }) {
            self.step = TotpSetupStep::Done;
            true
        } else {
            false
        }
    }

    /// The recovery codes are on screen: no closing, no locking.
    pub fn shows_one_time_secret(&self) -> bool {
        matches!(self.step, TotpSetupStep::Codes { .. })
    }

    pub fn can_cancel(&self) -> bool {
        !self.busy && !self.shows_one_time_secret()
    }
}

/// Turning two-factor off: the password and a code (or a recovery code).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TotpDisableFlow {
    pub busy: bool,
    pub error: Option<String>,
    pub done: bool,
}

impl TotpDisableFlow {
    /// `Some(code)`: turn it off now with this code.
    pub fn submit(&mut self, password: &str, code: &str) -> Option<String> {
        if self.busy || self.done {
            return None;
        }
        if password.is_empty() {
            self.error = Some(ENTER_CURRENT.into());
            return None;
        }
        let code = totp_digits(code).or_else(|| {
            let c = code.trim();
            (!c.is_empty() && c.len() <= 64 && !c.chars().any(char::is_control))
                .then(|| c.to_string())
        });
        let Some(code) = code else {
            self.error = Some(
                "Enter the 6-digit code from your authenticator app, or a recovery code.".into(),
            );
            return None;
        };
        self.error = None;
        self.busy = true;
        Some(code)
    }

    pub fn result(&mut self, r: Result<(), SyncError>) {
        self.busy = false;
        match r {
            Ok(()) => {
                self.done = true;
                self.error = None;
            }
            Err(e) => self.error = Some(e.user_message()),
        }
    }
}

/// Whether two vault headers belong to the same account: the account key
/// sealed under the recovery key does not change with the password, and
/// differs between accounts. A reset with the recovery key makes a new
/// recovery key, so after one only the server's user id
/// ([`workspace_of_account`], [`apply_sign_in_again`]) still matches.
pub fn same_account(a: &VaultHeader, b: &VaultHeader) -> bool {
    a.is_server() && b.is_server() && a.by_recovery == b.by_recovery
}

/// The server workspace whose cached header is this account's.
pub fn account_workspace_by_header(data: &AppData, header: &VaultHeader) -> Option<WorkspaceId> {
    data.workspaces()
        .iter()
        .filter(|w| matches!(w.kind, WorkspaceKind::Server { .. }))
        .find(|w| data.header(w.id).is_some_and(|h| same_account(h, header)))
        .map(|w| w.id)
}

/// The server workspace of the account signed in as `user_id` with this
/// header: by the server's user id, or by the header (a workspace whose
/// account id is still a stand-in).
pub fn workspace_of_account(
    data: &AppData,
    header: &VaultHeader,
    user_id: Uuid,
) -> Option<WorkspaceId> {
    data.workspaces_of(AccountId(user_id))
        .into_iter()
        .next()
        .or_else(|| account_workspace_by_header(data, header))
}

/// Stores a new sign-in for an existing server workspace ("Sign in
/// again"): the fetched header replaces the cached one (the password may
/// have changed elsewhere), a locked workspace is unlocked with the
/// signed-in vault, and the session is saved. Refused (nothing changes)
/// when the account is not the workspace's.
pub fn apply_sign_in_again(
    data: &mut AppData,
    ws: WorkspaceId,
    vault: UnlockedVault,
    header: VaultHeader,
    record: &ServerSessionRecord,
) -> Result<(), String> {
    let cached = data
        .header(ws)
        .ok_or_else(|| "This workspace no longer exists.".to_string())?;
    // The same server user (also after a reset with the recovery key, which
    // changes the whole header), or the same account key.
    let same_user = header.is_server() && data.account_of(ws) == Some(AccountId(record.user_id));
    if !same_user && !same_account(cached, &header) {
        return Err(
            "That is a different account than this workspace\u{2019}s. To use it, add it as a \
             new workspace."
                .into(),
        );
    }
    let text = |e: crate::appdata::DataError| format!("The sign-in could not be saved: {e}");
    if data.header(ws) != Some(&header) {
        data.set_vault_header(ws, header).map_err(text)?;
    }
    if !data.is_unlocked(ws) {
        data.unlock_with(ws, vault).map_err(text)?;
    }
    // Signing in again never replaces a pinned sessions key: a swapped key
    // must be trusted by hand (see `pin_sessions_key`).
    let mut record = record.clone();
    if let Some(pinned) = data
        .server_session(ws)
        .ok()
        .flatten()
        .and_then(|r| r.sessions_key)
    {
        record.sessions_key = Some(pinned);
    }
    data.save_server_session(ws, &record).map_err(text)?;
    data.set_server_status(ws, ServerStatus::SignedIn);
    Ok(())
}

/// Pins the server's sessions key for the workspace's account: the first
/// time this device sees it, or when the person trusts a new key after
/// comparing fingerprints.
pub fn pin_sessions_key(data: &mut AppData, ws: WorkspaceId, key: [u8; 32]) -> Result<(), String> {
    let text = |e: crate::appdata::DataError| format!("The key could not be saved: {e}");
    let mut record = data
        .server_session(ws)
        .map_err(text)?
        .ok_or_else(|| "Sign in to this workspace first.".to_string())?;
    record.sessions_key = Some(key);
    data.save_server_session(ws, &record).map_err(text)
}

/// A row of the admin's user list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminUserRow {
    pub id: Uuid,
    pub email: String,
    /// "admin · two-factor on · disabled"
    pub details: String,
    /// "Created 30 Nov 2025"
    pub created: String,
    /// The signed-in admin.
    pub you: bool,
    pub can_toggle: bool,
    /// The button: its label and the `disabled` value it sets. `None` for
    /// yourself (the server refuses that too).
    pub action: Option<(&'static str, bool)>,
    /// The server-sessions button: its label and the `allowed` value it
    /// sets (shown only while the server offers a level).
    pub sessions_action: (&'static str, bool),
}

pub use opnterm_sync::pin::{SessionsKeyView, sessions_key_view};

/// A row of "Running on the server".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningRow {
    /// The host's name, or where the server connected when this vault
    /// doesn't have the host.
    pub name: String,
    /// "vim · started 5 min ago · 1 device attached"
    pub details: String,
    /// A terminal of a host in this vault: it can be attached to.
    pub can_attach: bool,
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn ago_text(now: i64, then: i64) -> String {
    let s = (now - then).max(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        _ => {
            let d = s / 86_400;
            format!("{d} day{} ago", if d == 1 { "" } else { "s" })
        }
    }
}

/// The row for `r`; `name`: the host's name in this vault, if it is there.
pub fn running_row(
    r: &opnterm_proto::server_sessions::Running,
    name: Option<&str>,
    now: i64,
) -> RunningRow {
    use opnterm_proto::server_sessions::Kind;
    let what = match (r.kind, r.title.as_deref().map(str::trim)) {
        (Kind::Files, _) => "Files".to_string(),
        (_, Some(t)) if !t.is_empty() => t.to_string(),
        _ => "Terminal".to_string(),
    };
    let viewers = match r.viewers {
        0 => "nobody attached".to_string(),
        1 => "1 device attached".to_string(),
        n => format!("{n} devices attached"),
    };
    RunningRow {
        name: name.map_or_else(|| format!("{}:{}", r.address, r.port), str::to_string),
        details: format!(
            "{what} \u{b7} started {} \u{b7} {viewers}",
            ago_text(now, r.started)
        ),
        can_attach: r.kind == Kind::Terminal && name.is_some(),
    }
}

fn date_text(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%-d %b %Y")
                .to_string()
        })
        .unwrap_or_else(|| "unknown".into())
}

pub fn admin_rows(users: &[AdminUser], me: Uuid) -> Vec<AdminUserRow> {
    users
        .iter()
        .map(|u| {
            let you = u.id == me;
            let mut details = vec![if u.is_admin { "admin" } else { "member" }];
            details.push(if u.totp_enabled {
                "two-factor on"
            } else {
                "two-factor off"
            });
            if u.disabled {
                details.push("disabled");
            }
            if u.server_sessions {
                details.push("server sessions allowed");
            }
            AdminUserRow {
                id: u.id,
                email: clean_text(&u.email),
                details: details.join(" \u{b7} "),
                created: format!("Created {}", date_text(u.created_at)),
                you,
                can_toggle: !you,
                action: (!you).then_some(if u.disabled {
                    ("Enable", false)
                } else {
                    ("Disable", true)
                }),
                sessions_action: if u.server_sessions {
                    ("Stop server sessions", false)
                } else {
                    ("Allow server sessions", true)
                },
            }
        })
        .collect()
}

/// Server-written text, cleaned for display.
fn clean_text(s: &str) -> String {
    opnterm_sync::server_text(s)
}

/// Under a new invite link.
pub fn invite_expiry_text(expires_at: i64) -> String {
    format!(
        "Single use, expires {}. Send it to the person who should join.",
        date_text(expires_at)
    )
}

/// The account is not (or no longer) an admin: hide the admin group.
pub fn admin_forbidden(e: &SyncError) -> bool {
    e.code() == Some(ErrorCode::Forbidden)
}

/// A live server session as the lock sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionLockState {
    /// A call (or refresh) with it is running.
    pub busy: bool,
    /// Its refresh token was rotated this many times…
    pub rotation: u64,
    /// …and the token of this rotation is stored.
    pub saved_rotation: u64,
}

/// Whether locking must wait for server work: a call that may still rotate
/// the refresh token, a rotated token not stored yet (locking would lose it
/// and the next unlock would send the used one again, which revokes the
/// session), or a session resume in flight.
pub fn lock_must_wait(sessions: &[SessionLockState], resume_running: bool) -> bool {
    resume_running || sessions.iter().any(SessionLockState::unsettled)
}

/// An invite link as the admin sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteLinkView {
    /// Safe to show and copy.
    pub url: String,
    /// The link points somewhere else than this workspace's server.
    pub warning: Option<String>,
}

/// Checks the invite link the server returned: shown only if it is an
/// http(s) link; a warning when its host is not the workspace's server
/// (e.g. the server's public URL is set to another name).
pub fn invite_link_view(url: &str, workspace_url: &str) -> Result<InviteLinkView, String> {
    let bad = || "The server returned an invite link OpnTerm does not understand.".to_string();
    let clean = opnterm_sync::server_text(url);
    if clean != url.trim() || !(clean.starts_with("https://") || clean.starts_with("http://")) {
        return Err(bad());
    }
    let link = opnterm_sync::ServerAddress::parse(&clean).map_err(|_| bad())?;
    if !matches!(link.token, Some(opnterm_sync::JoinToken::Invite(_))) {
        return Err(bad());
    }
    let ours = opnterm_sync::ServerAddress::parse(workspace_url).ok();
    let warning = match ours {
        Some(o) if o.display_host() != link.display_host() => Some(format!(
            "This link points to {}, not {}. Check the server\u{2019}s public URL setting \
             before sending it.",
            link.display_host(),
            o.display_host()
        )),
        _ => None,
    };
    Ok(InviteLinkView {
        url: clean,
        warning,
    })
}

impl SessionLockState {
    /// A call runs, or a rotated refresh token is not stored yet.
    pub fn unsettled(&self) -> bool {
        self.busy || self.rotation > self.saved_rotation
    }
}

/// What to do with a live session after a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettleAction {
    /// Nothing new to store.
    Keep,
    /// Store the rotated refresh token now (then `saved_rotation` follows).
    Store,
    /// Sign the session out and drop it: the server ended it, or its new
    /// refresh token could not be stored (kept, it would hold the lock off
    /// for good and could not be resumed).
    SignOut,
}

/// `stored`: the result of storing the rotated token (`None` before
/// trying, `Some(false)` when it failed or there is no record).
pub fn settle_action(signed_out: bool, s: SessionLockState, stored: Option<bool>) -> SettleAction {
    if signed_out || stored == Some(false) {
        SettleAction::SignOut
    } else if s.rotation > s.saved_rotation && stored.is_none() {
        SettleAction::Store
    } else {
        SettleAction::Keep
    }
}

/// The longest an auto-lock or a manual lock waits for server work.
pub const LOCK_DEFER_MAX_SECS: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockDecision {
    /// Nothing to wait for: lock.
    Lock,
    /// Wait for server work (the lock timer tries again).
    Wait,
    /// Lock now anyway; the sessions with unfinished work are signed out
    /// (their record cleared), so the next unlock never resumes with a
    /// refresh token that may already be used.
    Force,
}

/// `forced`: the computer sleeps or its screen locks (never waits);
/// `must_wait`: [`lock_must_wait`]; `waited_secs`: how long this lock has
/// been waiting.
pub fn lock_decision(forced: bool, must_wait: bool, waited_secs: u64) -> LockDecision {
    if !must_wait {
        LockDecision::Lock
    } else if forced || waited_secs >= LOCK_DEFER_MAX_SECS {
        LockDecision::Force
    } else {
        LockDecision::Wait
    }
}
