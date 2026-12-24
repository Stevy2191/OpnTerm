// SPDX-License-Identifier: GPL-3.0-or-later
//! Vault dialogs: first-run setup (master password, then the recovery key),
//! unlock (password or recovery key, which forces a new password) and
//! changing the master password. Key derivation runs off the main thread
//! ([`offload`]); the steps are [`SetupFlow`], [`UnlockFlow`] and
//! [`ChangePasswordFlow`] in `opnterm-state`.

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::WorkspaceKind;
use opnterm_core::secret::Secret;
use opnterm_state::settings::{AUTO_LOCK_NEVER, DEFAULT_AUTO_LOCK_MINUTES};
use opnterm_state::{
    AppData, ChangePasswordError, ChangePasswordFlow, DataError, SetupFlow, SetupStep, UnlockFlow,
    UnlockStep, recovery_file_text,
};
use opnterm_vault::{KdfParams, UnlockedVault, VaultError, create_vault};

use crate::dialogs::Dismissed;
use crate::offload::offload;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, checkbox, disabled, error_text, field, modal_footer,
    modal_panel,
};

/// Shown when Touch ID cannot unlock and the password is needed.
const TOUCH_ID_AGAIN: &str = "Touch ID needs your password again.";

fn title(t: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(16.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(t.into())
}

fn data_error_text(e: &DataError) -> String {
    match e {
        DataError::Vault(VaultError::WrongPassword) => "Wrong password. Try again.".into(),
        e => format!("Could not open the vault: {e}"),
    }
}

/// A server workspace's password changes with the server (Settings >
/// Workspaces); the local re-seal refuses its header.
fn server_password_text(e: &VaultError) -> String {
    match e {
        VaultError::Malformed => "This workspace belongs to a server account. Change its \
             master password in Settings \u{2192} Workspaces while online."
            .into(),
        e => e.to_string(),
    }
}

fn masked(placeholder: &str, cx: &mut App) -> Entity<TextField> {
    let p = placeholder.to_string();
    cx.new(|cx| TextField::new("", cx).masked().placeholder(p))
}

/// Subscribes `owner` to Enter / Escape of each field.
fn on_submit<V: 'static>(
    fields: &[&Entity<TextField>],
    cx: &mut Context<V>,
    submit: fn(&mut V, &mut Context<V>),
    cancel: fn(&mut V, &mut Context<V>),
) -> Vec<Subscription> {
    fields
        .iter()
        .map(|f| {
            cx.subscribe(*f, move |this: &mut V, _, ev, cx| match ev {
                TextFieldEvent::Submit => submit(this, cx),
                TextFieldEvent::Cancel => cancel(this, cx),
                TextFieldEvent::Changed => {}
            })
        })
        .collect()
}

// ----- first run -----

/// Creates the Local workspace and its vault, then shows the recovery key.
/// It cannot be dismissed until the user confirms they stored the key.
pub struct SetupDialog {
    data: Entity<AppData>,
    workspace_name: String,
    kdf: KdfParams,
    flow: SetupFlow,
    password: Entity<TextField>,
    confirm: Entity<TextField>,
    recovery: Option<Secret>,
    /// The new vault, saved only on Continue (after "I've stored it"), so
    /// quitting before that starts the setup again with a new key.
    pending: Option<(UnlockedVault, opnterm_vault::VaultHeader)>,
    note: Option<String>,
    /// Title and text of the password step (first run by default).
    intro: (String, String),
    /// First run: offer "Connect to a server instead".
    first_run: bool,
    /// Restoring from a backup: the new vault goes here on Continue
    /// instead of becoming a workspace.
    on_vault: Option<OnVault>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

/// Receives the vault a restore-mode [`SetupDialog`] made.
pub type OnVault = Box<dyn FnOnce(UnlockedVault, opnterm_vault::VaultHeader, &mut App)>;

impl EventEmitter<Dismissed> for SetupDialog {}

/// First run: the user wants a server account instead of a local vault.
pub struct ConnectInstead;

impl EventEmitter<ConnectInstead> for SetupDialog {}

/// First run: the user wants to restore a backup instead.
pub struct RestoreInstead;

impl EventEmitter<RestoreInstead> for SetupDialog {}

impl Focusable for SetupDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.flow.step == SetupStep::Password {
            self.password.focus_handle(cx)
        } else {
            self.focus.clone()
        }
    }
}

impl SetupDialog {
    pub fn new(
        data: Entity<AppData>,
        workspace_name: String,
        kdf: KdfParams,
        cx: &mut Context<Self>,
    ) -> Self {
        let password = masked("At least 12 characters", cx);
        let confirm = masked("Repeat the password", cx);
        let subs = on_submit(&[&password, &confirm], cx, Self::create, |_, _| {});
        SetupDialog {
            data,
            workspace_name,
            kdf,
            flow: SetupFlow::default(),
            password,
            confirm,
            recovery: None,
            pending: None,
            note: None,
            intro: (
                "Welcome to OpnTerm".into(),
                "Choose a master password. It encrypts the hosts, passwords and keys you \
                 save on this computer. OpnTerm cannot recover it for you."
                    .into(),
            ),
            first_run: true,
            on_vault: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// For a further local workspace (Add workspace → Local only).
    pub fn for_new_workspace(mut self) -> Self {
        self.intro = (
            format!("New workspace \u{201c}{}\u{201d}", self.workspace_name),
            "Choose a master password for this workspace. It stays on this computer and \
             OpnTerm cannot recover it for you."
                .into(),
        );
        self.first_run = false;
        self
    }

    /// Restoring a backup: the master password for the restored
    /// workspaces. On Continue `on_vault` gets the new vault (and the
    /// dialog closes) instead of a workspace being made. Cancel is offered.
    pub fn for_restore(mut self, on_vault: OnVault) -> Self {
        self.intro = (
            "Restore from a backup".into(),
            "First choose a master password for the restored workspaces. They all use it \
             (and one recovery key). It stays on this computer and OpnTerm cannot recover \
             it for you. The backup\u{2019}s own passphrase comes next."
                .into(),
        );
        self.first_run = false;
        self.on_vault = Some(on_vault);
        self
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let pw = self.password.read(cx).text().to_string();
        let again = self.confirm.read(cx).text().to_string();
        if !self.flow.submit(&pw, &again) {
            cx.notify();
            return;
        }
        self.password.update(cx, |f, cx| f.set_text("", cx));
        self.confirm.update(cx, |f, cx| f.set_text("", cx));
        let kdf = self.kdf;
        let pw = Secret::from(pw);
        let rx = offload(cx, move || create_vault(pw.expose(), kdf));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = rx
                .recv()
                .await
                .map_err(|_| VaultError::Kdf("interrupted".into()));
            let _ = this.update(cx, |this, cx| {
                let r = match result.and_then(|r| r) {
                    Ok((vault, header, recovery)) => {
                        this.pending = Some((vault, header));
                        this.recovery = Some(Secret::from(recovery.to_display()));
                        Ok(())
                    }
                    Err(e) => Err(e.to_string()),
                };
                this.flow.created(r);
                // Keep keys away from the (now hidden) password field.
                cx.notify();
            });
        })
        .detach();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(k) = &self.recovery {
            cx.write_to_clipboard(ClipboardItem::new_string(k.expose().to_string()));
            self.note = Some("Copied to the clipboard.".into());
            cx.notify();
        }
    }

    fn save_text(&mut self, cx: &mut Context<Self>) {
        let Some(k) = &self.recovery else { return };
        let text = recovery_file_text(k.expose(), &self.workspace_name);
        let home = opnterm_core::home_os()
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some("OpnTerm Recovery Key.txt"));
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

    /// Saves the workspace and its vault, now that the key is stored.
    fn finish(&mut self, cx: &mut Context<Self>) {
        if !self.flow.can_continue() {
            return;
        }
        let Some((vault, header)) = self.pending.take() else {
            return;
        };
        if let Some(f) = self.on_vault.take() {
            self.recovery = None;
            f(vault, header, cx);
            cx.emit(Dismissed);
            return;
        }
        let name = self.workspace_name.clone();
        let saved = self.data.update(cx, |d, cx| {
            let r = d.add_workspace(&name, WorkspaceKind::Local, vault, header.clone());
            cx.notify();
            r
        });
        match saved {
            Ok(_) => {
                self.recovery = None;
                cx.emit(Dismissed);
            }
            Err(e) => {
                // The vault is gone with the failed save: start over.
                self.recovery = None;
                self.flow
                    .created(Err(format!("could not save the vault: {e}")));
                cx.notify();
            }
        }
    }
}

/// Writes `bytes` to `path`, readable by the user only.
pub(crate) fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    #[cfg(unix)]
    {
        // `mode` only applies to new files; also tighten an existing one.
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(bytes)?;
    f.sync_all()
}

impl Render for SetupDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut body = div().flex().flex_col().gap(px(14.0)).p(px(22.0));
        let mut footer = modal_footer(&theme);
        match self.flow.step {
            SetupStep::Password | SetupStep::Creating => {
                let busy = self.flow.step == SetupStep::Creating;
                body = body
                    .child(title(self.intro.0.clone()))
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(self.intro.1.clone()),
                    )
                    .child(field("Master password", self.password.clone(), &theme))
                    .child(field(
                        "Repeat master password",
                        self.confirm.clone(),
                        &theme,
                    ))
                    .children(self.flow.error.clone().map(|e| error_text(e, &theme)));
                let create = button(
                    "setup-create",
                    if busy {
                        "Creating\u{2026}"
                    } else {
                        "Create vault"
                    },
                    ButtonKind::Primary,
                    &theme,
                );
                if !self.first_run && !busy {
                    footer = footer.child(
                        button(
                            "setup-cancel",
                            theme.strings.get("cancel", false).to_string(),
                            ButtonKind::Secondary,
                            &theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    );
                }
                // Beside the button, on more lines when they need them.
                let mut others = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(12.0))
                    .flex_1()
                    .min_w_0();
                if self.first_run && !busy {
                    others = others.child(
                        button(
                            "setup-restore",
                            "Restore from a backup\u{2026}",
                            ButtonKind::Ghost,
                            &theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(RestoreInstead);
                            cx.emit(Dismissed);
                        })),
                    );
                    others = others.child(
                        button(
                            "setup-server",
                            "Connect to a server instead",
                            ButtonKind::Ghost,
                            &theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| {
                            // The app opens the server dialog first; then
                            // this one closes.
                            cx.emit(ConnectInstead);
                            cx.emit(Dismissed);
                        })),
                    );
                }
                footer = footer.child(others).child(if busy {
                    disabled(create)
                } else {
                    create.on_click(cx.listener(|this, _, _, cx| this.create(cx)))
                });
            }
            SetupStep::Recovery { stored } => {
                let key = self
                    .recovery
                    .as_ref()
                    .map(|k| k.expose().to_string())
                    .unwrap_or_default();
                body = body
                    .child(title("Your recovery key"))
                    .child(div().text_color(theme.text_muted).child(
                        "If you forget the master password, this key unlocks the vault. \
                         Store it somewhere safe and offline. It is shown only now.",
                    ))
                    .child(
                        div()
                            .id("recovery-key")
                            .p(px(12.0))
                            .rounded(px(8.0))
                            .bg(theme.bg_input)
                            .border_1()
                            .border_color(theme.border)
                            .font_family(theme.mono_font.clone())
                            .text_size(px(13.5))
                            .child(key),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(
                                button("rk-copy", "Copy", ButtonKind::Secondary, &theme)
                                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                            )
                            .child(
                                button(
                                    "rk-save",
                                    "Save as text\u{2026}",
                                    ButtonKind::Secondary,
                                    &theme,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.save_text(cx))),
                            ),
                    )
                    .children(self.note.clone().map(|n| caption(n, &theme)))
                    .child(
                        checkbox(
                            "rk-stored",
                            stored,
                            true,
                            div().child("I\u{2019}ve stored my recovery key somewhere safe"),
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.flow.toggle_stored();
                            cx.notify();
                        })),
                    );
                let cont = button("rk-continue", "Continue", ButtonKind::Primary, &theme);
                footer = footer.child(div().flex_1()).child(if stored {
                    cont.on_click(cx.listener(|this, _, _, cx| this.finish(cx)))
                } else {
                    disabled(cont)
                });
            }
        }
        backdrop().child(
            modal_panel(480.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "enter" && this.flow.can_continue() {
                        this.finish(cx);
                    }
                }))
                .child(body)
                .child(footer),
        )
    }
}

// ----- unlock -----

/// Unlocks a workspace with its master password or recovery key. After a
/// recovery-key unlock a new master password must be set.
pub struct UnlockDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    name: String,
    flow: UnlockFlow,
    password: Entity<TextField>,
    recovery: Entity<TextField>,
    new_password: Entity<TextField>,
    confirm: Entity<TextField>,
    /// Unlocked with the recovery key, waiting for the new password.
    pending: Option<UnlockedVault>,
    /// A server workspace: no recovery-key unlock yet.
    server: bool,
    /// A server workspace's sign-in key from the unlock's Argon2 run, for
    /// enrolling its recovery key (accounts made before 0.4.0).
    auth: std::sync::Arc<std::sync::Mutex<Option<opnterm_vault::AuthKey>>>,
    /// Where "Forgot master password?" opens (server workspaces).
    modals: Option<Entity<crate::modal::ModalLayer>>,
    /// After "Forgot master password?": closes this dialog once the
    /// workspace is unlocked.
    reset_watch: Option<Subscription>,
    /// A Touch ID item is kept for this workspace.
    touch_id_enrolled: bool,
    /// "Use Touch ID next time" is ticked.
    touch_id_next_time: bool,
    /// The typed password, kept only until this unlock ends, to be stored
    /// behind Touch ID when the box is ticked. Zeroized on drop.
    enroll_password: Option<Secret>,
    /// The password being tried, kept for the computer-login unlock if it
    /// opens the workspace ([`crate::login_unlock::remember_after_unlock`]).
    login_password: Option<Secret>,
    /// The running unlock got its password from Touch ID.
    via_touch_id: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for UnlockDialog {}

impl Focusable for UnlockDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.flow.step {
            UnlockStep::Password => self.password.focus_handle(cx),
            UnlockStep::Recovery => self.recovery.focus_handle(cx),
            UnlockStep::NewPassword => self.new_password.focus_handle(cx),
        }
    }
}

impl UnlockDialog {
    pub fn new(data: Entity<AppData>, workspace: WorkspaceId, cx: &mut Context<Self>) -> Self {
        let name = data
            .read(cx)
            .workspace(workspace)
            .map(|w| w.name.clone())
            .unwrap_or_default();
        // Until a server account's password can be changed with the server
        // (Settings, step 7), its recovery-key unlock has nowhere to go.
        let server = data
            .read(cx)
            .workspace(workspace)
            .is_some_and(|w| matches!(w.kind, WorkspaceKind::Server { .. }));
        let password = masked("Master password", cx);
        let recovery = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .masked()
                .placeholder("XXXX-XXXX-XXXX-\u{2026}")
        });
        let new_password = masked("At least 12 characters", cx);
        let confirm = masked("Repeat the password", cx);
        let subs = on_submit(
            &[&password, &recovery, &new_password, &confirm],
            cx,
            Self::submit,
            Self::cancel,
        );
        UnlockDialog {
            data,
            workspace,
            name,
            flow: UnlockFlow::default(),
            password,
            recovery,
            new_password,
            confirm,
            pending: None,
            server,
            auth: Default::default(),
            modals: None,
            reset_watch: None,
            touch_id_enrolled: cfg!(target_os = "macos")
                && opnterm_vault::biometric::has(workspace.0),
            touch_id_next_time: false,
            enroll_password: None,
            login_password: None,
            via_touch_id: false,
            _subs: subs,
        }
    }

    /// Shows `note` above the password field (why the silent unlock did
    /// not happen).
    pub fn with_note(mut self, note: &str) -> Self {
        self.flow.error = Some(note.to_string());
        self
    }

    /// Offers "Forgot master password?" for a server workspace, opened in
    /// `modals`.
    pub fn with_modals(mut self, modals: Entity<crate::modal::ModalLayer>) -> Self {
        self.modals = Some(modals);
        self
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.flow.busy {
            self.pending = None;
            cx.emit(Dismissed);
        }
    }

    /// Resets the server account's master password with the recovery key,
    /// in its own dialog; this one closes.
    fn forgot_password(&mut self, cx: &mut Context<Self>) {
        let Some(modals) = self.modals.clone() else {
            return;
        };
        let Some(view) = crate::recover_dialog::ForgotPasswordDialog::for_workspace(
            self.data.clone(),
            modals.clone(),
            self.workspace,
            cx,
        ) else {
            return;
        };
        self.password.update(cx, |f, cx| f.set_text("", cx));
        // This dialog stays under it (Cancel comes back here) and closes once
        // the sign-in with the new password unlocked the workspace.
        if self.reset_watch.is_none() {
            let ws = self.workspace;
            self.reset_watch = Some(cx.observe(&self.data, move |_, data, cx| {
                if data.read(cx).is_unlocked(ws) {
                    cx.emit(Dismissed);
                }
            }));
        }
        modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.flow.step {
            UnlockStep::Password => self.unlock_password(cx),
            UnlockStep::Recovery => self.unlock_recovery(cx),
            UnlockStep::NewPassword => self.set_new_password(cx),
        }
        cx.notify();
    }

    fn header(&self, cx: &App) -> Option<opnterm_vault::VaultHeader> {
        self.data.read(cx).header(self.workspace).cloned()
    }

    fn unlock_password(&mut self, cx: &mut Context<Self>) {
        let pw = Secret::from(self.password.read(cx).text().to_string());
        self.enroll_password = None;
        self.via_touch_id = false;
        if self.start_password_unlock(&pw, cx) && self.touch_id_next_time {
            self.enroll_password = Some(pw);
        }
    }

    /// Unlocks with the password stored behind Touch ID: the system asks
    /// for the fingerprint, and the password then goes the normal way. A
    /// cancelled check, a changed fingerprint set or a stale password all
    /// end quietly at the password field.
    pub fn unlock_with_touch_id(&mut self, cx: &mut Context<Self>) {
        if self.flow.busy || self.flow.step != UnlockStep::Password || !self.touch_id_enrolled {
            return;
        }
        self.flow.busy = true;
        self.flow.error = None;
        cx.notify();
        let ws = self.workspace.0;
        let rx = offload(cx, move || {
            opnterm_vault::biometric::unlock(ws, "Unlock OpnTerm")
        });
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or(Err(opnterm_vault::biometric::BioError::Cancelled));
            let _ = this.update(cx, |this, cx| {
                this.flow.busy = false;
                match r {
                    Ok(pw) => {
                        let pw = Secret::from(String::from(&**pw));
                        this.enroll_password = None;
                        this.via_touch_id = true;
                        this.start_password_unlock(&pw, cx);
                    }
                    Err(e) => this.touch_id_failed(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn touch_id_failed(&mut self, e: opnterm_vault::biometric::BioError) {
        use opnterm_vault::biometric::BioError;
        match e {
            BioError::Cancelled => {}
            // `unlock` forgot the item already for `Invalidated`.
            BioError::Invalidated | BioError::NotAvailable => {
                self.touch_id_enrolled = false;
                self.flow.error = Some(TOUCH_ID_AGAIN.into());
            }
            BioError::Other(e) => {
                eprintln!("OpnTerm: Touch ID unlock failed: {e}");
                self.flow.error = Some(TOUCH_ID_AGAIN.into());
            }
        }
    }

    /// Starts the Argon2 unlock with `pw`; `false` when it did not start.
    fn start_password_unlock(&mut self, pw: &Secret, cx: &mut Context<Self>) -> bool {
        if !self.flow.submit_password(pw.expose()) {
            return false;
        }
        self.login_password = Some(pw.clone());
        let Some(header) = self.header(cx) else {
            self.flow.unlock_result(Err(VaultError::Malformed));
            return false;
        };
        let pw = pw.clone();
        let auth = self.auth.clone();
        let rx = offload(cx, move || {
            if !header.is_server() {
                return header.unlock(pw.expose());
            }
            // The same single Argon2 run also gives the sign-in key.
            let (vault, key) = header.unlock_server(pw.expose())?;
            *auth.lock().unwrap_or_else(|p| p.into_inner()) = Some(key);
            Ok(vault)
        });
        self.await_unlock(rx, false, cx);
        true
    }

    fn unlock_recovery(&mut self, cx: &mut Context<Self>) {
        let text = self.recovery.read(cx).text().to_string();
        let Some(key) = self.flow.submit_recovery(&text) else {
            if self.flow.error.is_some() {
                self.recovery.update(cx, |f, cx| f.set_text("", cx));
            }
            return;
        };
        let Some(header) = self.header(cx) else {
            self.flow.unlock_result(Err(VaultError::Malformed));
            return;
        };
        self.via_touch_id = false;
        let rx = offload(cx, move || header.unlock_with_recovery(&key));
        self.await_unlock(rx, true, cx);
    }

    /// Lets the server check this account's recovery key later, if it
    /// cannot yet (accounts made before 0.4.0). In the background; nothing
    /// is shown, and it is tried again at the next unlock if it fails.
    fn enroll_recovery(&self, vault: &UnlockedVault, cx: &mut Context<Self>) {
        let Some(auth) = self.auth.lock().unwrap_or_else(|p| p.into_inner()).take() else {
            return;
        };
        let Some(header) = self.header(cx) else {
            return;
        };
        let proof = vault.recovery_auth();
        let _ = crate::server_sessions::session_call(
            &self.data,
            self.workspace,
            cx,
            move |client, shared| async move {
                opnterm_sync::enroll_recovery_key(&client, &shared, &proof, &header, &auth).await
            },
        );
    }

    /// Keeps the master password behind Touch ID, after it just unlocked.
    /// Refused (an unsigned build, no fingerprint enrolled): logged once,
    /// nothing is kept, and the password keeps working.
    fn enroll_touch_id(&mut self, pw: &Secret) {
        if !opnterm_vault::biometric::supported() {
            return;
        }
        match opnterm_vault::biometric::store(self.workspace.0, pw.expose()) {
            Ok(()) => self.touch_id_enrolled = true,
            Err(e) => {
                static LOGGED: std::sync::Once = std::sync::Once::new();
                LOGGED.call_once(|| eprintln!("OpnTerm: Touch ID unlock is not available: {e}"));
            }
        }
    }

    fn await_unlock(
        &mut self,
        rx: async_channel::Receiver<Result<UnlockedVault, VaultError>>,
        recovery: bool,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(VaultError::Kdf("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let r = match r {
                    Ok(vault) if recovery => {
                        this.pending = Some(vault);
                        this.recovery.update(cx, |f, cx| f.set_text("", cx));
                        Ok(())
                    }
                    Ok(vault) => {
                        let ws = this.workspace;
                        if let Some(pw) = this.enroll_password.take() {
                            this.enroll_touch_id(&pw);
                        }
                        // Unlocked here: closes below, not by the watch too.
                        this.reset_watch = None;
                        this.enroll_recovery(&vault, cx);
                        let unlocked = this.data.update(cx, |d, cx| {
                            let r = d.unlock_with(ws, vault);
                            cx.notify();
                            r
                        });
                        match unlocked {
                            Ok(()) => {
                                if let Some(pw) = this.login_password.take() {
                                    crate::login_unlock::remember_after_unlock(
                                        &this.data, ws, &pw, cx,
                                    );
                                }
                                if let (true, Some(modals)) = (this.server, this.modals.clone()) {
                                    crate::recover_dialog::check_admin_recovery(
                                        this.data.clone(),
                                        modals,
                                        ws,
                                        cx,
                                    );
                                }
                                Ok(())
                            }
                            Err(e) => {
                                this.flow.busy = false;
                                this.flow.error = Some(data_error_text(&e));
                                cx.notify();
                                return;
                            }
                        }
                    }
                    // The password behind Touch ID is out of date (changed
                    // elsewhere): forget it and ask for the password.
                    Err(VaultError::WrongPassword) if this.via_touch_id => {
                        opnterm_vault::biometric::forget(this.workspace.0);
                        this.touch_id_enrolled = false;
                        this.flow.busy = false;
                        this.flow.error = Some(TOUCH_ID_AGAIN.into());
                        cx.notify();
                        return;
                    }
                    Err(e) => Err(e),
                };
                this.enroll_password = None;
                this.login_password = None;
                // Never leave a tried password or recovery key in a field.
                this.password.update(cx, |f, cx| f.set_text("", cx));
                this.recovery.update(cx, |f, cx| f.set_text("", cx));
                if this.flow.unlock_result(r) {
                    cx.emit(Dismissed);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_new_password(&mut self, cx: &mut Context<Self>) {
        let pw = Secret::from(self.new_password.read(cx).text().to_string());
        let again = self.confirm.read(cx).text().to_string();
        if !self.flow.submit_new_password(pw.expose(), &again) {
            return;
        }
        let (Some(vault), Some(header)) = (self.pending.take(), self.header(cx)) else {
            self.flow
                .new_password_result(Err("the vault is no longer unlocked".into()));
            return;
        };
        let had_login = opnterm_vault::login_unlock::has(self.workspace.0);
        let keep = pw.clone();
        let rx = offload(cx, move || {
            let h = vault.change_password(&header, pw.expose());
            (vault, h)
        });
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await;
            let _ = this.update(cx, |this, cx| {
                let result = match r {
                    Ok((_, Err(e))) => Err(server_password_text(&e)),
                    Ok((vault, Ok(header))) => {
                        let ws = this.workspace;
                        // The password kept behind Touch ID is out of date.
                        opnterm_vault::biometric::forget(ws.0);
                        let saved = this.data.update(cx, |d, cx| {
                            let r = d
                                .set_vault_header(ws, header)
                                .and_then(|()| d.unlock_with(ws, vault));
                            cx.notify();
                            r
                        });
                        if saved.is_ok() && had_login {
                            let _ = opnterm_vault::login_unlock::store(ws.0, keep.expose());
                        }
                        saved.map_err(|e| e.to_string())
                    }
                    Err(_) => Err("interrupted".to_string()),
                };
                if result.is_ok() {
                    this.new_password.update(cx, |f, cx| f.set_text("", cx));
                    this.confirm.update(cx, |f, cx| f.set_text("", cx));
                }
                if this.flow.new_password_result(result) {
                    cx.emit(Dismissed);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for UnlockDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let busy = self.flow.busy;
        let mut body = div().flex().flex_col().gap(px(14.0)).p(px(22.0));
        let mut footer = modal_footer(&theme);
        let action: String;
        match self.flow.step {
            UnlockStep::Password => {
                body = body
                    .child(title(format!(
                        "{} \u{201c}{}\u{201d}",
                        s.get("unlock", false),
                        self.name
                    )))
                    .child(field("Master password", self.password.clone(), &theme));
                if cfg!(target_os = "macos")
                    && !self.touch_id_enrolled
                    && opnterm_vault::biometric::supported()
                {
                    body = body.child(
                        checkbox(
                            "touch-id-next-time",
                            self.touch_id_next_time,
                            !busy,
                            "Use Touch ID next time",
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.touch_id_next_time = !this.touch_id_next_time;
                            cx.notify();
                        })),
                    );
                }
                footer = footer.when(self.touch_id_enrolled, |f| {
                    f.child(
                        button("use-touch-id", "Use Touch ID", ButtonKind::Ghost, &theme)
                            .on_click(cx.listener(|this, _, _, cx| this.unlock_with_touch_id(cx))),
                    )
                });
                footer = footer.when(self.server && self.modals.is_some(), |f| {
                    f.child(
                        button(
                            "forgot-password",
                            "Forgot master password?",
                            ButtonKind::Ghost,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.forgot_password(cx))),
                    )
                });
                footer = footer.when(!self.server, |f| {
                    f.child(
                        button(
                            "use-recovery",
                            "Use recovery key",
                            ButtonKind::Ghost,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.flow.use_recovery();
                            this.recovery.update(cx, |f, cx| f.focus(window, cx));
                            cx.notify();
                        })),
                    )
                });
                action = s.get("unlock", false).to_string();
            }
            UnlockStep::Recovery => {
                body = body
                    .child(title("Unlock with your recovery key"))
                    .child(div().text_color(theme.text_muted).child(
                        "Type the recovery key you stored when you set up OpnTerm. You will \
                         then choose a new master password.",
                    ))
                    .child(field(
                        "Recovery key",
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().min_w_0().child(self.recovery.clone()))
                            .child(
                                button(
                                    "rk-show",
                                    if self.recovery.read(cx).is_masked() {
                                        "Show"
                                    } else {
                                        "Hide"
                                    },
                                    ButtonKind::Ghost,
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.recovery.update(cx, |f, cx| {
                                            let m = f.is_masked();
                                            f.set_masked(!m, cx)
                                        });
                                    },
                                )),
                            ),
                        &theme,
                    ));
                footer = footer.child(
                    button(
                        "use-password",
                        "Use password instead",
                        ButtonKind::Ghost,
                        &theme,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.flow.use_password();
                        this.password.update(cx, |f, cx| f.focus(window, cx));
                        cx.notify();
                    })),
                );
                action = s.get("unlock", false).to_string();
            }
            UnlockStep::NewPassword => {
                if !self
                    .new_password
                    .focus_handle(cx)
                    .contains_focused(window, cx)
                    && !self.confirm.focus_handle(cx).contains_focused(window, cx)
                {
                    self.new_password.update(cx, |f, cx| f.focus(window, cx));
                }
                body = body
                    .child(title("Choose a new master password"))
                    .child(div().text_color(theme.text_muted).child(
                        "The recovery key worked. Set a new master password to finish \
                         unlocking; your recovery key stays the same.",
                    ))
                    .child(field(
                        "New master password",
                        self.new_password.clone(),
                        &theme,
                    ))
                    .child(field("Repeat new password", self.confirm.clone(), &theme));
                action = "Save and unlock".into();
            }
        }
        body = body.children(self.flow.error.clone().map(|e| error_text(e, &theme)));
        let ok = button(
            "unlock-ok",
            if busy {
                "Unlocking\u{2026}".to_string()
            } else {
                action
            },
            ButtonKind::Primary,
            &theme,
        );
        footer = footer
            .child(div().flex_1())
            .child(
                button(
                    "unlock-cancel",
                    s.get("cancel", false).to_string(),
                    ButtonKind::Secondary,
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            )
            .child(if busy {
                disabled(ok)
            } else {
                ok.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
            });
        backdrop().child(modal_panel(440.0, &theme).child(body).child(footer))
    }
}

// ----- change master password -----

pub struct ChangePasswordDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    flow: ChangePasswordFlow,
    current: Entity<TextField>,
    new_password: Entity<TextField>,
    confirm: Entity<TextField>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for ChangePasswordDialog {}

impl Focusable for ChangePasswordDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.current.focus_handle(cx)
    }
}

impl ChangePasswordDialog {
    pub fn new(data: Entity<AppData>, workspace: WorkspaceId, cx: &mut Context<Self>) -> Self {
        let current = masked("Current master password", cx);
        let new_password = masked("At least 12 characters", cx);
        let confirm = masked("Repeat the new password", cx);
        let subs = on_submit(
            &[&current, &new_password, &confirm],
            cx,
            Self::submit,
            |this, cx| {
                if !this.flow.busy {
                    cx.emit(Dismissed)
                }
            },
        );
        ChangePasswordDialog {
            data,
            workspace,
            flow: ChangePasswordFlow::default(),
            current,
            new_password,
            confirm,
            _subs: subs,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.flow.done {
            cx.emit(Dismissed);
            return;
        }
        let current = Secret::from(self.current.read(cx).text().to_string());
        let new = Secret::from(self.new_password.read(cx).text().to_string());
        let again = self.confirm.read(cx).text().to_string();
        if !self.flow.submit(current.expose(), new.expose(), &again) {
            cx.notify();
            return;
        }
        let Some(header) = self.data.read(cx).header(self.workspace).cloned() else {
            self.flow
                .result(Err(ChangePasswordError::Save("unknown workspace".into())));
            cx.notify();
            return;
        };
        if header.is_server() {
            self.flow.busy = false;
            self.flow.error = Some(server_password_text(&VaultError::Malformed));
            cx.notify();
            return;
        }
        let ws = self.workspace;
        let had_login = opnterm_vault::login_unlock::has(ws.0);
        let keep = new.clone();
        let rx = offload(cx, move || {
            let vault = header.unlock(current.expose())?;
            vault.change_password(&header, new.expose())
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r: Result<opnterm_vault::VaultHeader, VaultError> = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(VaultError::Kdf("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let result = match r {
                    Ok(h) => {
                        let ws = this.workspace;
                        // The password kept behind Touch ID is out of date.
                        opnterm_vault::biometric::forget(ws.0);
                        let saved = this
                            .data
                            .update(cx, |d, _| d.set_vault_header(ws, h))
                            .map_err(|e| ChangePasswordError::Save(e.to_string()));
                        // The header change forgot the computer-login item;
                        // keep it working with the new password.
                        if saved.is_ok() && had_login {
                            let _ = opnterm_vault::login_unlock::store(ws.0, keep.expose());
                        }
                        saved
                    }
                    Err(e) => Err(ChangePasswordError::Vault(e)),
                };
                for f in [&this.current, &this.new_password, &this.confirm] {
                    f.update(cx, |f, cx| f.set_text("", cx));
                }
                this.flow.result(result);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ChangePasswordDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(22.0))
            .child(title("Change master password"));
        if self.flow.done {
            body = body.child(
                div()
                    .text_color(theme.success)
                    .child("The master password was changed."),
            );
        } else {
            body = body
                .child(field("Current password", self.current.clone(), &theme))
                .child(field("New password", self.new_password.clone(), &theme))
                .child(field("Repeat new password", self.confirm.clone(), &theme))
                .child(caption(
                    "Your recovery key keeps working after the change.",
                    &theme,
                ))
                .children(self.flow.error.clone().map(|e| error_text(e, &theme)));
        }
        let busy = self.flow.busy;
        let ok = button(
            "cpw-ok",
            if self.flow.done {
                "Close"
            } else if busy {
                "Changing\u{2026}"
            } else {
                "Change password"
            },
            ButtonKind::Primary,
            &theme,
        );
        let footer = modal_footer(&theme)
            .child(div().flex_1())
            .when(!self.flow.done, |d| {
                d.child(
                    button(
                        "cpw-cancel",
                        s.get("cancel", false).to_string(),
                        ButtonKind::Secondary,
                        &theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.flow.busy {
                            cx.emit(Dismissed)
                        }
                    })),
                )
            })
            .child(if busy {
                disabled(ok)
            } else {
                ok.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
            });
        backdrop().child(modal_panel(420.0, &theme).child(body).child(footer))
    }
}

// ----- Unlock with my computer login -----

/// Settings > Security > "Unlock with my computer login": asks for the
/// master password once, checks it, and keeps it in the login keychain for
/// every workspace it opens (local ones and server accounts). Then the
/// setting turns on. Opened for one workspace (its switch on the Security
/// page), it asks for that workspace's password only.
pub struct LoginUnlockDialog {
    data: Entity<AppData>,
    /// `None`: turning the setting on for every workspace.
    only: Option<WorkspaceId>,
    password: Entity<TextField>,
    busy: bool,
    error: Option<String>,
    /// Turned on, but these workspaces have another password: shown with
    /// a Done button.
    left: Option<Vec<String>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for LoginUnlockDialog {}

impl Focusable for LoginUnlockDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.password.focus_handle(cx)
    }
}

/// What turning it on did, for [`LoginUnlockDialog`].
enum Enrolled {
    WrongPassword,
    Refused(String),
    /// Kept; the workspaces whose password was another one.
    Done(Vec<WorkspaceId>),
}

impl LoginUnlockDialog {
    pub fn new(data: Entity<AppData>, cx: &mut Context<Self>) -> Self {
        Self::build(data, None, cx)
    }

    /// For the single workspace `key` (as `login_unlock_workspaces` lists
    /// it): its own master password.
    pub fn for_workspace(data: Entity<AppData>, key: WorkspaceId, cx: &mut Context<Self>) -> Self {
        Self::build(data, Some(key), cx)
    }

    fn build(data: Entity<AppData>, only: Option<WorkspaceId>, cx: &mut Context<Self>) -> Self {
        let password = masked("Master password", cx);
        let subs = on_submit(&[&password], cx, Self::submit, |this, cx| {
            if !this.busy {
                cx.emit(Dismissed)
            }
        });
        LoginUnlockDialog {
            data,
            only,
            password,
            busy: false,
            error: None,
            left: None,
            _subs: subs,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.left.is_some() {
            cx.emit(Dismissed);
            return;
        }
        let pw = Secret::from(self.password.read(cx).text().to_string());
        let targets: Vec<_> = {
            let d = self.data.read(cx);
            let keys = match self.only {
                Some(k) => vec![k],
                None => d.login_unlock_workspaces(&[]),
            };
            keys.into_iter()
                .filter_map(|w| Some((w, d.header(w)?.clone())))
                .collect()
        };
        if targets.is_empty() {
            self.error = Some("There is no workspace on this computer.".into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let rx = offload(cx, move || {
            let mut matched = false;
            let mut refused = None;
            let mut other = Vec::new();
            for (ws, header) in targets {
                // A workspace with another password is listed, not kept.
                if header.unlock(pw.expose()).is_err() {
                    other.push(ws);
                    continue;
                }
                matched = true;
                if let Err(e) = opnterm_vault::login_unlock::store(ws.0, pw.expose()) {
                    refused = Some(e.to_string());
                }
            }
            match (matched, refused) {
                (false, _) => Enrolled::WrongPassword,
                (true, Some(e)) => Enrolled::Refused(e),
                (true, None) => Enrolled::Done(other),
            }
        });
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or(Enrolled::Refused("interrupted".into()));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.password.update(cx, |f, cx| f.set_text("", cx));
                match r {
                    Enrolled::Done(other) => {
                        let only = this.only;
                        crate::AppSettings::update(cx, |s| {
                            if let Some(k) = only {
                                s.login_unlock_skip.retain(|w| *w != k);
                            } else {
                                s.login_unlock_skip.clear();
                                // The computer's own lock is the lock now:
                                // the default idle timer would only add
                                // password prompts. A delay the user chose
                                // stays.
                                if s.auto_lock_minutes == DEFAULT_AUTO_LOCK_MINUTES {
                                    s.auto_lock_minutes = AUTO_LOCK_NEVER;
                                }
                            }
                            s.login_unlock = true;
                        });
                        cx.emit(LoginUnlockChanged);
                        if other.is_empty() {
                            cx.emit(Dismissed);
                        } else {
                            let d = this.data.read(cx);
                            this.left =
                                Some(other.iter().map(|w| d.login_unlock_label(*w)).collect());
                        }
                    }
                    Enrolled::WrongPassword => {
                        this.error = Some("Wrong password. Try again.".into())
                    }
                    Enrolled::Refused(e) => {
                        this.error = Some(format!("The login keychain did not accept it: {e}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// [`LoginUnlockDialog`] kept or changed a keychain item: the Security page
/// reads them again.
pub struct LoginUnlockChanged;

impl EventEmitter<LoginUnlockChanged> for LoginUnlockDialog {}

impl Render for LoginUnlockDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(22.0))
            .child(title(match self.only {
                Some(k) => format!(
                    "Unlock {} with my computer login",
                    self.data.read(cx).login_unlock_label(k)
                ),
                None => "Unlock with my computer login".to_string(),
            }));
        let body = match &self.left {
            Some(left) => body.child(caption(
                format!(
                    "Turned on. These workspaces have another master password, so they \
                     still ask for it: {}. Turn each on in Settings \u{203a} Security with \
                     its own password.",
                    left.join(", ")
                ),
                &theme,
            )),
            None => body
                .child(caption(LOGIN_UNLOCK_HELP, &theme))
                .child(field("Master password", self.password.clone(), &theme))
                .children(self.error.clone().map(|e| error_text(e, &theme))),
        };
        if self.left.is_some() {
            let done = button("login-unlock-done", "Done", ButtonKind::Primary, &theme)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed)));
            let footer = modal_footer(&theme).child(div().flex_1()).child(done);
            return backdrop().child(modal_panel(440.0, &theme).child(body).child(footer));
        }
        let ok = button(
            "login-unlock-ok",
            if self.busy {
                "Checking\u{2026}"
            } else {
                "Turn on"
            },
            ButtonKind::Primary,
            &theme,
        );
        let footer = modal_footer(&theme)
            .child(div().flex_1())
            .child(
                button(
                    "login-unlock-cancel",
                    s.get("cancel", false).to_string(),
                    ButtonKind::Secondary,
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.busy {
                        cx.emit(Dismissed)
                    }
                })),
            )
            .child(if self.busy {
                disabled(ok)
            } else {
                ok.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
            });
        backdrop().child(modal_panel(440.0, &theme).child(body).child(footer))
    }
}

/// The help text under the setting and in its dialog.
pub const LOGIN_UNLOCK_HELP: &str = "Unlocks your workspaces, server ones included, when you \
     log in to or unlock this computer, and locks them when the computer locks. Anyone using \
     your unlocked computer can open them without the master password.";
