// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialogs for a signed-in server account (Settings → Workspaces): change
//! the master password, turn two-factor on (QR code, code, recovery codes)
//! and off. The steps are in `opnterm-state` (`account`); the calls run on
//! the app's tokio runtime, never on this thread.

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::*, px,
};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::secret::Secret;
use opnterm_state::{
    AppData, ServerPasswordFlow, TotpDisableFlow, TotpSetupFlow, TotpSetupStep, qr_modules,
    recovery_codes_file_text,
};
use opnterm_sync::{
    SyncError, change_password, confirm_two_factor, disable_two_factor, start_two_factor,
};
use zeroize::Zeroizing;

use crate::dialogs::Dismissed;
use crate::modal::ModalLayer;
use crate::server_dialogs::AddWorkspaceDialog;
use crate::server_dialogs::{one_time_box, qr_view, title};
use crate::server_sessions::{HeldSecrets, session_call};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::vault_dialogs::write_private;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, checkbox, disabled, error_text, field, modal_footer,
    modal_panel,
};

fn masked(placeholder: &str, cx: &mut App) -> Entity<TextField> {
    let p = placeholder.to_string();
    cx.new(|cx| TextField::new("", cx).masked().placeholder(p))
}

fn subscribe_fields<V: EventEmitter<Dismissed> + 'static>(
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

fn not_signed_in() -> SyncError {
    SyncError::SignedOut
}

fn interrupted() -> SyncError {
    SyncError::Network("interrupted".into())
}

/// The account's host and email, for headings and the codes file.
fn account_label(data: &Entity<AppData>, ws: WorkspaceId, cx: &App) -> (String, String) {
    let d = data.read(cx);
    let email = d.workspace(ws).map(|w| w.name.clone()).unwrap_or_default();
    let host = d
        .workspace(ws)
        .and_then(|w| match &w.kind {
            opnterm_core::model::WorkspaceKind::Server { url } => {
                opnterm_sync::ServerAddress::parse(url)
                    .ok()
                    .map(|a| a.display_host())
            }
            _ => None,
        })
        .unwrap_or_default();
    (host, email)
}

fn footer_buttons(
    theme: &Theme,
    cancel: Option<gpui::Stateful<gpui::Div>>,
    ok: gpui::Stateful<gpui::Div>,
) -> gpui::Div {
    modal_footer(theme)
        .child(div().flex_1())
        .children(cancel)
        .child(ok)
}

// ----- change master password -----

/// Change the master password of a server account. The new header is
/// cached here; this device stays signed in, the others are signed out.
pub struct ServerPasswordDialog {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    ws: WorkspaceId,
    flow: ServerPasswordFlow,
    /// The header here is out of date: offer "Sign in again".
    offer_sign_in: bool,
    current: Entity<TextField>,
    new_password: Entity<TextField>,
    confirm: Entity<TextField>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for ServerPasswordDialog {}

impl Focusable for ServerPasswordDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.current.focus_handle(cx)
    }
}

impl ServerPasswordDialog {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        ws: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let current = masked("Current master password", cx);
        let new_password = masked("At least 12 characters", cx);
        let confirm = masked("Repeat the new password", cx);
        let subs = subscribe_fields(
            &[&current, &new_password, &confirm],
            cx,
            Self::submit,
            Self::cancel,
        );
        ServerPasswordDialog {
            data,
            modals,
            ws,
            flow: ServerPasswordFlow::default(),
            offer_sign_in: false,
            current,
            new_password,
            confirm,
            _subs: subs,
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.flow.busy {
            cx.emit(Dismissed);
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.flow.done {
            cx.emit(Dismissed);
            return;
        }
        let current = Secret::from(self.current.read(cx).text().to_string());
        let new = Secret::from(self.new_password.read(cx).text().to_string());
        let again = Zeroizing::new(self.confirm.read(cx).text().to_string());
        if !self.flow.submit(current.expose(), new.expose(), &again) {
            cx.notify();
            return;
        }
        let ws = self.ws;
        let header = self.data.read(cx).header(ws).cloned();
        let rx = header.and_then(|header| {
            session_call(&self.data, ws, cx, move |client, shared| async move {
                change_password(&client, &shared, &header, current.expose(), new.expose()).await
            })
        });
        let Some(rx) = rx else {
            self.flow.result(Err(not_signed_in()));
            cx.notify();
            return;
        };
        self.offer_sign_in = false;
        let data = self.data.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            // Stored through the data service, not the dialog: it may have
            // been closed meanwhile (headers stay loaded while locked), and
            // a changed password must reach the cached header regardless.
            let mut outcome = None;
            cx.update(|cx| {
                outcome = Some(match r {
                    Ok(h) => data
                        .update(cx, |d, cx| {
                            cx.notify();
                            d.set_vault_header(ws, h)
                        })
                        .map_err(|e| Err(e.to_string())),
                    Err(e) => Err(Ok(e)),
                });
            });
            let Some(outcome) = outcome else { return };
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(()) => this.flow.result(Ok(())),
                    Err(Err(save)) => {
                        this.flow.busy = false;
                        this.offer_sign_in = true;
                        this.flow.error = Some(format!(
                            "The password was changed on the server, but this computer could \
                             not store it ({save}). Sign in again with the new password."
                        ));
                    }
                    Err(Ok(e)) => {
                        this.offer_sign_in = e == SyncError::PasswordChangedElsewhere;
                        this.flow.result(Err(e));
                    }
                }
                for f in [&this.current, &this.new_password, &this.confirm] {
                    f.update(cx, |f, cx| f.set_text("", cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The header here is out of date: sign in with the account's current
    /// password (it replaces the header and the session).
    fn sign_in_again(&mut self, cx: &mut Context<Self>) {
        let (data, modals) = (self.data.clone(), self.modals.clone());
        cx.emit(Dismissed);
        if let Some(view) = AddWorkspaceDialog::sign_in_again(data, modals.clone(), self.ws, cx) {
            modals.update(cx, |m, cx| m.show(view, cx));
        }
    }
}

impl Render for ServerPasswordDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let (host, _) = account_label(&self.data, self.ws, cx);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(22.0))
            .child(title("Change master password"))
            .child(caption(host, &theme));
        if self.flow.done {
            body = body.child(div().text_color(theme.success).child(self.flow.done_text()));
        } else {
            body = body
                .child(field("Current password", self.current.clone(), &theme))
                .child(field("New password", self.new_password.clone(), &theme))
                .child(field("Repeat new password", self.confirm.clone(), &theme))
                .child(caption(
                    "The server checks the change but never sees either password. OpnTerm on \
                     your other computers is signed out of this account.",
                    &theme,
                ))
                .when(self.flow.busy, |d| {
                    d.child(caption("Changing the password\u{2026}", &theme))
                })
                .children(self.flow.error.clone().map(|e| error_text(e, &theme)));
        }
        let busy = self.flow.busy;
        let ok = button(
            "spw-ok",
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
        let ok = if busy {
            disabled(ok)
        } else {
            ok.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
        };
        let sign_in = (self.offer_sign_in && !busy).then(|| {
            button(
                "spw-sign-in",
                "Sign in again\u{2026}",
                ButtonKind::Secondary,
                &theme,
            )
            .on_click(cx.listener(|this, _, _, cx| this.sign_in_again(cx)))
        });
        let cancel = (!self.flow.done).then(|| {
            button(
                "spw-cancel",
                theme.strings.get("cancel", false).to_string(),
                ButtonKind::Secondary,
                &theme,
            )
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
        });
        backdrop().child(
            modal_panel(440.0, &theme).child(body).child(
                modal_footer(&theme)
                    .children(sign_in)
                    .child(div().flex_1())
                    .children(cancel)
                    .child(ok),
            ),
        )
    }
}

// ----- two-factor on -----

/// The secret being set up: a QR code and the key as text.
struct Setup {
    secret: Secret,
    qr: Option<(usize, Vec<bool>)>,
}

/// Turn on two-factor: the password, the QR code and a code, then the 10
/// recovery codes (shown once; locking waits).
pub struct TwoFactorDialog {
    data: Entity<AppData>,
    ws: WorkspaceId,
    flow: TotpSetupFlow,
    password: Entity<TextField>,
    code: Entity<TextField>,
    setup: Option<Setup>,
    codes: Option<Zeroizing<Vec<String>>>,
    note: Option<String>,
    focused_step: TotpSetupStep,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for TwoFactorDialog {}

impl Focusable for TwoFactorDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.flow.step {
            TotpSetupStep::Scan => self.code.focus_handle(cx),
            _ => self.password.focus_handle(cx),
        }
    }
}

impl TwoFactorDialog {
    pub fn new(data: Entity<AppData>, ws: WorkspaceId, cx: &mut Context<Self>) -> Self {
        let password = masked("Master password", cx);
        let code = cx.new(|cx| TextField::new("", cx).mono().placeholder("123456"));
        let mut subs = subscribe_fields(&[&password, &code], cx, Self::submit, Self::cancel);
        let id = cx.entity_id();
        subs.push(cx.on_release(move |_, cx| HeldSecrets::set(id, false, cx)));
        TwoFactorDialog {
            data,
            ws,
            flow: TotpSetupFlow::default(),
            password,
            code,
            setup: None,
            codes: None,
            note: None,
            focused_step: TotpSetupStep::Password,
            _subs: subs,
        }
    }

    /// The recovery codes are on screen.
    pub fn shows_one_time_secret(&self) -> bool {
        self.flow.shows_one_time_secret()
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.flow.can_cancel() {
            cx.emit(Dismissed);
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.flow.step {
            TotpSetupStep::Password => self.start(cx),
            TotpSetupStep::Scan => self.confirm(cx),
            TotpSetupStep::Codes { .. } => {
                if self.flow.finish() {
                    self.codes = None;
                    cx.emit(Dismissed);
                }
            }
            TotpSetupStep::Done => cx.emit(Dismissed),
        }
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let pw = Secret::from(self.password.read(cx).text().to_string());
        if !self.flow.submit_password(pw.expose()) {
            return;
        }
        let ws = self.ws;
        let header = self.data.read(cx).header(ws).cloned();
        let rx = header.and_then(|header| {
            session_call(&self.data, ws, cx, move |client, shared| async move {
                start_two_factor(&client, &shared, &header, pw.expose()).await
            })
        });
        let Some(rx) = rx else {
            self.flow.started(Err(not_signed_in()));
            return;
        };
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.password.update(cx, |f, cx| f.set_text("", cx));
                let r = r.map(|s| {
                    this.setup = Some(Setup {
                        qr: qr_modules(&s.otpauth_url),
                        secret: Secret::from(s.secret_base32),
                    });
                });
                this.flow.started(r);
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let text = self.code.read(cx).text().to_string();
        let Some(code) = self.flow.submit_code(&text) else {
            return;
        };
        let ws = self.ws;
        let rx = session_call(&self.data, ws, cx, move |client, shared| async move {
            confirm_two_factor(&client, &shared, &code).await
        });
        let Some(rx) = rx else {
            self.flow.confirmed(Err(not_signed_in()));
            return;
        };
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.code.update(cx, |f, cx| f.set_text("", cx));
                let r = r.map(|codes| {
                    this.codes = Some(Zeroizing::new(codes));
                    this.setup = None;
                });
                this.flow.confirmed(r);
                // The codes are on screen now: no locking from here on.
                HeldSecrets::set(cx.entity_id(), this.flow.shows_one_time_secret(), cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.codes {
            cx.write_to_clipboard(ClipboardItem::new_string(c.join("\n")));
            self.note = Some("Copied to the clipboard.".into());
            cx.notify();
        }
    }

    fn save_text(&mut self, cx: &mut Context<Self>) {
        let Some(codes) = &self.codes else {
            return;
        };
        let (host, email) = account_label(&self.data, self.ws, cx);
        let text = Zeroizing::new(recovery_codes_file_text(codes, &host, &email));
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some("OpnTerm Two-Factor Recovery Codes.txt"));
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

impl Render for TwoFactorDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focused_step != self.flow.step {
            self.focused_step = self.flow.step;
            if self.flow.step == TotpSetupStep::Scan {
                window.focus(&self.code.focus_handle(cx), cx);
            }
        }
        let theme = Theme::get(cx).clone();
        HeldSecrets::set(cx.entity_id(), self.flow.shows_one_time_secret(), cx);
        let (host, _) = account_label(&self.data, self.ws, cx);
        let busy = self.flow.busy;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(22.0))
            .child(title("Set up two-factor sign-in"))
            .child(caption(host, &theme));
        let mut primary = "Continue";
        let mut enabled = !busy;
        match self.flow.step {
            TotpSetupStep::Password => {
                body = body
                    .child(div().text_color(theme.text_muted).child(
                        "Enter your master password to confirm it is you. It is checked on \
                         this computer; the server only gets a key derived from it.",
                    ))
                    .child(field("Master password", self.password.clone(), &theme));
                if busy {
                    body = body.child(caption("Checking\u{2026}", &theme));
                }
            }
            TotpSetupStep::Scan => {
                primary = if busy {
                    "Verifying\u{2026}"
                } else {
                    "Turn on two-factor"
                };
                body = body.child(div().text_color(theme.text_muted).child(
                    "Scan the code with an authenticator app (or type the key), then enter \
                     the 6-digit code it shows.",
                ));
                if let Some(s) = &self.setup {
                    if let Some((w, m)) = &s.qr {
                        body = body.child(div().flex().justify_center().child(qr_view(*w, m)));
                    }
                    body = body.child(field(
                        "Key",
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.5))
                            .child(s.secret.expose().to_string()),
                        &theme,
                    ));
                }
                body = body.child(field("6-digit code", self.code.clone(), &theme));
            }
            TotpSetupStep::Codes { stored } => {
                primary = "Done";
                enabled = stored;
                let mut grid = div().flex().flex_row().flex_wrap().gap(px(6.0));
                for c in self.codes.iter().flat_map(|c| c.iter()) {
                    grid = grid.child(div().w(px(180.0)).child(c.clone()));
                }
                body = body
                    .child(div().text_color(theme.text_muted).child(
                        "Two-factor is on. Each recovery code signs you in once if you lose \
                         your authenticator app. They are shown only now.",
                    ))
                    .child(one_time_box(grid.into_any_element(), &theme))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(
                                button("tfa-copy", "Copy", ButtonKind::Secondary, &theme)
                                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                            )
                            .child(
                                button(
                                    "tfa-save",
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
                            "tfa-stored",
                            stored,
                            true,
                            div().child("I\u{2019}ve stored them"),
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.flow.toggle_stored();
                            cx.notify();
                        })),
                    );
            }
            TotpSetupStep::Done => primary = "Close",
        }
        body = body.children(self.flow.error.clone().map(|e| error_text(e, &theme)));
        let ok = button("tfa-ok", primary, ButtonKind::Primary, &theme);
        let ok = if enabled {
            ok.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
        } else {
            disabled(ok)
        };
        let cancel = self.flow.can_cancel().then(|| {
            button(
                "tfa-cancel",
                theme.strings.get("cancel", false).to_string(),
                ButtonKind::Secondary,
                &theme,
            )
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
        });
        let cancel = cancel.filter(|_| self.flow.step != TotpSetupStep::Done);
        backdrop().child(
            modal_panel(480.0, &theme)
                .child(body)
                .child(footer_buttons(&theme, cancel, ok)),
        )
    }
}

// ----- two-factor off -----

/// Turn off two-factor: the password and a code or a recovery code.
pub struct TwoFactorOffDialog {
    data: Entity<AppData>,
    ws: WorkspaceId,
    flow: TotpDisableFlow,
    password: Entity<TextField>,
    code: Entity<TextField>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for TwoFactorOffDialog {}

impl Focusable for TwoFactorOffDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.password.focus_handle(cx)
    }
}

impl TwoFactorOffDialog {
    pub fn new(data: Entity<AppData>, ws: WorkspaceId, cx: &mut Context<Self>) -> Self {
        let password = masked("Master password", cx);
        let code = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("123456 or a recovery code")
        });
        let subs = subscribe_fields(&[&password, &code], cx, Self::submit, Self::cancel);
        TwoFactorOffDialog {
            data,
            ws,
            flow: TotpDisableFlow::default(),
            password,
            code,
            _subs: subs,
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.flow.busy {
            cx.emit(Dismissed);
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.flow.done {
            cx.emit(Dismissed);
            return;
        }
        let pw = Secret::from(self.password.read(cx).text().to_string());
        let input = Zeroizing::new(self.code.read(cx).text().to_string());
        let Some(code) = self.flow.submit(pw.expose(), &input) else {
            cx.notify();
            return;
        };
        let ws = self.ws;
        let header = self.data.read(cx).header(ws).cloned();
        let rx = header.and_then(|header| {
            session_call(&self.data, ws, cx, move |client, shared| async move {
                disable_two_factor(&client, &shared, &header, pw.expose(), &code).await
            })
        });
        let Some(rx) = rx else {
            self.flow.result(Err(not_signed_in()));
            cx.notify();
            return;
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                for f in [&this.password, &this.code] {
                    f.update(cx, |f, cx| f.set_text("", cx));
                }
                this.flow.result(r);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for TwoFactorOffDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let (host, _) = account_label(&self.data, self.ws, cx);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(22.0))
            .child(title("Turn off two-factor sign-in"))
            .child(caption(host, &theme));
        if self.flow.done {
            body = body.child(
                div()
                    .text_color(theme.success)
                    .child("Two-factor sign-in is off. Your recovery codes no longer work."),
            );
        } else {
            body = body
                .child(field("Master password", self.password.clone(), &theme))
                .child(field(
                    "Code from your authenticator app, or a recovery code",
                    self.code.clone(),
                    &theme,
                ))
                .when(self.flow.busy, |d| {
                    d.child(caption("Turning it off\u{2026}", &theme))
                })
                .children(self.flow.error.clone().map(|e| error_text(e, &theme)));
        }
        let busy = self.flow.busy;
        let ok = button(
            "tfo-ok",
            if self.flow.done { "Close" } else { "Turn off" },
            ButtonKind::Primary,
            &theme,
        );
        let ok = if busy {
            disabled(ok)
        } else {
            ok.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
        };
        let cancel = (!self.flow.done).then(|| {
            button(
                "tfo-cancel",
                theme.strings.get("cancel", false).to_string(),
                ButtonKind::Secondary,
                &theme,
            )
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
        });
        backdrop().child(
            modal_panel(440.0, &theme)
                .child(body)
                .child(footer_buttons(&theme, cancel, ok)),
        )
    }
}
