// SPDX-License-Identifier: GPL-3.0-or-later
//! "Forgot master password" for a server account: the recovery key sets a
//! new master password (with a two-factor code when the account has it).
//! The reset ends every session and makes a new recovery key, shown once;
//! then the account signs in again with the new password, through the
//! usual sign-in (which also asks for a two-factor code).
//!
//! The steps are [`RecoverFlow`] in `opnterm-state`; the reset runs on the
//! app's tokio runtime. Nothing secret leaves this computer: the recovery
//! key opens the account key here, and the server gets only proofs.

use std::sync::Arc;

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Styled, Subscription,
    Window, div, prelude::*, px,
};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::WorkspaceKind;
use opnterm_core::secret::Secret;
use opnterm_state::AppData;
use opnterm_state::recover_flow::{RecoverFlow, RecoverStep};
use opnterm_state::vault_flow::recovery_file_text;
use opnterm_sync::{
    AdminRecoveryNotice, ServerAddress, SyncError, admin_recovery_notice, enroll_admin_recovery,
    request_admin_recovery, reset_with_recovery_key,
};

use crate::dialogs::{ConfirmDialog, Dismissed};
use crate::modal::ModalLayer;
use crate::offload::spawn_async;
use crate::server_dialogs::{AddWorkspaceDialog, one_time_box, title};
use crate::server_sessions::{Client, HeldSecrets, client_for, session_call};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::vault_dialogs::write_private;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, checkbox, disabled, error_text, field, modal_footer,
    modal_panel,
};

/// After a server workspace was unlocked or signed in: if an admin turned
/// admin recovery on and this account takes no part yet, the person is
/// told (a dialog in `modals`) and, once they agree, its key is sealed to
/// the server's recovery key. "Not now" asks again at the next unlock.
pub fn check_admin_recovery(
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    ws: WorkspaceId,
    cx: &mut App,
) {
    let Some(rx) = session_call(&data, ws, cx, |client, shared| async move {
        admin_recovery_notice(&client, &shared).await
    }) else {
        return;
    };
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(notice))) = rx.recv().await else {
            return;
        };
        cx.update(|cx| show_admin_notice(data, modals, ws, notice, cx));
    })
    .detach();
}

fn show_admin_notice(
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    ws: WorkspaceId,
    notice: AdminRecoveryNotice,
    cx: &mut App,
) {
    let body = format!(
        "An admin turned on admin account recovery for this server. If you lose both your \
         master password and your recovery key, an admin can give you a one-time code to set \
         a new password. That also means the server\u{2019}s admins can read your vault, as \
         you can.\n\nYour vault\u{2019}s key is sealed to the server\u{2019}s recovery key once \
         you continue. Its fingerprint, to compare with what your admin sees:\n{}",
        notice.fingerprint
    );
    let view = cx.new(|cx| {
        ConfirmDialog::new(
            "Admins of this server can restore your access",
            body,
            "I understand",
            move |cx| {
                let vault = data
                    .read(cx)
                    .account_of(ws)
                    .and_then(|a| data.read(cx).account_vault(a))
                    .map(|v| v.duplicate())
                    .ok_or_else(|| "The workspace is locked.".to_string())?;
                let n = notice.clone();
                session_call(&data, ws, cx, move |client, shared| async move {
                    enroll_admin_recovery(&client, &shared, &vault, &n).await
                })
                .ok_or_else(|| "Not signed in to the server.".to_string())?;
                Ok(())
            },
            cx,
        )
        .safe()
    });
    modals.update(cx, |m, cx| m.show(view, cx));
}

/// Emitted (with [`AfterReset::Event`]) once the new recovery key was
/// stored: sign in with this password.
pub struct Recovered {
    pub email: String,
    pub password: Secret,
}

/// What comes after the new recovery key.
enum AfterReset {
    /// Open "Sign in again" for this workspace, with the new password.
    SignInAgain(WorkspaceId),
    /// Emit [`Recovered`] (the sign-in dialog under this one signs in).
    Event,
}

pub struct ForgotPasswordDialog {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    client: Arc<Client>,
    host: String,
    after: AfterReset,
    flow: RecoverFlow,
    email: Entity<TextField>,
    key: Entity<TextField>,
    password: Entity<TextField>,
    confirm: Entity<TextField>,
    code: Entity<TextField>,
    /// After the reset: the account, the new recovery key (shown once) and
    /// the new password (for the sign-in that follows).
    done_email: String,
    new_key: Option<Secret>,
    new_password: Option<Secret>,
    stored: bool,
    note: Option<String>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for ForgotPasswordDialog {}
impl EventEmitter<Recovered> for ForgotPasswordDialog {}

impl Focusable for ForgotPasswordDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.flow.step {
            RecoverStep::Form if self.email.read(cx).text().is_empty() => {
                self.email.focus_handle(cx)
            }
            RecoverStep::Form => self.key.focus_handle(cx),
            RecoverStep::NewKey => self.focus.clone(),
        }
    }
}

impl ForgotPasswordDialog {
    /// For the locked server workspace `ws` (from its unlock dialog): once
    /// done, "Sign in again" opens with the new password. `None` if `ws` is
    /// not a server workspace.
    pub fn for_workspace(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        ws: WorkspaceId,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let w = data.read(cx).workspace(ws)?.clone();
        let WorkspaceKind::Server { url } = &w.kind else {
            return None;
        };
        let host = ServerAddress::parse(url).ok()?.display_host();
        let client = client_for(url).ok()?;
        Some(cx.new(|cx| {
            Self::new(
                data,
                modals,
                client,
                host,
                &w.name,
                AfterReset::SignInAgain(ws),
                cx,
            )
        }))
    }

    /// From a sign-in form: emits [`Recovered`] once done.
    pub fn for_sign_in(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        client: Arc<Client>,
        host: String,
        email: &str,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| Self::new(data, modals, client, host, email, AfterReset::Event, cx))
    }

    fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        client: Arc<Client>,
        host: String,
        email: &str,
        after: AfterReset,
        cx: &mut Context<Self>,
    ) -> Self {
        let email_text = email.to_string();
        let email = cx.new(|cx| {
            let mut f = TextField::new("", cx).placeholder("you@example.net");
            f.set_text(&email_text, cx);
            f
        });
        let key = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .masked()
                .placeholder("XXXX-XXXX-XXXX-\u{2026}")
        });
        let password = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder("At least 12 characters")
        });
        let confirm = cx.new(|cx| TextField::new("", cx).masked().placeholder("Repeat it"));
        let code = cx.new(|cx| TextField::new("", cx).mono().placeholder("123456"));
        let mut subs: Vec<Subscription> = [&email, &key, &password, &confirm, &code]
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
        ForgotPasswordDialog {
            data,
            modals,
            client,
            host,
            after,
            flow: RecoverFlow::default(),
            email,
            key,
            password,
            confirm,
            code,
            done_email: String::new(),
            new_key: None,
            new_password: None,
            stored: false,
            note: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The new recovery key is on screen: locking waits.
    pub fn shows_one_time_secret(&self) -> bool {
        self.flow.shows_one_time_secret()
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.flow.busy && !self.flow.shows_one_time_secret() {
            self.clear_secrets(cx);
            cx.emit(Dismissed);
        }
    }

    fn clear_secrets(&mut self, cx: &mut Context<Self>) {
        for f in [&self.key, &self.password, &self.confirm, &self.code] {
            f.update(cx, |f, cx| f.set_text("", cx));
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.flow.step {
            RecoverStep::Form => self.reset(cx),
            RecoverStep::NewKey => self.finish(cx),
        }
        cx.notify();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        let email = self.email.read(cx).text().to_string();
        let key = Secret::from(self.key.read(cx).text().to_string());
        let pw = Secret::from(self.password.read(cx).text().to_string());
        let again = Secret::from(self.confirm.read(cx).text().to_string());
        let code = self.code.read(cx).text().to_string();
        let Some(input) =
            self.flow
                .submit(&email, key.expose(), pw.expose(), again.expose(), &code)
        else {
            return;
        };
        let client = self.client.clone();
        let email = input.email.clone();
        let new_pw = Secret::from(pw.expose().to_string());
        let rx = spawn_async(cx, async move {
            reset_with_recovery_key(
                &client,
                &email,
                key.expose(),
                new_pw.expose(),
                input.code.as_deref(),
            )
            .await
        });
        let email = input.email;
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                // A two-factor code is used up either way.
                this.code.update(cx, |f, cx| f.set_text("", cx));
                let r = r.map(|new_key| {
                    this.new_key = Some(Secret::from(new_key.to_display()));
                    this.new_password = Some(pw);
                    this.done_email = email;
                    this.clear_secrets(cx);
                });
                this.flow.reset_result(r);
                HeldSecrets::set(cx.entity_id(), this.flow.shows_one_time_secret(), cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The new key was stored: sign in with the new password.
    fn finish(&mut self, cx: &mut Context<Self>) {
        if !self.stored {
            return;
        }
        self.new_key = None;
        HeldSecrets::set(cx.entity_id(), false, cx);
        let Some(password) = self.new_password.take() else {
            cx.emit(Dismissed);
            return;
        };
        match self.after {
            AfterReset::SignInAgain(ws) => {
                let (data, modals) = (self.data.clone(), self.modals.clone());
                if let Some(view) = AddWorkspaceDialog::sign_in_again(data, modals.clone(), ws, cx)
                {
                    view.update(cx, |d, cx| d.sign_in_with(&password, cx));
                    modals.update(cx, |m, cx| m.show(view, cx));
                }
            }
            AfterReset::Event => cx.emit(Recovered {
                email: self.done_email.clone(),
                password,
            }),
        }
        cx.emit(Dismissed);
    }

    /// "Ask an admin": a request the server's admins see, if admin
    /// recovery is on for the account (the answer never says).
    fn ask_admin(&mut self, cx: &mut Context<Self>) {
        let email = self.email.read(cx).text().to_string();
        if email.trim().is_empty() {
            self.flow.error = Some("Enter your email first.".into());
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let rx = spawn_async(
            cx,
            async move { request_admin_recovery(&client, &email).await },
        );
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(()) => {
                        this.flow.error = None;
                        this.note = Some(
                            "Asked. If admin recovery is on for your account, the server\u{2019}s \
                             admins see your request. Tell one of them it was you; they give you \
                             a one-time code to type where the recovery key goes."
                                .into(),
                        );
                    }
                    Err(e) => this.flow.error = Some(e.user_message()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn file_text(&self) -> Option<String> {
        self.new_key.as_ref().map(|k| {
            recovery_file_text(k.expose(), &format!("{} ({})", self.done_email, self.host))
        })
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(k) = &self.new_key {
            cx.write_to_clipboard(ClipboardItem::new_string(k.expose().to_string()));
            self.note = Some("Copied to the clipboard.".into());
            cx.notify();
        }
    }

    fn save_text(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.file_text() else {
            return;
        };
        let home = std::env::var_os("HOME")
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

    fn form(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().text_color(theme.text_muted).child(
                "Your recovery key, or a one-time code from an admin, sets a new master \
                 password. Your hosts and other items stay as they are. Every device is \
                 signed out; sign in again with the new password.",
            ))
            .child(field("Email", self.email.clone(), theme))
            .child(field(
                "Recovery key or the admin\u{2019}s code",
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().child(self.key.clone()))
                    .child(
                        button(
                            "fp-show",
                            if self.key.read(cx).is_masked() {
                                "Show"
                            } else {
                                "Hide"
                            },
                            ButtonKind::Ghost,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.key.update(cx, |f, cx| {
                                let m = f.is_masked();
                                f.set_masked(!m, cx)
                            });
                        })),
                    ),
                theme,
            ))
            .child(field("New master password", self.password.clone(), theme))
            .child(field("Repeat new password", self.confirm.clone(), theme));
        if self.flow.needs_code {
            body = body.child(
                field("Two-factor code", self.code.clone(), theme).child(caption(
                    "From your authenticator app, or one of your recovery codes.",
                    theme,
                )),
            );
        }
        if self.flow.busy {
            body = body.child(caption("Resetting\u{2026}", theme));
        }
        body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(caption(
                    "No recovery key? If the server\u{2019}s admins turned on admin account \
                     recovery (you were told), ask them to restore your access.",
                    theme,
                ))
                .child(
                    div().child(
                        button("fp-ask-admin", "Ask an admin", ButtonKind::Secondary, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.ask_admin(cx))),
                    ),
                )
                .children(self.note.clone().map(|n| caption(n, theme))),
        )
    }

    fn new_key_view(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let key = self
            .new_key
            .as_ref()
            .map(|k| k.expose().to_string())
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().text_color(theme.text_muted).child(
                "Your master password was changed. Your old recovery key no longer works: \
                 this is your new one. Store it somewhere safe and offline. It is shown \
                 only now.",
            ))
            .child(one_time_box(div().child(key).into_any_element(), theme))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        button("fp-copy", "Copy", ButtonKind::Secondary, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    )
                    .child(
                        button(
                            "fp-save",
                            "Save as text\u{2026}",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.save_text(cx))),
                    ),
            )
            .children(self.note.clone().map(|n| caption(n, theme)))
            .child(
                checkbox(
                    "fp-stored",
                    self.stored,
                    true,
                    div().child("I\u{2019}ve stored my new recovery key somewhere safe"),
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.stored = !this.stored;
                    cx.notify();
                })),
            )
    }
}

impl Render for ForgotPasswordDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let step = self.flow.step;
        if step == RecoverStep::NewKey && !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        let (heading, body) = match step {
            RecoverStep::Form => ("Forgot master password", self.form(&theme, cx)),
            RecoverStep::NewKey => ("Save your new recovery key", self.new_key_view(&theme, cx)),
        };
        let body = body.children(self.flow.error.clone().map(|e| error_text(e, &theme)));
        let busy = self.flow.busy;
        let (label, enabled) = match step {
            RecoverStep::Form if busy => ("Resetting\u{2026}", false),
            RecoverStep::Form => ("Reset password", true),
            RecoverStep::NewKey => ("Continue to sign in", self.stored),
        };
        let ok = button("fp-ok", label, ButtonKind::Primary, &theme);
        let mut footer = modal_footer(&theme).child(div().flex_1());
        if step == RecoverStep::Form {
            footer = footer.child(
                button(
                    "fp-cancel",
                    theme.strings.get("cancel", false).to_string(),
                    ButtonKind::Secondary,
                    &theme,
                )
                .when(!busy, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                }),
            );
        }
        footer = footer.child(if enabled {
            ok.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
        } else {
            disabled(ok)
        });
        backdrop().child(
            modal_panel(480.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "enter" && this.flow.shows_one_time_secret() {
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
                        .child(title(heading))
                        .child(caption(self.host.clone(), &theme)),
                )
                .child(div().px(px(24.0)).py(px(14.0)).child(body))
                .child(footer),
        )
    }
}
