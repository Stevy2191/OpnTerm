// SPDX-License-Identifier: GPL-3.0-or-later
//! "Add workspace" (mockup 4): Local only, or Connect to a server → sign
//! in or create an account → the recovery key → two-factor. The steps are
//! [`AddServerFlow`] in `opnterm-state`; network calls and key derivation
//! run on the app's tokio runtime (`spawn_async`), never on this thread.

use std::sync::Arc;

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::model::WorkspaceKind;
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_state::{
    ALREADY_ADDED, AccountTab, AddServerFlow, AddressAction, AppData, AuthNext, ServerStep,
    apply_sign_in_again, device_name, next_local_name, plain_http_warning, qr_modules,
    recovery_codes_file_text, recovery_file_text, server_found_text, server_workspace_name,
    workspace_of_account,
};
use opnterm_sync::{
    CreateOutcome, HttpTransport, PendingSignIn, ServerAddress, ServerClient, SignInOutcome,
    SignedIn, SyncError, check_server, complete_totp, confirm_totp_setup, create_account, sign_in,
    start_totp_setup,
};
use opnterm_vault::KdfParams;
use zeroize::Zeroizing;

use crate::AppSettings;
use crate::dialogs::Dismissed;
use crate::modal::ModalLayer;
use crate::offload::spawn_async;
use crate::recover_dialog::{ForgotPasswordDialog, Recovered};
use crate::server_sessions::{Client, HeldSecrets, LiveSession, ServerSessions, client_for};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::vault_dialogs::{SetupDialog, write_private};
use crate::widgets::{
    ButtonKind, backdrop, button, caption, checkbox, disabled, error_text, field, modal_footer,
    modal_panel,
};

/// The two-factor secret being set up: shown as a QR code and as text.
struct TotpSetupView {
    secret: Secret,
    qr: Option<(usize, Vec<bool>)>,
}

pub struct AddWorkspaceDialog {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    flow: AddServerFlow,
    url: Entity<TextField>,
    email: Entity<TextField>,
    password: Entity<TextField>,
    confirm: Entity<TextField>,
    token: Entity<TextField>,
    code: Entity<TextField>,
    client: Option<Arc<Client>>,
    /// The signed-in account's email (normalized).
    account_email: String,
    pending: Option<PendingSignIn>,
    /// A new account's recovery key, shown once.
    recovery: Option<Secret>,
    totp: Option<TotpSetupView>,
    /// New two-factor recovery codes, shown once.
    recovery_codes: Option<Zeroizing<Vec<String>>>,
    /// Set once the workspace is saved.
    saved: bool,
    /// Signing in again to this existing workspace.
    reauth: Option<WorkspaceId>,
    /// The step whose field last got the keyboard.
    focused_step: Option<ServerStep>,
    /// Signed in, but saving the workspace failed.
    save_error: Option<String>,
    note: Option<String>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for AddWorkspaceDialog {}

impl Focusable for AddWorkspaceDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.flow.step {
            ServerStep::Address => self.url.focus_handle(cx),
            ServerStep::Account if self.flow.setup_on_web() => self.focus.clone(),
            ServerStep::Account if self.reauth.is_some() => self.password.focus_handle(cx),
            ServerStep::Account => self.email.focus_handle(cx),
            ServerStep::TotpCode { .. } | ServerStep::TotpSetup => self.code.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

pub(crate) fn title(t: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(17.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(t.into())
}

fn text_field(placeholder: &str, cx: &mut App) -> Entity<TextField> {
    let p = placeholder.to_string();
    cx.new(|cx| TextField::new("", cx).placeholder(p))
}

fn masked(placeholder: &str, cx: &mut App) -> Entity<TextField> {
    let p = placeholder.to_string();
    cx.new(|cx| TextField::new("", cx).masked().placeholder(p))
}

pub(crate) fn this_device() -> String {
    device_name(&gethostname::gethostname().to_string_lossy())
}

impl AddWorkspaceDialog {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("https://opnterm.example.net")
        });
        let email = text_field("you@example.net", cx);
        let password = masked("Master password", cx);
        let confirm = masked("Repeat the password", cx);
        let token = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("https://\u{2026}/invite/\u{2026}")
        });
        let code = cx.new(|cx| TextField::new("", cx).mono().placeholder("123456"));
        let mut subs: Vec<Subscription> = [&url, &email, &password, &confirm, &token, &code]
            .into_iter()
            .map(|f| {
                cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                    TextFieldEvent::Submit => this.submit(cx),
                    TextFieldEvent::Cancel => this.cancel(cx),
                    TextFieldEvent::Changed => {}
                })
            })
            .collect();
        let id = cx.entity_id();
        subs.push(cx.on_release(move |_, cx| HeldSecrets::set(id, false, cx)));
        let flow = AddServerFlow::default()
            .with_existing(data.read(cx).workspaces())
            .with_accounts(data.read(cx).account_pairs());
        AddWorkspaceDialog {
            data,
            modals,
            flow,
            url,
            email,
            password,
            confirm,
            token,
            code,
            client: None,
            account_email: String::new(),
            pending: None,
            recovery: None,
            totp: None,
            recovery_codes: None,
            saved: false,
            reauth: None,
            focused_step: None,
            save_error: None,
            note: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// Starts on the server address (skipping Local / Server).
    pub fn connect(mut self) -> Self {
        self.flow.choose_server();
        self
    }

    /// "Sign in again" to the signed-out server workspace `ws`: its server
    /// and email are filled in; a successful sign-in is stored in the same
    /// workspace (and unlocks it). `None` if `ws` is not a server workspace.
    pub fn sign_in_again(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        ws: WorkspaceId,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let w = data.read(cx).workspace(ws)?.clone();
        let WorkspaceKind::Server { url } = &w.kind else {
            return None;
        };
        let addr = ServerAddress::parse(url).ok()?;
        let client = client_for(url).ok()?;
        Some(cx.new(|cx| {
            let mut this = Self::new(data, modals, cx);
            this.flow = AddServerFlow::sign_in_again(addr, &w.name);
            this.client = Some(client);
            this.reauth = Some(ws);
            let email = w.name.clone();
            this.email.update(cx, |f, cx| f.set_text(&email, cx));
            this
        }))
    }

    /// The dialog shows a secret it shows only once; locking must wait.
    pub fn shows_one_time_secret(&self) -> bool {
        self.flow.shows_one_time_secret()
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.flow.busy || self.flow.shows_one_time_secret() {
            return;
        }
        if self.flow.step == ServerStep::ConfirmHttp {
            self.flow.back();
            cx.notify();
            return;
        }
        cx.emit(Dismissed);
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.flow.step {
            ServerStep::Choose => {}
            ServerStep::Address => self.continue_address(cx),
            ServerStep::ConfirmHttp => {
                if let Some(addr) = self.flow.confirm_plain_http() {
                    self.check(addr, cx);
                }
            }
            ServerStep::Account if self.flow.setup_on_web() => self.open_web_page(cx),
            ServerStep::Account => match self.flow.tab {
                AccountTab::SignIn => self.sign_in(cx),
                AccountTab::CreateAccount => self.create(cx),
            },
            ServerStep::TotpCode { .. } | ServerStep::TotpSetup => self.send_code(cx),
            ServerStep::Recovery { .. } | ServerStep::RecoveryCodes { .. } => {
                self.continue_stored(cx)
            }
            ServerStep::Done => cx.emit(Dismissed),
        }
        cx.notify();
    }

    fn choose_local(&mut self, cx: &mut Context<Self>) {
        let name = next_local_name(
            self.data.read(cx).workspaces(),
            Theme::get(cx).strings.get("local_workspace", false),
        );
        let data = self.data.clone();
        let view =
            cx.new(|cx| SetupDialog::new(data, name, KdfParams::default(), cx).for_new_workspace());
        cx.emit(Dismissed);
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn continue_address(&mut self, cx: &mut Context<Self>) {
        let input = self.url.read(cx).text().to_string();
        match self.flow.submit_address(&input) {
            AddressAction::Check(addr) => self.check(addr, cx),
            AddressAction::ConfirmHttp | AddressAction::Nothing => {}
        }
    }

    fn check(&mut self, addr: ServerAddress, cx: &mut Context<Self>) {
        let client = match HttpTransport::new(&addr, self.flow.plain_http_confirmed()) {
            Ok(t) => Arc::new(ServerClient::new(t)),
            Err(e) => {
                self.flow.server_checked(Err(e));
                return;
            }
        };
        self.client = Some(client.clone());
        let rx = spawn_async(cx, async move { check_server(&client).await });
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                let ok = r.is_ok();
                this.flow.server_checked(r);
                if ok
                    && let Some(t) = this.flow.address.as_ref().and_then(|a| a.token.clone())
                    && this.token.read(cx).text().is_empty()
                {
                    let t = t.token().to_string();
                    this.token.update(cx, |f, cx| f.set_text(&t, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the server's web page: its first account, or the first
    /// sign-in of the installer's admin, is made there.
    fn open_web_page(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self.flow.web_page_url() {
            crate::settings::open_link(&url, cx);
            self.note = Some(format!(
                "Opened {} in your browser. Come back here when you\u{2019}re done.",
                self.host()
            ));
        }
    }

    /// Asks the server again (after its first account was made on its
    /// web page).
    fn check_again(&mut self, cx: &mut Context<Self>) {
        if self.flow.busy {
            return;
        }
        let Some(addr) = self.flow.address.clone() else {
            return;
        };
        self.note = None;
        self.flow.set_busy(true);
        self.check(addr, cx);
    }

    /// Signs in with `password` (after a reset with the recovery key).
    pub fn sign_in_with(&mut self, password: &Secret, cx: &mut Context<Self>) {
        self.flow.set_tab(AccountTab::SignIn);
        self.password
            .update(cx, |f, cx| f.set_text(password.expose(), cx));
        self.sign_in(cx);
        cx.notify();
    }

    /// "Forgot master password?": the recovery key sets a new one, then
    /// this dialog signs in with it.
    fn forgot_password(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let email = self.email.read(cx).text().to_string();
        let view = ForgotPasswordDialog::for_sign_in(
            self.data.clone(),
            self.modals.clone(),
            client,
            self.host(),
            &email,
            cx,
        );
        self._subs.push(
            cx.subscribe(&view, |this: &mut Self, _, r: &Recovered, cx| {
                let email = r.email.clone();
                this.email.update(cx, |f, cx| f.set_text(&email, cx));
                this.sign_in_with(&r.password, cx);
            }),
        );
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn clear_passwords(&mut self, cx: &mut Context<Self>) {
        self.password.update(cx, |f, cx| f.set_text("", cx));
        self.confirm.update(cx, |f, cx| f.set_text("", cx));
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let pw = Secret::from(self.password.read(cx).text().to_string());
        let email = self.email.read(cx).text().to_string();
        let Some(email) = self.flow.submit_sign_in(&email, pw.expose()) else {
            return;
        };
        let Some(client) = self.client.clone() else {
            self.flow.fail("Check the server address first.".into());
            return;
        };
        self.account_email = email.clone();
        let device = this_device();
        let rx = spawn_async(cx, async move {
            sign_in(&client, &email, pw.expose(), &device).await
        });
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.clear_passwords(cx);
                let next = r.and_then(|o| this.take_outcome(o, cx));
                this.flow.auth_result(next);
                this.after_step(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let pw = Secret::from(self.password.read(cx).text().to_string());
        let again = Secret::from(self.confirm.read(cx).text().to_string());
        let email = self.email.read(cx).text().to_string();
        let token_text = self.token.read(cx).text().to_string();
        let Some((email, token)) =
            self.flow
                .submit_create(&email, pw.expose(), again.expose(), &token_text)
        else {
            return;
        };
        let Some(client) = self.client.clone() else {
            self.flow.fail("Check the server address first.".into());
            return;
        };
        self.account_email = email.clone();
        let device = this_device();
        let rx = spawn_async(cx, async move {
            create_account(&client, &email, pw.expose(), &device, token).await
        });
        cx.spawn(async move |this, cx| {
            let r: Result<CreateOutcome, SyncError> =
                rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.clear_passwords(cx);
                let next = r.and_then(|o| {
                    this.recovery = Some(Secret::from(o.recovery.to_display()));
                    this.take_outcome(o.next, cx)
                });
                this.flow.auth_result(next);
                this.after_step(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves a signed-in account, or keeps the pending sign-in. An account
    /// the installer made chooses its master password on the server's web
    /// page first.
    fn take_outcome(
        &mut self,
        o: SignInOutcome,
        cx: &mut Context<Self>,
    ) -> Result<AuthNext, SyncError> {
        Ok(match o {
            SignInOutcome::SignedIn(s) => {
                self.save(s, cx);
                AuthNext::Done
            }
            SignInOutcome::TotpRequired(p) => {
                self.pending = Some(p);
                AuthNext::TotpCode
            }
            SignInOutcome::TotpSetupRequired(p) => {
                self.pending = Some(p);
                AuthNext::TotpSetup
            }
            SignInOutcome::AccountSetupRequired(_) => {
                return Err(SyncError::AccountSetupOnWeb);
            }
        })
    }

    /// Stores the workspace (cached header, session record) unlocked.
    fn save(&mut self, s: SignedIn, cx: &mut Context<Self>) {
        let (Some(addr), Some(client)) = (self.flow.address.clone(), self.client.clone()) else {
            return;
        };
        // Signed in with the user name: the account is named by its email.
        self.account_email = s.session.user.email.clone();
        let record = ServerSessionRecord {
            email: self.account_email.clone(),
            user_id: s.session.user.id,
            refresh_token: s.session.refresh_token.clone(),
            device_name: this_device(),
            // Pinned on first sign-in, like an SSH host key.
            sessions_key: self
                .flow
                .info
                .as_ref()
                .and_then(|i| i.sessions_key.as_ref())
                .and_then(|k| k.as_bytes().try_into().ok()),
        };
        let name = server_workspace_name(&self.account_email);
        let SignedIn {
            vault,
            header,
            session,
        } = s;
        if let Some(ws) = self.reauth {
            let old_account = self.data.read(cx).account_of(ws);
            let saved = self.data.update(cx, |d, cx| {
                let r = apply_sign_in_again(d, ws, vault, header, &record);
                cx.notify();
                r
            });
            match saved {
                Ok(()) => {
                    self.saved = true;
                    // Signed in already (the password changed elsewhere):
                    // end the session this one replaces.
                    if let Some(old_account) = old_account {
                        if let Some((old_client, old)) = ServerSessions::live(old_account, cx) {
                            drop(spawn_async(cx, async move {
                                opnterm_sync::sign_out(&old_client, &old).await
                            }));
                        }
                        ServerSessions::remove(old_account, cx);
                    }
                    if let Some(a) = self.data.read(cx).account_of(ws) {
                        ServerSessions::insert(a, LiveSession::new(client, session), cx);
                    }
                    crate::recover_dialog::check_admin_recovery(
                        self.data.clone(),
                        self.modals.clone(),
                        ws,
                        cx,
                    );
                }
                Err(e) => {
                    self.save_error = Some(e);
                    drop(spawn_async(cx, async move {
                        opnterm_sync::logout(&client, &session).await
                    }));
                }
            }
            return;
        }
        // The same account under another name or address: refused, and the
        // new session ended again.
        if workspace_of_account(self.data.read(cx), &header, record.user_id).is_some() {
            self.save_error = Some(ALREADY_ADDED.into());
            drop(spawn_async(cx, async move {
                opnterm_sync::logout(&client, &session).await
            }));
            return;
        }
        let saved = self.data.update(cx, |d, cx| {
            let r = d.add_server_workspace(&name, &addr.base, vault, header, &record);
            cx.notify();
            r
        });
        match saved {
            Ok(ws) => {
                self.saved = true;
                // It is unlocked: open it, not a workspace that may still
                // ask for a password.
                AppSettings::update(cx, |s| s.sidebar_workspace = Some(ws));
                if let Some(a) = self.data.read(cx).account_of(ws) {
                    ServerSessions::insert(a, LiveSession::new(client, session), cx);
                }
                crate::recover_dialog::check_admin_recovery(
                    self.data.clone(),
                    self.modals.clone(),
                    ws,
                    cx,
                );
            }
            Err(e) => {
                self.save_error = Some(format!(
                    "Signed in, but the workspace could not be saved: {e}"
                ))
            }
        }
    }

    /// Work a step needs when it starts; closes the dialog when done.
    fn after_step(&mut self, cx: &mut Context<Self>) {
        // A recovery key or codes on screen block locking from this moment
        // (render keeps it current too).
        HeldSecrets::set(cx.entity_id(), self.flow.shows_one_time_secret(), cx);
        match self.flow.step {
            ServerStep::TotpSetup if self.totp.is_none() => self.load_totp_setup(cx),
            ServerStep::Done => match self.save_error.take() {
                Some(e) => self.flow.fail(e),
                None => cx.emit(Dismissed),
            },
            _ => {}
        }
    }

    fn load_totp_setup(&mut self, cx: &mut Context<Self>) {
        let (Some(client), Some(pending)) = (self.client.clone(), self.pending.take()) else {
            return;
        };
        self.flow.set_busy(true);
        let rx = spawn_async(cx, async move {
            let r = start_totp_setup(&client, &pending).await;
            (r, pending)
        });
        cx.spawn(async move |this, cx| {
            let Ok((r, pending)) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.pending = Some(pending);
                this.flow.set_busy(false);
                match r {
                    Ok(setup) => {
                        this.totp = Some(TotpSetupView {
                            qr: qr_modules(&setup.otpauth_url),
                            secret: Secret::from(setup.secret_base32),
                        });
                    }
                    Err(e) => this.flow.fail(e.user_message()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn send_code(&mut self, cx: &mut Context<Self>) {
        let text = self.code.read(cx).text().to_string();
        let Some(code) = self.flow.submit_code(&text) else {
            return;
        };
        let (Some(client), Some(pending)) = (self.client.clone(), self.pending.take()) else {
            self.flow.code_result(Err(interrupted()), true);
            return;
        };
        let setup = self.flow.step == ServerStep::TotpSetup;
        let rx = spawn_async(cx, async move {
            if setup {
                confirm_totp_setup(&client, pending, &code)
                    .await
                    .map(|(s, codes)| (s, Some(codes)))
            } else {
                complete_totp(&client, pending, &code)
                    .await
                    .map(|s| (s, None))
            }
        });
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err((interrupted(), None)));
            let _ = this.update(cx, |this, cx| {
                this.code.update(cx, |f, cx| f.set_text("", cx));
                match r {
                    Ok((s, codes)) => {
                        this.save(s, cx);
                        this.recovery_codes = codes.map(Zeroizing::new);
                        this.flow.code_result(Ok(()), false);
                    }
                    Err((e, pending)) => {
                        let start_over = pending.is_none();
                        this.pending = pending;
                        this.flow.code_result(Err(e), start_over);
                    }
                }
                this.after_step(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn continue_stored(&mut self, cx: &mut Context<Self>) {
        let was_codes = matches!(self.flow.step, ServerStep::RecoveryCodes { .. });
        if self.flow.continue_stored() {
            if was_codes {
                self.recovery_codes = None;
            } else {
                self.recovery = None;
            }
            self.note = None;
            self.after_step(cx);
        }
    }

    /// The one-time secret on screen, as text to copy or save.
    fn secret_text(&self) -> Option<String> {
        match self.flow.step {
            ServerStep::Recovery { .. } => self.recovery.as_ref().map(|k| {
                recovery_file_text(
                    k.expose(),
                    &format!("{} ({})", self.account_email, self.host()),
                )
            }),
            ServerStep::RecoveryCodes { .. } => self
                .recovery_codes
                .as_ref()
                .map(|c| recovery_codes_file_text(c, &self.host(), &self.account_email)),
            _ => None,
        }
    }

    fn host(&self) -> String {
        self.flow
            .address
            .as_ref()
            .map(ServerAddress::display_host)
            .unwrap_or_default()
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = match self.flow.step {
            ServerStep::Recovery { .. } => self.recovery.as_ref().map(|k| k.expose().to_string()),
            ServerStep::RecoveryCodes { .. } => self.recovery_codes.as_ref().map(|c| c.join("\n")),
            _ => None,
        };
        if let Some(t) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
            self.note = Some("Copied to the clipboard.".into());
            cx.notify();
        }
    }

    fn save_text(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.secret_text() else {
            return;
        };
        let file = if matches!(self.flow.step, ServerStep::RecoveryCodes { .. }) {
            "OpnTerm Two-Factor Recovery Codes.txt"
        } else {
            "OpnTerm Recovery Key.txt"
        };
        let home = opnterm_core::home_os()
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some(file));
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match chosen {
                    Ok(Ok(Some(path))) => match write_private(&path, text.as_bytes()) {
                        Ok(()) => format!("Saved to {}", path.display()),
                        Err(e) => format!("Could not save: {e}"),
                    },
                    Ok(Ok(None)) | Err(_) => return,
                    Ok(Err(e)) => format!("No save panel is available: {e}"),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

fn interrupted() -> SyncError {
    SyncError::Network("interrupted".into())
}

// ----- rendering -----

fn choice_card(
    id: impl Into<gpui::ElementId>,
    heading: impl Into<gpui::SharedString>,
    text: &'static str,
    selected: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .p(px(12.0))
        .rounded(px(10.0))
        .border_1()
        .cursor_pointer()
        .when(selected, |d| {
            d.bg(theme.accent_soft).border_color(theme.accent)
        })
        .when(!selected, |d| {
            d.bg(theme.bg_input)
                .border_color(theme.border)
                .hover(|s| s.border_color(theme.accent))
        })
        .child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(heading.into()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(text),
        )
}

fn tab(
    id: &'static str,
    label: &'static str,
    active: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_1()
        .flex()
        .justify_center()
        .py(px(6.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .when(active, |d| {
            d.bg(theme.bg_input).font_weight(gpui::FontWeight::SEMIBOLD)
        })
        .when(!active, |d| d.text_color(theme.text_muted))
        .child(label)
}

pub(crate) fn qr_view(width: usize, modules: &[bool]) -> gpui::Div {
    const CELL: f32 = 4.0;
    const QUIET: f32 = 4.0 * CELL;
    let dark = gpui::black();
    let light = gpui::white();
    let mut grid = div().flex().flex_col();
    for row in modules.chunks(width) {
        let mut r = div().flex().flex_row();
        for &m in row {
            r = r.child(div().size(px(CELL)).bg(if m { dark } else { light }));
        }
        grid = grid.child(r);
    }
    div().p(px(QUIET)).bg(light).rounded(px(6.0)).child(grid)
}

pub(crate) fn one_time_box(content: gpui::AnyElement, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id("one-time-secret")
        .p(px(12.0))
        .rounded(px(8.0))
        .bg(theme.bg_input)
        .border_1()
        .border_color(theme.border)
        .font_family(theme.mono_font.clone())
        .text_size(px(13.5))
        .child(content)
}

impl AddWorkspaceDialog {
    fn render_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut body = div().flex().flex_col().gap(px(14.0));
        let step = self.flow.step;
        let busy = self.flow.busy;
        match step {
            ServerStep::Choose | ServerStep::Address | ServerStep::ConfirmHttp => {
                // A new workspace in an account signed in here.
                let accounts: Vec<(opnterm_core::ids::AccountId, String)> = {
                    let d = self.data.read(cx);
                    d.accounts()
                        .iter()
                        .filter(|a| d.is_account_unlocked(a.id))
                        .map(|a| (a.id, a.email.clone()))
                        .collect()
                };
                if step == ServerStep::Choose && !self.flow.is_sign_in_again() {
                    for (i, (a, email)) in accounts.into_iter().enumerate() {
                        body = body.child(
                            choice_card(
                                ("choose-account", i),
                                format!("New workspace in {email}"),
                                "Syncs to every computer signed in to this account",
                                false,
                                theme,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.emit(Dismissed);
                                    crate::sidebar::new_workspace_dialog(
                                        &this.data.clone(),
                                        &this.modals.clone(),
                                        a,
                                        cx,
                                    );
                                },
                            )),
                        );
                    }
                }
                body = body.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            choice_card(
                                "choose-local",
                                "Local only",
                                "Stays on this computer. No account.",
                                false,
                                theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.choose_local(cx))),
                        )
                        .child(
                            choice_card(
                                "choose-server",
                                "Connect to a server",
                                "Your own OpnTerm server",
                                step != ServerStep::Choose,
                                theme,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.flow.choose_server();
                                    this.url.update(cx, |f, cx| f.focus(window, cx));
                                    cx.notify();
                                },
                            )),
                        ),
                );
                if step != ServerStep::Choose {
                    body = body.child(field("Server address", self.url.clone(), theme));
                }
                if step == ServerStep::ConfirmHttp {
                    body = body.child(
                        div()
                            .p(px(12.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(theme.warning)
                            .text_color(theme.warning)
                            .child(plain_http_warning(&self.host())),
                    );
                }
                if busy {
                    body = body.child(caption("Checking the server\u{2026}", theme));
                }
            }
            ServerStep::Account if self.flow.setup_on_web() => {
                body = body
                    .child(self.server_line(theme))
                    .child(div().child(format!(
                        "{} has no accounts yet. Its admin account is made on the server\u{2019}s \
                         web page: open it, create the account with the setup link the server \
                         printed, then come back and sign in here.",
                        self.host()
                    )))
                    .child(caption(
                        "Other people join with an invite link from the admin.",
                        theme,
                    ))
                    .children(self.note.clone().map(|n| caption(n, theme)))
                    .child(
                        div()
                            .id("check-again")
                            .text_size(px(12.0))
                            .text_color(theme.accent)
                            .cursor_pointer()
                            .child(if busy {
                                "Checking the server\u{2026}"
                            } else {
                                "I\u{2019}ve made the account: sign in"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.check_again(cx);
                                cx.notify();
                            })),
                    );
            }
            ServerStep::Account => {
                let web_setup = self.flow.server_has_web_setup();
                let sign_in_tab = self.flow.tab == AccountTab::SignIn;
                body = body
                    .child(self.server_line(theme))
                    .when(self.reauth.is_none(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(4.0))
                                .p(px(3.0))
                                .rounded(px(9.0))
                                .border_1()
                                .border_color(theme.border)
                                .child(
                                    tab(
                                        "tab-sign-in",
                                        "Sign in",
                                        self.flow.tab == AccountTab::SignIn,
                                        theme,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.flow.set_tab(AccountTab::SignIn);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    tab(
                                        "tab-create",
                                        if web_setup {
                                            "Join with an invite"
                                        } else {
                                            "Create account"
                                        },
                                        self.flow.tab == AccountTab::CreateAccount,
                                        theme,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.flow.set_tab(AccountTab::CreateAccount);
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                    })
                    .child(field(
                        if sign_in_tab {
                            "Email or user name"
                        } else {
                            "Email"
                        },
                        self.email.clone(),
                        theme,
                    ))
                    .child(
                        field("Master password", self.password.clone(), theme).child(caption(
                            "Unlocks your vault on this device. The server never sees it.",
                            theme,
                        )),
                    );
                if self.flow.tab == AccountTab::CreateAccount {
                    body = body
                        .child(field("Repeat master password", self.confirm.clone(), theme))
                        .child(if web_setup {
                            field("Invite link", self.token.clone(), theme).child(caption(
                                "Paste the invite link from the server\u{2019}s admin. Leave it \
                                 empty if the server lets anyone register.",
                                theme,
                            ))
                        } else {
                            field("Invite or setup link", self.token.clone(), theme).child(caption(
                                "Paste the link from the server\u{2019}s admin (or the \
                                     setup link the server printed).",
                                theme,
                            ))
                        });
                }
                if self.flow.tab == AccountTab::SignIn && !busy && self.client.is_some() {
                    body = body.child(
                        div()
                            .id("forgot-password")
                            .text_size(px(12.0))
                            .text_color(theme.accent)
                            .cursor_pointer()
                            .child("Forgot master password?")
                            .on_click(cx.listener(|this, _, _, cx| this.forgot_password(cx))),
                    );
                }
                if busy {
                    body = body.child(caption(
                        if self.flow.tab == AccountTab::SignIn {
                            "Signing in\u{2026}"
                        } else {
                            "Creating your account\u{2026}"
                        },
                        theme,
                    ));
                }
            }
            ServerStep::Recovery { stored, .. } => {
                let key = self
                    .recovery
                    .as_ref()
                    .map(|k| k.expose().to_string())
                    .unwrap_or_default();
                body = body
                    .child(div().text_color(theme.text_muted).child(
                        "If you forget the master password, this key unlocks the account\u{2019}s \
                         vault. Store it somewhere safe and offline. It is shown only now.",
                    ))
                    .child(one_time_box(div().child(key).into_any_element(), theme))
                    .child(self.copy_save_row(theme, cx))
                    .children(self.note.clone().map(|n| caption(n, theme)))
                    .child(
                        checkbox(
                            "rk-stored",
                            stored,
                            true,
                            div().child("I\u{2019}ve stored my recovery key somewhere safe"),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.flow.toggle_stored();
                            cx.notify();
                        })),
                    );
            }
            ServerStep::TotpCode { recovery_code } => {
                let label = if recovery_code {
                    "Recovery code"
                } else {
                    "6-digit code from your authenticator app"
                };
                body = body.child(field(label, self.code.clone(), theme)).child(
                    div()
                        .id("toggle-recovery-code")
                        .text_size(px(12.0))
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .child(if recovery_code {
                            "Use a code from the authenticator app"
                        } else {
                            "Use a recovery code instead"
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.flow.use_recovery_code(!recovery_code);
                            this.code.update(cx, |f, cx| f.set_text("", cx));
                            this.code.update(cx, |f, cx| f.focus(window, cx));
                            cx.notify();
                        })),
                );
            }
            ServerStep::TotpSetup => {
                body = body.child(div().text_color(theme.text_muted).child(
                    "This server requires two-factor sign-in. Scan the code with an \
                     authenticator app (or type the key), then enter the 6-digit code it shows.",
                ));
                match &self.totp {
                    Some(t) => {
                        if let Some((w, m)) = &t.qr {
                            body = body.child(div().flex().justify_center().child(qr_view(*w, m)));
                        }
                        body = body.child(field(
                            "Key",
                            div()
                                .font_family(theme.mono_font.clone())
                                .text_size(px(12.5))
                                .child(t.secret.expose().to_string()),
                            theme,
                        ));
                    }
                    None => body = body.child(caption("Loading\u{2026}", theme)),
                }
                body = body.child(field("6-digit code", self.code.clone(), theme));
            }
            ServerStep::RecoveryCodes { stored } => {
                let codes = self
                    .recovery_codes
                    .as_ref()
                    .map(|c| c.to_vec())
                    .unwrap_or_default();
                let mut grid = div().flex().flex_row().flex_wrap().gap(px(6.0));
                for c in codes {
                    grid = grid.child(div().w(px(180.0)).child(c));
                }
                body = body
                    .child(div().text_color(theme.text_muted).child(
                        "Two-factor is on. Each recovery code signs you in once if you lose \
                         your authenticator app. They are shown only now.",
                    ))
                    .child(one_time_box(grid.into_any_element(), theme))
                    .child(self.copy_save_row(theme, cx))
                    .children(self.note.clone().map(|n| caption(n, theme)))
                    .child(
                        checkbox(
                            "rc-stored",
                            stored,
                            true,
                            div().child("I\u{2019}ve stored them"),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.flow.toggle_stored();
                            cx.notify();
                        })),
                    );
            }
            ServerStep::Done => {}
        }
        body = body.children(self.flow.error.clone().map(|e| error_text(e, theme)));
        if self.flow.offers_web_page() && !self.flow.setup_on_web() && !busy {
            body = body
                .child(
                    div()
                        .id("open-web-page")
                        .text_size(px(12.0))
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .child(format!("Open {} in the browser", self.host()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_web_page(cx);
                            cx.notify();
                        })),
                )
                .children(self.note.clone().map(|n| caption(n, theme)));
        }
        body
    }

    /// The server's address and what the check found.
    fn server_line(&self, theme: &Theme) -> gpui::Div {
        let found = self.flow.info.as_ref().map(server_found_text);
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(caption("Server address", theme))
            .child(
                div()
                    .font_family(theme.mono_font.clone())
                    .text_size(px(12.5))
                    .child(
                        self.flow
                            .address
                            .as_ref()
                            .map(|a| a.base.clone())
                            .unwrap_or_default(),
                    ),
            )
            .children(found.map(|found| {
                div()
                    .text_size(px(12.0))
                    .text_color(theme.success)
                    .child(format!("\u{2713} {found}"))
            }))
    }

    fn copy_save_row(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .child(
                button("secret-copy", "Copy", ButtonKind::Secondary, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
            .child(
                button(
                    "secret-save",
                    "Save as text\u{2026}",
                    ButtonKind::Secondary,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.save_text(cx))),
            )
    }

    fn heading(&self) -> (&'static str, String) {
        let host = self.host();
        match self.flow.step {
            ServerStep::Choose | ServerStep::Address | ServerStep::ConfirmHttp => {
                ("Add a workspace", String::new())
            }
            ServerStep::Account if self.reauth.is_some() => (
                "Sign in again",
                format!("Sign in to {host} with the account\u{2019}s current master password."),
            ),
            ServerStep::Account if self.flow.setup_on_web() => {
                ("Set up the server first", String::new())
            }
            ServerStep::Account => match self.flow.tab {
                AccountTab::SignIn => ("Sign in", String::new()),
                AccountTab::CreateAccount if self.flow.server_has_web_setup() => {
                    ("Join with an invite", String::new())
                }
                AccountTab::CreateAccount => ("Create an account", String::new()),
            },
            ServerStep::Recovery { .. } => ("Your recovery key", String::new()),
            ServerStep::TotpCode { .. } => (
                "Two-factor check",
                format!("{host} requires a second step."),
            ),
            ServerStep::TotpSetup => ("Set up two-factor sign-in", String::new()),
            ServerStep::RecoveryCodes { .. } => ("Your recovery codes", String::new()),
            ServerStep::Done => ("Done", String::new()),
        }
    }

    fn primary_label(&self) -> &'static str {
        let busy = self.flow.busy;
        match self.flow.step {
            ServerStep::Choose | ServerStep::Address if busy => "Checking\u{2026}",
            ServerStep::Choose | ServerStep::Address => "Continue",
            ServerStep::ConfirmHttp => "Connect anyway",
            ServerStep::Account if busy => "Working\u{2026}",
            ServerStep::Account if self.flow.setup_on_web() => "Open the web page",
            ServerStep::Account => match self.flow.tab {
                AccountTab::SignIn => "Sign in",
                AccountTab::CreateAccount => "Create account",
            },
            ServerStep::TotpCode { .. } if busy => "Verifying\u{2026}",
            ServerStep::TotpCode { .. } => "Verify & sign in",
            ServerStep::TotpSetup if busy => "Working\u{2026}",
            ServerStep::TotpSetup => "Turn on two-factor",
            ServerStep::Recovery { .. } | ServerStep::RecoveryCodes { .. } => "Continue",
            ServerStep::Done => "Close",
        }
    }

    fn primary_enabled(&self) -> bool {
        match self.flow.step {
            ServerStep::Choose => false,
            ServerStep::Recovery { stored, .. } | ServerStep::RecoveryCodes { stored } => stored,
            ServerStep::TotpSetup => !self.flow.busy && self.totp.is_some(),
            _ => !self.flow.busy,
        }
    }
}

impl Render for AddWorkspaceDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A new step: its field gets the keyboard (the code after the
        // password, and so on).
        if self.focused_step != Some(self.flow.step) {
            if self.focused_step.is_some() {
                window.focus(&self.focus_handle(cx), cx);
            }
            self.focused_step = Some(self.flow.step);
        }
        let theme = Theme::get(cx).clone();
        let (heading, sub) = self.heading();
        let label = if self.reauth.is_some() {
            ""
        } else {
            self.flow.step_label()
        };
        let body = self.render_body(&theme, cx);
        let one_time = self.flow.shows_one_time_secret();
        HeldSecrets::set(cx.entity_id(), one_time, cx);
        let busy = self.flow.busy;
        let step = self.flow.step;
        let ok = button(
            "add-ws-ok",
            self.primary_label(),
            ButtonKind::Primary,
            &theme,
        );
        let mut footer = modal_footer(&theme);
        if matches!(step, ServerStep::Account | ServerStep::ConfirmHttp)
            && !busy
            && self.reauth.is_none()
        {
            footer = footer.child(
                button("add-ws-back", "Back", ButtonKind::Ghost, &theme).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.flow.back();
                        cx.notify();
                    },
                )),
            );
        }
        footer = footer.child(div().flex_1());
        if !one_time && !self.saved {
            footer = footer.child(
                button(
                    "add-ws-cancel",
                    theme.strings.get("cancel", false).to_string(),
                    ButtonKind::Secondary,
                    &theme,
                )
                .when(!busy, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                }),
            );
        }
        footer = footer.child(if self.primary_enabled() {
            ok.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
        } else {
            disabled(ok)
        });
        backdrop().child(
            modal_panel(500.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "enter"
                        && (this.flow.shows_one_time_secret() || this.flow.setup_on_web())
                    {
                        this.submit(cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .px(px(24.0))
                        .pt(px(20.0))
                        .pb(px(6.0))
                        .when(!label.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child(label),
                            )
                        })
                        .child(title(heading))
                        .when(!sub.is_empty(), |d| d.child(caption(sub, &theme))),
                )
                .child(div().px(px(24.0)).py(px(14.0)).child(body))
                .child(footer),
        )
    }
}

/// "Hand your server workspaces to this server?" with the server's key
/// (#131). Escape means "Not now".
pub struct HandOverDialog {
    data: Entity<AppData>,
    account: AccountId,
    /// "you@example.net \u{b7} server.example.net"
    place: String,
    fingerprint: String,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for HandOverDialog {}

impl Focusable for HandOverDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl HandOverDialog {
    pub fn new(
        data: Entity<AppData>,
        account: AccountId,
        fingerprint: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let place = data
            .read(cx)
            .account(account)
            .map(|r| format!("{} \u{b7} {}", r.email, opnterm_state::server_host(&r.url)))
            .unwrap_or_default();
        Self {
            data,
            account,
            place,
            fingerprint,
            focus: cx.focus_handle(),
        }
    }

    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        crate::sync_runner::answer_hand_over(&self.data.clone(), self.account, yes, cx);
        cx.emit(Dismissed);
    }
}

impl Render for HandOverDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        backdrop().child(
            modal_panel(460.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    // Enter does nothing: handing keys over takes a click.
                    if e.keystroke.key == "escape" {
                        this.answer(false, cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .p(px(20.0))
                        .child(div().child(opnterm_proto::hub::HAND_OVER_QUESTION.trim_end()))
                        .child(
                            div()
                                .font_family(theme.mono_font.clone())
                                .text_size(px(12.0))
                                .child(self.fingerprint.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .child(opnterm_proto::hub::HAND_OVER_MEANS),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.text_muted)
                                .child(self.place.clone()),
                        ),
                )
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(
                            button("hand-over-no", "Not now", ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.answer(false, cx))),
                        )
                        .child(
                            button("hand-over-yes", "Hand over", ButtonKind::Primary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.answer(true, cx))),
                        ),
                ),
        )
    }
}

/// "The server was put back": whether this device takes its data. Escape
/// means "Not now".
pub struct WentBackDialog {
    data: Entity<AppData>,
    account: AccountId,
    text: String,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for WentBackDialog {}

impl Focusable for WentBackDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WentBackDialog {
    pub fn new(
        data: Entity<AppData>,
        account: AccountId,
        at: Option<i64>,
        cx: &mut Context<Self>,
    ) -> Self {
        let server = data
            .read(cx)
            .account(account)
            .map(|r| opnterm_state::server_host(&r.url))
            .unwrap_or_default();
        let when = at.map(opnterm_state::day_and_clock);
        Self {
            data,
            account,
            text: opnterm_sync::went_back::question(&server, when.as_deref(), true),
            focus: cx.focus_handle(),
        }
    }

    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        crate::sync_runner::answer_went_back(&self.data.clone(), self.account, yes, cx);
        cx.emit(Dismissed);
    }
}

impl Render for WentBackDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use opnterm_sync::went_back::{NO, TITLE, YES};
        let theme = Theme::get(cx).clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(20.0))
            .child(title(TITLE));
        for p in self.text.split("\n\n") {
            body = body.child(div().text_size(px(13.0)).child(p.to_string()));
        }
        backdrop().child(
            modal_panel(480.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    // Enter does nothing: undoing changes takes a click.
                    if e.keystroke.key == "escape" {
                        this.answer(false, cx);
                    }
                }))
                .child(body)
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(
                            button("went-back-no", NO, ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.answer(false, cx))),
                        )
                        .child(
                            button("went-back-yes", YES, ButtonKind::Primary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.answer(true, cx))),
                        ),
                ),
        )
    }
}
