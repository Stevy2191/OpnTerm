// SPDX-License-Identifier: GPL-3.0-or-later
//! The saved-credentials library (mockup `Credentials.dc.html`, left) and
//! the new/edit credential dialog. Labels and counts come from
//! `opnterm-state::credentials`.

use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window, div, prelude::*, px,
};
use opnterm_core::ids::{CredentialId, WorkspaceId};
use opnterm_core::model::Credential;
use opnterm_core::model::CredentialKind;
use opnterm_core::secret::Secret;
use opnterm_ssh::agent::detect_agent_sockets;
use opnterm_state::{
    AppData, CredentialDraft, SignInKind, credential_usage, private_key_kind, private_key_label,
    signs_in_with, used_by_label,
};

use crate::dialogs::{ConfirmDialog, Dismissed};
use crate::modal::ModalLayer;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, error_text, field, modal_footer, modal_panel, segment,
    segments,
};

/// The credential table of one workspace.
pub struct CredentialsView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workspace: WorkspaceId,
    focus: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<Dismissed> for CredentialsView {}

impl Focusable for CredentialsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CredentialsView {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.observe(&data, |_, _, cx| cx.notify());
        CredentialsView {
            data,
            modals,
            workspace,
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }

    fn edit(&mut self, id: Option<CredentialId>, cx: &mut Context<Self>) {
        let (data, modals, w) = (self.data.clone(), self.modals.clone(), self.workspace);
        let view = cx.new(|cx| CredentialDialog::new(data, modals, w, id, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }
}

impl Render for CredentialsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = theme.strings.clone();
        let data = self.data.read(cx);
        let workspaces: Vec<(WorkspaceId, String, bool)> = data
            .workspaces()
            .iter()
            .map(|w| (w.id, w.name.clone(), data.is_unlocked(w.id)))
            .collect();
        let ws = data.workspace(self.workspace).cloned();
        let snap = data.snapshot(self.workspace).cloned().unwrap_or_default();

        let mut switcher = segments(&theme);
        for (i, (id, name, unlocked)) in workspaces.iter().enumerate() {
            let id = *id;
            let seg = segment(
                ("ws", i),
                name.clone(),
                id == self.workspace,
                *unlocked,
                &theme,
            );
            switcher = switcher.child(if *unlocked {
                seg.on_click(cx.listener(move |this, _, _, cx| {
                    this.workspace = id;
                    cx.notify();
                }))
            } else {
                seg
            });
        }

        let col = |w: f32| {
            div()
                .w(px(w))
                .flex_shrink_0()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
        };
        let header = div()
            .flex()
            .flex_row()
            .px(px(12.0))
            .py(px(8.0))
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text_muted)
            .child(col(190.0).child("NAME"))
            .child(col(130.0).child("USERNAME"))
            .child(col(170.0).child("SIGNS IN WITH"))
            .child(div().flex_1().child("USED BY"));
        let mut table = div()
            .id("cred-table")
            .flex()
            .flex_col()
            .max_h(px(380.0))
            .overflow_y_scroll()
            .rounded(px(9.0))
            .border_1()
            .border_color(theme.border)
            .child(header);
        let mut creds: Vec<&Credential> = snap.credentials.iter().collect();
        creds.sort_by_key(|a| a.name.to_lowercase());
        for (i, c) in creds.iter().enumerate() {
            let used = ws
                .as_ref()
                .map(|w| used_by_label(&credential_usage(&snap, w, c.id)))
                .unwrap_or_default();
            let user = match &c.domain {
                Some(d) => format!("{d}\\{}", c.username),
                None if c.username.is_empty() => "(prompted)".into(),
                None => c.username.clone(),
            };
            let id = c.id;
            table = table.child(
                div()
                    .id(("cred", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .h(px(36.0))
                    .px(px(12.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.bg_input))
                    .child(
                        col(190.0)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(c.name.clone()),
                    )
                    .child(
                        col(130.0)
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.0))
                            .child(user),
                    )
                    .child(
                        col(170.0)
                            .text_color(theme.text_muted)
                            .child(signs_in_with(c)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(theme.text_muted)
                            .child(used),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.edit(Some(id), cx))),
            );
        }
        if creds.is_empty() {
            table = table.child(
                div()
                    .px(px(12.0))
                    .py(px(14.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .text_color(theme.text_muted)
                    .child("No saved credentials yet."),
            );
        }

        backdrop().child(
            modal_panel(760.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.emit(Dismissed);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .px(px(22.0))
                        .py(px(18.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(14.0))
                                .child(
                                    div()
                                        .text_size(px(16.0))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(format!("Saved {}", s.get("credentials", false).to_lowercase())),
                                )
                                .child(switcher)
                                .child(div().flex_1())
                                .child(
                                    button("new-cred", "New credential", ButtonKind::Primary, &theme)
                                        .on_click(cx.listener(|this, _, _, cx| this.edit(None, cx))),
                                ),
                        )
                        .child(caption(
                            "Each workspace has its own credentials. They never go to another workspace.",
                            &theme,
                        ))
                        .child(table)
                        .child(caption(
                            "Change a credential once and every host and folder using it picks up the change.",
                            &theme,
                        )),
                )
                .child(
                    modal_footer(&theme).child(div().flex_1()).child(
                        button("done", "Done", ButtonKind::Secondary, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    ),
                ),
        )
    }
}

/// The Bitwarden agent socket, if one exists.
fn bitwarden_socket() -> Option<PathBuf> {
    let env = std::env::var("SSH_AUTH_SOCK").ok();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    detect_agent_sockets(env.as_deref(), Path::new(&home))
        .into_iter()
        .find(|s| s.label.starts_with("Bitwarden"))
        .map(|s| s.path)
}

/// New / edit credential.
pub struct CredentialDialog {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workspace: WorkspaceId,
    base: Option<Credential>,
    sign_in: SignInKind,
    name: Entity<TextField>,
    username: Entity<TextField>,
    domain: Entity<TextField>,
    password: Entity<TextField>,
    /// A newly pasted private key. Never rendered; only its type is shown.
    private_key: Option<Secret>,
    key_error: Option<String>,
    key_passphrase: Entity<TextField>,
    socket: Entity<TextField>,
    key_hint: Entity<TextField>,
    message: Option<(bool, String)>,
    errors: Vec<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for CredentialDialog {}

impl Focusable for CredentialDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl CredentialDialog {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        id: Option<CredentialId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = id.and_then(|id| {
            data.read(cx)
                .snapshot(workspace)?
                .credentials
                .iter()
                .find(|c| c.id == id)
                .cloned()
        });
        let d = base
            .as_ref()
            .map(CredentialDraft::from_credential)
            .unwrap_or_default();
        let keep = |has: bool, p: &str| {
            if has {
                "Leave empty to keep the saved one".to_string()
            } else {
                p.to_string()
            }
        };
        let has_pw = d.keeps_secret(base.as_ref()) && d.sign_in == SignInKind::Password;
        let has_key = d.keeps_secret(base.as_ref()) && d.sign_in == SignInKind::Key;
        let name = cx.new(|cx| TextField::new(&d.name, cx).placeholder("netadmin (switches)"));
        let username = cx.new(|cx| {
            TextField::new(&d.username, cx)
                .mono()
                .placeholder("admin or DOMAIN\\admin")
        });
        let domain = cx.new(|cx| TextField::new(&d.domain, cx).mono().placeholder("Optional"));
        let password = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder(keep(has_pw, "Password"))
        });
        let key_passphrase = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder(keep(has_key, "Key passphrase (optional)"))
        });
        let socket = cx.new(|cx| {
            TextField::new(&d.socket, cx)
                .mono()
                .placeholder("Default agent (SSH_AUTH_SOCK)")
        });
        let key_hint =
            cx.new(|cx| TextField::new(&d.key_hint, cx).placeholder("Optional: which key to use"));
        let mut subs = Vec::new();
        for f in [
            &name,
            &username,
            &domain,
            &password,
            &key_passphrase,
            &socket,
            &key_hint,
        ] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.save(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {}
            }));
        }
        CredentialDialog {
            data,
            modals,
            workspace,
            sign_in: d.sign_in,
            base,
            name,
            username,
            domain,
            password,
            private_key: None,
            key_error: None,
            key_passphrase,
            socket,
            key_hint,
            message: None,
            errors: Vec::new(),
            _subs: subs,
        }
    }

    fn draft(&self, cx: &App) -> CredentialDraft {
        let t = |f: &Entity<TextField>| f.read(cx).text().to_string();
        CredentialDraft {
            name: t(&self.name),
            username: t(&self.username),
            domain: t(&self.domain),
            sign_in: self.sign_in,
            password: t(&self.password),
            private_key: self
                .private_key
                .as_ref()
                .map(|k| k.expose().to_string())
                .unwrap_or_default(),
            key_passphrase: t(&self.key_passphrase),
            socket: t(&self.socket),
            key_hint: t(&self.key_hint),
            // No notes field here yet (the Credentials page adds one): an
            // edit keeps what is saved.
            notes: self
                .base
                .as_ref()
                .map(|b| b.notes.clone())
                .unwrap_or_default(),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        match self
            .draft(cx)
            .to_credential(self.base.as_ref(), self.workspace)
        {
            Ok(c) => {
                let r = self.data.update(cx, |d, cx| {
                    let r = d.save_credential(&c);
                    cx.notify();
                    r
                });
                match r {
                    Ok(()) => cx.emit(Dismissed),
                    Err(e) => self.errors = vec![format!("Could not save: {e}")],
                }
            }
            Err(errs) => self.errors = errs.iter().map(|e| e.message().to_string()).collect(),
        }
        cx.notify();
    }

    /// Takes a private key from the clipboard. The key text is never put in
    /// a text field or drawn; the dialog only shows its type.
    fn paste_key(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|c| c.text());
        match text {
            Some(t) if private_key_kind(&t).is_some() => {
                self.private_key = Some(Secret::from(t.trim().to_string()));
                self.key_error = None;
            }
            _ => self.key_error = Some("The clipboard does not hold a private key.".into()),
        }
        cx.notify();
    }

    fn key_row(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let stored = match self.base.as_ref().map(|b| &b.kind) {
            // A key stripped by a plain export is stored blank: it is not "saved".
            Some(CredentialKind::VaultKey { private_key, .. })
                if !private_key.expose().trim().is_empty() =>
            {
                Some(private_key)
            }
            _ => None,
        };
        let (label, set) = match (&self.private_key, stored) {
            (Some(k), _) => (private_key_label(k.expose()), true),
            (None, Some(k)) => (
                format!("{} \u{b7} saved", private_key_label(k.expose())),
                true,
            ),
            (None, None) => ("No private key yet".to_string(), false),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .bg(theme.bg_input)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .text_color(if set { theme.text } else { theme.text_muted })
                            .child(label),
                    )
                    .child(
                        button(
                            "paste-key",
                            if set {
                                "Replace\u{2026}"
                            } else {
                                "Paste from clipboard"
                            },
                            ButtonKind::Ghost,
                            theme,
                        )
                        .h(px(28.0))
                        .on_click(cx.listener(|this, _, _, cx| this.paste_key(cx))),
                    ),
            )
            .child(caption(
                "Copy the key, then paste it here. The key is never shown.",
                theme,
            ))
            .children(self.key_error.clone().map(|e| error_text(e, theme)))
    }

    fn detect(&mut self, cx: &mut Context<Self>) {
        match bitwarden_socket() {
            Some(p) => {
                self.socket
                    .update(cx, |f, cx| f.set_text(&p.to_string_lossy(), cx));
                self.message = Some((true, "Found the Bitwarden SSH agent.".into()));
            }
            None => {
                self.message = Some((
                    false,
                    "No Bitwarden SSH agent found. Turn on the SSH agent in Bitwarden\u{2019}s settings.".into(),
                ))
            }
        }
        cx.notify();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(base) = self.base.clone() else {
            return;
        };
        let data = self.data.clone();
        let usage = {
            let d = data.read(cx);
            match (d.workspace(self.workspace), d.snapshot(self.workspace)) {
                (Some(w), Some(s)) => credential_usage(s, w, base.id),
                _ => Default::default(),
            }
        };
        let body = if usage.is_used() {
            format!(
                "It is used by {}. Those hosts will have no credential until you pick another.",
                used_by_label(&usage)
            )
        } else {
            "This cannot be undone.".to_string()
        };
        let ws = self.workspace;
        let me = cx.weak_entity();
        let action = Theme::get(cx).strings.get("delete", false).to_string();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Delete \u{201c}{}\u{201d}?", base.name),
                body,
                action,
                move |cx| {
                    let r = data.update(cx, |d, cx| {
                        let r = d.delete(ws, base.id.0);
                        cx.notify();
                        r
                    });
                    if r.is_ok() {
                        let _ = me.update(cx, |_, cx| cx.emit(Dismissed));
                    }
                    r.map_err(|e| e.to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }
}

impl Render for CredentialDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = theme.strings.clone();
        let mut kinds = segments(&theme);
        for k in SignInKind::ALL {
            kinds = kinds.child(
                segment(
                    SharedString::from(format!("kind-{k:?}")),
                    k.label(),
                    self.sign_in == k,
                    true,
                    &theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sign_in = k;
                    this.errors.clear();
                    cx.notify();
                })),
            );
        }
        let secret: gpui::Div = match self.sign_in {
            SignInKind::Password => div().child(field("Password", self.password.clone(), &theme)),
            SignInKind::Key => div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(field("Private key", self.key_row(&theme, cx), &theme))
                .child(field("Key passphrase", self.key_passphrase.clone(), &theme)),
            SignInKind::Agent => div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap(px(8.0))
                        .child(div().flex_1().child(field("Agent socket", self.socket.clone(), &theme)))
                        .child(
                            button("detect", "Detect Bitwarden agent", ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.detect(cx))),
                        ),
                )
                .child(field("Key", self.key_hint.clone(), &theme))
                .children(self.message.clone().map(|(ok, m)| {
                    if ok {
                        div().text_size(px(12.0)).text_color(theme.success).child(m)
                    } else {
                        error_text(m, &theme)
                    }
                })),
            SignInKind::AskEveryTime => div().child(caption(
                "OpnTerm asks for the password each time you connect. The username above is prefilled.",
                &theme,
            )),
        };
        let title = if self.base.is_some() {
            "Edit credential"
        } else {
            "New credential"
        };
        backdrop().child(
            modal_panel(520.0, &theme)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .px(px(22.0))
                        .py(px(18.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(field("Name", self.name.clone(), &theme))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(12.0))
                                .child(div().flex_1().child(field(
                                    "Username",
                                    self.username.clone(),
                                    &theme,
                                )))
                                .child(div().flex_1().child(field(
                                    "Domain",
                                    self.domain.clone(),
                                    &theme,
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(caption("Signs in with", &theme))
                                .child(kinds),
                        )
                        .child(secret)
                        .children(self.errors.iter().map(|e| error_text(e.clone(), &theme))),
                )
                .child(
                    modal_footer(&theme)
                        .when(self.base.is_some(), |d| {
                            d.child(
                                button(
                                    "delete",
                                    s.get("delete", false).to_string(),
                                    ButtonKind::Ghost,
                                    &theme,
                                )
                                .text_color(theme.danger)
                                .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                            )
                        })
                        .child(div().flex_1())
                        .child(
                            button(
                                "cancel",
                                s.get("cancel", false).to_string(),
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        )
                        .child(
                            button(
                                "save",
                                s.get("save", false).to_string(),
                                ButtonKind::Primary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}
