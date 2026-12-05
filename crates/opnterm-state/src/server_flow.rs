// SPDX-License-Identifier: GPL-3.0-or-later
//! "Add workspace" → "Connect to a server": the steps of the dialog, form
//! checks and texts. The network calls and key derivation run elsewhere
//! (`opnterm-sync` on the app's runtime); this state machine only takes
//! their results.

use std::collections::HashMap;

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::model::{Workspace, WorkspaceKind};
use opnterm_proto::{InfoResponse, normalize_email};
use opnterm_sync::{JoinToken, ServerAddress, SyncError, UrlSecurity, parse_join_token};

use crate::unlock::check_new_password;
use crate::vault_flow::password_issue_text;

/// How a server workspace is doing, shown next to its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerStatus {
    /// Signing in with the stored session.
    Connecting,
    SignedIn,
    /// The server could not be reached; the workspace works offline.
    Offline,
    /// The server ended this device's session: sign in again.
    SignedOut,
}

impl ServerStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::SignedIn => "signed in",
            Self::Offline => "offline",
            Self::SignedOut => "signed out",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountTab {
    SignIn,
    CreateAccount,
}

/// What comes after the account step succeeded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthNext {
    /// Signed in: the workspace is saved.
    Done,
    /// A 6-digit code (or a recovery code) is needed.
    TotpCode,
    /// The server requires two-factor and the account has none: set it up.
    TotpSetup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerStep {
    /// Local only or Connect to a server.
    Choose,
    /// The server address.
    Address,
    /// Plain HTTP to a local-network host: confirm before connecting.
    ConfirmHttp,
    /// Sign in or create an account.
    Account,
    /// A new account's recovery key, shown once.
    Recovery {
        stored: bool,
        then: AuthNext,
    },
    /// The second sign-in step.
    TotpCode {
        recovery_code: bool,
    },
    /// Two-factor setup (QR code, then a code).
    TotpSetup,
    /// The new two-factor recovery codes, shown once.
    RecoveryCodes {
        stored: bool,
    },
    Done,
}

/// What the dialog should do after "Continue" on the address step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddressAction {
    /// Nothing (an error is shown).
    Nothing,
    /// Run the server check on this address.
    Check(ServerAddress),
    /// Show the plain-HTTP warning first.
    ConfirmHttp,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AddServerFlow {
    pub step: ServerStep,
    /// A network call or key derivation is running; input is ignored.
    pub busy: bool,
    pub error: Option<String>,
    pub address: Option<ServerAddress>,
    pub info: Option<InfoResponse>,
    pub tab: AccountTab,
    plain_http_confirmed: bool,
    /// Set when the account step created a new account.
    created: bool,
    /// Accounts already added (server base URL, email): refused.
    existing: Vec<(String, String)>,
    /// Signing in again to an existing workspace (no tabs, no address).
    reauth: bool,
    /// The last sign-in used the installer's temporary password: the
    /// account's first sign-in happens on the server's web page.
    first_sign_in_on_web: bool,
}

impl Default for AddServerFlow {
    fn default() -> Self {
        AddServerFlow {
            step: ServerStep::Choose,
            busy: false,
            error: None,
            address: None,
            info: None,
            tab: AccountTab::SignIn,
            plain_http_confirmed: false,
            created: false,
            existing: Vec::new(),
            reauth: false,
            first_sign_in_on_web: false,
        }
    }
}

/// Shown when an account is added a second time.
pub const ALREADY_ADDED: &str = "This account is already added on this computer. To sign in \
     to it again, use Settings \u{2192} Workspaces.";

/// A setup link pasted for a server that makes its first account on its
/// web page.
pub const SETUP_ON_WEB: &str = "Setup links are for the server\u{2019}s web page. Open it in a \
     browser to create the admin account, then sign in here.";

/// The server workspace of this account (`base`: the server's base URL;
/// the workspace is named after the account's email).
pub fn account_workspace(workspaces: &[Workspace], base: &str, email: &str) -> Option<WorkspaceId> {
    let email = normalize_email(email)?;
    workspaces
        .iter()
        .find(|w| {
            matches!(&w.kind, WorkspaceKind::Server { url } if url == base)
                && normalize_email(&w.name).as_deref() == Some(email.as_str())
        })
        .map(|w| w.id)
}

/// "OpnTerm server 0.3.1 found · registration closed".
pub fn server_found_text(info: &InfoResponse) -> String {
    let reg = if info.setup_needed {
        "waiting for its first admin"
    } else if info.registration_open {
        "registration open"
    } else {
        "registration closed"
    };
    format!(
        "OpnTerm server {} found \u{b7} {reg}",
        server_version_text(&info.server_version)
    )
}

/// The version the server reports, if it looks like one (at most 32 of
/// `0-9 A-Z a-z . + -`), else "unknown": it is server-written text.
pub fn server_version_text(v: &str) -> &str {
    let ok = !v.is_empty()
        && v.len() <= 32
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'));
    if ok { v } else { "unknown" }
}

pub fn plain_http_warning(host: &str) -> String {
    format!(
        "{host} does not use HTTPS. Anyone on the network between you and it could read and \
         change what is sent: they could sign in to your account as you, copy your encrypted \
         vault and try to guess your master password, or pretend to be the server. Your master \
         password itself is never sent. Continue only on a network you trust."
    )
}

/// A unique name for a new local workspace: "Local", "Local 2", …
pub fn next_local_name(workspaces: &[Workspace], base: &str) -> String {
    let taken = |n: &str| workspaces.iter().any(|w| w.name == n);
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base} {i}"))
        .find(|n| !taken(n))
        .expect("some name is free")
}

/// The name of a new server workspace: the account's email.
pub fn server_workspace_name(email: &str) -> String {
    email.to_string()
}

/// Whether a server workspace for this address already exists.
pub fn has_server_workspace(workspaces: &[Workspace], base: &str) -> bool {
    workspaces
        .iter()
        .any(|w| matches!(&w.kind, WorkspaceKind::Server { url } if url == base))
}

/// Digits only, 6 of them (spaces and dashes are ignored).
pub fn totp_digits(input: &str) -> Option<String> {
    let d: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (d.len() == 6 && d.chars().all(|c| c.is_ascii_digit())).then_some(d)
}

/// The two-factor recovery codes as a text file the user can keep.
pub fn recovery_codes_file_text(codes: &[String], host: &str, email: &str) -> String {
    let mut s = format!(
        "OpnTerm two-factor recovery codes for {email} on {host}\n\n\
         Each code signs you in once instead of a code from your authenticator app.\n\
         Keep them somewhere safe.\n\n"
    );
    for c in codes {
        s.push_str(c);
        s.push('\n');
    }
    s
}

/// The modules of a QR code for `text` (row by row, `true` = dark) and the
/// width of a row. `None` if the text does not fit in a QR code.
pub fn qr_modules(text: &str) -> Option<(usize, Vec<bool>)> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let dark = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();
    Some((width, dark))
}

impl AddServerFlow {
    /// Starts on the address step (the user chose "Connect to a server").
    pub fn connect() -> Self {
        AddServerFlow {
            step: ServerStep::Address,
            ..Default::default()
        }
    }

    /// Refuses the accounts of these server workspaces (Add workspace).
    pub fn with_existing(mut self, workspaces: &[Workspace]) -> Self {
        self.existing = workspaces
            .iter()
            .filter_map(|w| match &w.kind {
                WorkspaceKind::Server { url } => {
                    Some((url.clone(), normalize_email(&w.name).unwrap_or_default()))
                }
                WorkspaceKind::Local => None,
            })
            .collect();
        self
    }

    /// Also refuses these accounts (server base URL, email), e.g.
    /// [`crate::AppData::account_pairs`].
    pub fn with_accounts(mut self, pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        self.existing.extend(
            pairs
                .into_iter()
                .map(|(u, e)| (u, normalize_email(&e).unwrap_or_default())),
        );
        self
    }

    /// Signing in again to a signed-out server workspace: straight to the
    /// sign-in form for its server. The email is the caller's to fill in.
    pub fn sign_in_again(address: ServerAddress, _email: &str) -> Self {
        AddServerFlow {
            step: ServerStep::Account,
            address: Some(address),
            plain_http_confirmed: true,
            reauth: true,
            ..Default::default()
        }
    }

    pub fn is_sign_in_again(&self) -> bool {
        self.reauth
    }

    /// The server makes its first account on its own web page (0.3.1 and
    /// later, which also report `browser_terminals`): the app does not
    /// create the first account or take a setup link there. Older servers
    /// keep the app's set-up.
    pub fn server_has_web_setup(&self) -> bool {
        self.info
            .as_ref()
            .is_some_and(|i| i.browser_terminals.is_some())
    }

    /// The account step shows "create the admin account on the web page"
    /// instead of the forms: the server has no accounts yet.
    pub fn setup_on_web(&self) -> bool {
        self.step == ServerStep::Account
            && !self.reauth
            && self.server_has_web_setup()
            && self.info.as_ref().is_some_and(|i| i.setup_needed)
    }

    /// The account step offers to open the server's web page: for its
    /// first account, or for the first sign-in of the installer's admin.
    pub fn offers_web_page(&self) -> bool {
        self.setup_on_web() || (self.step == ServerStep::Account && self.first_sign_in_on_web)
    }

    /// The server's web page, with the pasted setup link's token while the
    /// server has no accounts.
    pub fn web_page_url(&self) -> Option<String> {
        let a = self.address.as_ref()?;
        let fragment = match &a.token {
            Some(t @ JoinToken::Setup(_)) if self.setup_on_web() => {
                format!("#setup={}", t.token())
            }
            _ => String::new(),
        };
        Some(format!("{}/{fragment}", a.base))
    }

    fn already_added(&self, email: &str) -> bool {
        let base = self.address.as_ref().map(|a| a.base.as_str());
        self.existing
            .iter()
            .any(|(u, e)| Some(u.as_str()) == base && e == email)
    }

    /// "STEP 1 OF 2" over the dialog's title.
    pub fn step_label(&self) -> &'static str {
        match self.step {
            ServerStep::Choose | ServerStep::Address | ServerStep::ConfirmHttp => "STEP 1 OF 2",
            ServerStep::Done => "",
            _ => "STEP 2 OF 2",
        }
    }

    pub fn choose_server(&mut self) {
        if self.step == ServerStep::Choose {
            self.step = ServerStep::Address;
            self.error = None;
        }
    }

    /// Back to the address step (from the warning or the account step).
    pub fn back(&mut self) {
        if !self.reauth
            && !self.busy
            && matches!(self.step, ServerStep::ConfirmHttp | ServerStep::Account)
        {
            self.step = ServerStep::Address;
            self.error = None;
            self.info = None;
            self.first_sign_in_on_web = false;
        }
    }

    /// The user pressed Continue on the address step.
    pub fn submit_address(&mut self, input: &str) -> AddressAction {
        if self.busy || self.step != ServerStep::Address {
            return AddressAction::Nothing;
        }
        let addr = match ServerAddress::parse(input) {
            Ok(a) => a,
            Err(e) => {
                self.error = Some(e.user_message());
                return AddressAction::Nothing;
            }
        };
        let changed = self.address.as_ref().is_none_or(|a| a.base != addr.base);
        if changed {
            self.plain_http_confirmed = false;
        }
        self.error = None;
        match addr.security() {
            UrlSecurity::PublicHttp => {
                self.error = Some(
                    "OpnTerm connects to servers on the internet only over HTTPS. Use an \
                     https:// address."
                        .into(),
                );
                AddressAction::Nothing
            }
            UrlSecurity::PlainHttp if !self.plain_http_confirmed => {
                self.address = Some(addr);
                self.step = ServerStep::ConfirmHttp;
                AddressAction::ConfirmHttp
            }
            _ => {
                self.address = Some(addr.clone());
                self.busy = true;
                AddressAction::Check(addr)
            }
        }
    }

    /// The user accepted the plain-HTTP warning: check the server now.
    pub fn confirm_plain_http(&mut self) -> Option<ServerAddress> {
        if self.busy || self.step != ServerStep::ConfirmHttp {
            return None;
        }
        self.plain_http_confirmed = true;
        self.step = ServerStep::Address;
        self.busy = true;
        self.address.clone()
    }

    pub fn plain_http_confirmed(&self) -> bool {
        self.plain_http_confirmed
    }

    /// The result of `check_server`.
    pub fn server_checked(&mut self, r: Result<InfoResponse, SyncError>) {
        self.busy = false;
        match r {
            Ok(info) => {
                // A server with its own set-up page makes its first account
                // there; the app joins it with an invite link.
                let web_setup = info.browser_terminals.is_some();
                let token = self.address.as_ref().and_then(|a| a.token.as_ref());
                let create = match token {
                    Some(JoinToken::Invite(_)) => true,
                    Some(JoinToken::Setup(_)) => !web_setup,
                    None => info.setup_needed && !web_setup,
                };
                self.tab = if create {
                    AccountTab::CreateAccount
                } else {
                    AccountTab::SignIn
                };
                self.info = Some(info);
                self.error = None;
                self.first_sign_in_on_web = false;
                self.step = ServerStep::Account;
            }
            Err(e) => {
                self.error = Some(e.user_message());
                self.step = ServerStep::Address;
            }
        }
    }

    pub fn set_tab(&mut self, tab: AccountTab) {
        if !self.reauth && !self.busy && self.step == ServerStep::Account {
            self.tab = tab;
            self.error = None;
            self.first_sign_in_on_web = false;
        }
    }

    /// The token typed or pasted into the invite field, else the one from
    /// the pasted server link.
    fn token(&self, field: &str) -> Result<Option<JoinToken>, SyncError> {
        let setup_needed = self.info.as_ref().is_some_and(|i| i.setup_needed);
        match parse_join_token(field, setup_needed)? {
            Some(t) => Ok(Some(t)),
            None => Ok(self.address.as_ref().and_then(|a| a.token.clone())),
        }
    }

    /// Checks the sign-in form. `Some(name)`: sign in now, with the email
    /// or the user name.
    pub fn submit_sign_in(&mut self, email: &str, password: &str) -> Option<String> {
        if self.busy
            || self.step != ServerStep::Account
            || self.tab != AccountTab::SignIn
            || self.setup_on_web()
        {
            return None;
        }
        let Some(name) = opnterm_proto::LoginName::parse(email) else {
            self.error = Some(SyncError::BadLoginName.user_message());
            return None;
        };
        let email = name.as_str().to_string();
        if password.is_empty() {
            self.error = Some("Enter your master password.".into());
            return None;
        }
        if self.already_added(&email) {
            self.error = Some(ALREADY_ADDED.into());
            return None;
        }
        self.error = None;
        self.busy = true;
        self.created = false;
        Some(email)
    }

    /// Checks the create-account form. `Some`: create the account now.
    pub fn submit_create(
        &mut self,
        email: &str,
        password: &str,
        confirm: &str,
        token_field: &str,
    ) -> Option<(String, Option<JoinToken>)> {
        if self.busy
            || self.step != ServerStep::Account
            || self.tab != AccountTab::CreateAccount
            || self.setup_on_web()
        {
            return None;
        }
        let Some(email) = normalize_email(email) else {
            self.error = Some(SyncError::BadEmail.user_message());
            return None;
        };
        if self.already_added(&email) {
            self.error = Some(ALREADY_ADDED.into());
            return None;
        }
        if let Err(issue) = check_new_password(password, confirm) {
            self.error = Some(password_issue_text(issue));
            return None;
        }
        let token = match self.token(token_field) {
            Ok(t) => t,
            Err(e) => {
                self.error = Some(e.user_message());
                return None;
            }
        };
        if self.server_has_web_setup() && matches!(token, Some(JoinToken::Setup(_))) {
            self.error = Some(SETUP_ON_WEB.into());
            return None;
        }
        let info = self.info.as_ref();
        let needs_token = info.is_some_and(|i| i.setup_needed || !i.registration_open);
        if needs_token && token.is_none() {
            self.error = Some(if info.is_some_and(|i| i.setup_needed) {
                "Paste the setup link the server printed when it started.".into()
            } else {
                "This server needs an invite link. Ask its admin for one.".into()
            });
            return None;
        }
        self.error = None;
        self.busy = true;
        self.created = true;
        Some((email, token))
    }

    /// The result of `sign_in` or `create_account`.
    pub fn auth_result(&mut self, r: Result<AuthNext, SyncError>) {
        self.busy = false;
        self.first_sign_in_on_web = matches!(r, Err(SyncError::AccountSetupOnWeb));
        match r {
            Ok(next) if self.created => {
                self.error = None;
                self.step = ServerStep::Recovery {
                    stored: false,
                    then: next,
                };
            }
            Ok(next) => {
                self.error = None;
                self.step = Self::step_for(next);
            }
            Err(e) => self.error = Some(e.user_message()),
        }
    }

    fn step_for(next: AuthNext) -> ServerStep {
        match next {
            AuthNext::Done => ServerStep::Done,
            AuthNext::TotpCode => ServerStep::TotpCode {
                recovery_code: false,
            },
            AuthNext::TotpSetup => ServerStep::TotpSetup,
        }
    }

    pub fn toggle_stored(&mut self) {
        match &mut self.step {
            ServerStep::Recovery { stored, .. } | ServerStep::RecoveryCodes { stored } => {
                *stored = !*stored
            }
            _ => {}
        }
    }

    /// Continue after the recovery key or the recovery codes: needs "I've
    /// stored it". `true` when the step changed.
    pub fn continue_stored(&mut self) -> bool {
        match self.step {
            ServerStep::Recovery { stored: true, then } => {
                self.step = Self::step_for(then);
                true
            }
            ServerStep::RecoveryCodes { stored: true } => {
                self.step = ServerStep::Done;
                true
            }
            _ => false,
        }
    }

    /// The dialog holds a secret shown only once (the recovery key or the
    /// recovery codes): it must not be closed by locking.
    pub fn shows_one_time_secret(&self) -> bool {
        matches!(
            self.step,
            ServerStep::Recovery { .. } | ServerStep::RecoveryCodes { .. }
        )
    }

    pub fn use_recovery_code(&mut self, on: bool) {
        if !self.busy && matches!(self.step, ServerStep::TotpCode { .. }) {
            self.step = ServerStep::TotpCode { recovery_code: on };
            self.error = None;
        }
    }

    /// Checks a typed code. `Some(code)`: send it now.
    pub fn submit_code(&mut self, input: &str) -> Option<String> {
        if self.busy {
            return None;
        }
        let code = match self.step {
            ServerStep::TotpCode {
                recovery_code: true,
            } => {
                let c = input.trim();
                (!c.is_empty() && c.len() <= 64).then(|| c.to_string())
            }
            ServerStep::TotpCode {
                recovery_code: false,
            }
            | ServerStep::TotpSetup => totp_digits(input),
            _ => return None,
        };
        match code {
            Some(c) => {
                self.error = None;
                self.busy = true;
                Some(c)
            }
            None => {
                self.error = Some(match self.step {
                    ServerStep::TotpCode {
                        recovery_code: true,
                    } => "Enter one of your recovery codes.".into(),
                    _ => "Enter the 6-digit code from your authenticator app.".into(),
                });
                None
            }
        }
    }

    /// The result of sending a code. `start_over`: the sign-in can't be
    /// retried (the challenge ended); back to the account step.
    pub fn code_result(&mut self, r: Result<(), SyncError>, start_over: bool) {
        self.busy = false;
        match r {
            Ok(()) => {
                self.error = None;
                self.step = if self.step == ServerStep::TotpSetup {
                    ServerStep::RecoveryCodes { stored: false }
                } else {
                    ServerStep::Done
                };
            }
            Err(e) => {
                let mut msg = e.user_message();
                if start_over {
                    msg.push_str(" Sign in again.");
                    self.step = ServerStep::Account;
                    self.tab = AccountTab::SignIn;
                }
                self.error = Some(msg);
            }
        }
    }

    /// A step's background work failed in a way that only needs a message
    /// (e.g. loading the two-factor QR code, saving the workspace).
    pub fn fail(&mut self, message: String) {
        self.busy = false;
        self.error = Some(message);
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }
}

/// The name this computer gives the server for its session (shown in the
/// device list): the host name without `.local`, else the platform.
pub fn device_name(hostname: &str) -> String {
    let h = hostname.trim();
    let h = h.strip_suffix(".local").unwrap_or(h).trim();
    if h.is_empty() {
        if cfg!(target_os = "macos") {
            "Mac".into()
        } else {
            "Computer".into()
        }
    } else {
        h.chars().filter(|c| !c.is_control()).take(64).collect()
    }
}

/// What to do with the result of a session resume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeVerdict {
    /// Same unlock as when it started: store the new refresh token.
    Apply,
    /// The workspace was locked and unlocked again meanwhile, and no other
    /// resume ran (one per workspace): the result is still the newest
    /// session, so store it as well.
    ApplyLate,
    /// The workspace is locked now: the new refresh token cannot be stored.
    /// Sign that session out.
    Stale,
}

/// What an unlocked server workspace needs when the data changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeStart {
    /// Resume its session from the stored refresh token.
    Start,
    /// A resume from an earlier unlock is still running: show
    /// "connecting" and let it finish.
    ShowConnecting,
    Nothing,
}

/// `status`: the workspace's sign-in state (`None` right after an
/// unlock); `running`: a resume is in flight; `unlocked`.
pub fn resume_start(status: Option<ServerStatus>, running: bool, unlocked: bool) -> ResumeStart {
    match (unlocked, status, running) {
        (true, None, false) => ResumeStart::Start,
        (true, None, true) => ResumeStart::ShowConnecting,
        _ => ResumeStart::Nothing,
    }
}

/// Session resumes in flight, one per account at most. A refresh token is
/// single-use (reuse revokes the session), so a second resume with the same
/// token while the first is running would sign the device out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResumeTracker {
    /// Account -> the unlock generation the resume started in.
    in_flight: HashMap<AccountId, u64>,
}

impl ResumeTracker {
    /// Starts a resume for the account in unlock generation `generation`; `false`
    /// if one is already running for the account (whatever its generation).
    pub fn start(&mut self, account: AccountId, generation: u64) -> bool {
        if self.in_flight.contains_key(&account) {
            return false;
        }
        self.in_flight.insert(account, generation);
        true
    }

    pub fn is_running(&self, account: AccountId) -> bool {
        self.in_flight.contains_key(&account)
    }

    /// The accounts with a resume in flight.
    pub fn running(&self) -> Vec<AccountId> {
        self.in_flight.keys().copied().collect()
    }

    /// Any resume in flight (locking waits for it).
    pub fn any_running(&self) -> bool {
        !self.in_flight.is_empty()
    }

    /// The resume of the account ended; `current` is the account's unlock
    /// generation now (`None` while locked).
    pub fn finish(&mut self, account: AccountId, current: Option<u64>) -> ResumeVerdict {
        match (self.in_flight.remove(&account), current) {
            (Some(g), Some(c)) if g == c => ResumeVerdict::Apply,
            (Some(_), Some(_)) => ResumeVerdict::ApplyLate,
            _ => ResumeVerdict::Stale,
        }
    }
}
