// SPDX-License-Identifier: GPL-3.0-or-later
//! Small modal dialogs: name entry (new folder, rename), confirmation
//! (delete), export, and the connection prompts (credentials,
//! keyboard-interactive, unknown host key).

use std::path::PathBuf;
use std::time::Instant;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, prelude::*, px,
};
use opnterm_core::export::{ExportOptions, Selection, export};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::secret::Secret;
use opnterm_state::{
    AppData, HostKeyAnswer, PasswordIssue, TRUST_DELAY, check_new_password, host_key_keypress,
    trust_allowed,
};
use tokio::sync::oneshot;

use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, disabled, error_text, field, modal_footer, modal_panel,
};

/// Emitted by a modal when it should be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dismissed;

type SaveName = Box<dyn Fn(String, &mut App) -> Result<(), String>>;

/// Asks for a name (new folder, rename).
pub struct NameDialog {
    title: SharedString,
    action: SharedString,
    field: Entity<TextField>,
    on_save: SaveName,
    error: Option<String>,
    _sub: Subscription,
}

impl EventEmitter<Dismissed> for NameDialog {}

impl Focusable for NameDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl NameDialog {
    pub fn new(
        title: impl Into<SharedString>,
        action: impl Into<SharedString>,
        initial: &str,
        on_save: impl Fn(String, &mut App) -> Result<(), String> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| TextField::new(initial, cx).placeholder("Name"));
        let sub = cx.subscribe(&field, |this: &mut Self, _, ev, cx| match ev {
            TextFieldEvent::Submit => this.save(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {}
        });
        NameDialog {
            title: title.into(),
            action: action.into(),
            field,
            on_save: Box::new(on_save),
            error: None,
            _sub: sub,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.field.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.error = Some("Enter a name.".into());
            cx.notify();
            return;
        }
        match (self.on_save)(name, cx) {
            Ok(()) => cx.emit(Dismissed),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
}

impl Render for NameDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        backdrop().child(
            modal_panel(380.0, &theme)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(self.title.clone()),
                        )
                        .child(self.field.clone())
                        .children(self.error.clone().map(|e| error_text(e, &theme))),
                )
                .child(
                    modal_footer(&theme)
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
                            button("save", self.action.clone(), ButtonKind::Primary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}

type Confirm = Box<dyn Fn(&mut App) -> Result<(), String>>;

/// "Delete …?" with Cancel / Delete.
pub struct ConfirmDialog {
    title: SharedString,
    body: SharedString,
    action: SharedString,
    on_confirm: Confirm,
    error: Option<String>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for ConfirmDialog {}

impl Focusable for ConfirmDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ConfirmDialog {
    pub fn new(
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        action: impl Into<SharedString>,
        on_confirm: impl Fn(&mut App) -> Result<(), String> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        ConfirmDialog {
            title: title.into(),
            body: body.into(),
            action: action.into(),
            on_confirm: Box::new(on_confirm),
            error: None,
            focus: cx.focus_handle(),
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        match (self.on_confirm)(cx) {
            Ok(()) => cx.emit(Dismissed),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
}

impl Render for ConfirmDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        backdrop().child(
            modal_panel(400.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    match e.keystroke.key.as_str() {
                        "escape" => cx.emit(Dismissed),
                        "enter" => this.confirm(cx),
                        _ => {}
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .p(px(20.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(self.title.clone()),
                        )
                        .child(div().text_color(theme.text_muted).child(self.body.clone()))
                        .children(self.error.clone().map(|e| error_text(e, &theme))),
                )
                .child(
                    modal_footer(&theme)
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
                            button("confirm", self.action.clone(), ButtonKind::Danger, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                        ),
                ),
        )
    }
}

/// Exports a folder or host to an `.opnterm` file. With an empty
/// passphrase, secrets are left out.
pub struct ExportDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    selection: Selection,
    title: SharedString,
    passphrase: Entity<TextField>,
    confirm: Entity<TextField>,
    path: Entity<TextField>,
    message: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for ExportDialog {}

impl Focusable for ExportDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.passphrase.focus_handle(cx)
    }
}

impl ExportDialog {
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        selection: Selection,
        name: &str,
        default_path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let passphrase = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder("Leave empty to export without secrets")
        });
        let confirm = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder("Repeat passphrase")
        });
        let path = cx.new(|cx| TextField::new(&default_path.to_string_lossy(), cx).mono());
        let mut subs = Vec::new();
        for f in [&passphrase, &confirm, &path] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.export(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {}
            }));
        }
        ExportDialog {
            data,
            workspace,
            selection,
            title: format!("Export \u{201c}{name}\u{201d}").into(),
            passphrase,
            confirm,
            path,
            message: None,
            _subs: subs,
        }
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let pass = self.passphrase.read(cx).text().to_string();
        let again = self.confirm.read(cx).text().to_string();
        let opts = if pass.is_empty() {
            ExportOptions::default()
        } else {
            match check_new_password(&pass, &again) {
                Ok(()) => ExportOptions {
                    include_secrets: true,
                    passphrase: Some(Secret::from(pass)),
                },
                Err(PasswordIssue::TooShort { min }) => {
                    self.message = Some((
                        false,
                        format!("The passphrase needs at least {min} characters."),
                    ));
                    cx.notify();
                    return;
                }
                Err(PasswordIssue::Mismatch) => {
                    self.message = Some((false, "The passphrases do not match.".into()));
                    cx.notify();
                    return;
                }
            }
        };
        let path = PathBuf::from(self.path.read(cx).text().trim());
        let result = match self.data.read(cx).snapshot(self.workspace) {
            None => Err("The workspace is locked.".to_string()),
            Some(snap) => export(snap, &self.selection, &opts)
                .map_err(|e| e.to_string())
                .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string())),
        };
        self.message = Some(match result {
            Ok(()) => (true, format!("Saved to {}", path.display())),
            Err(e) => (false, format!("Could not export: {e}")),
        });
        cx.notify();
    }
}

impl Render for ExportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let done = matches!(self.message, Some((true, _)));
        backdrop().child(
            modal_panel(460.0, &theme)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .p(px(20.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(self.title.clone()),
                        )
                        .child(field("Passphrase", self.passphrase.clone(), &theme))
                        .child(field("Repeat passphrase", self.confirm.clone(), &theme))
                        .child(field("Save to", self.path.clone(), &theme))
                        .child(caption(
                            "With a passphrase, saved passwords and keys are included, encrypted.",
                            &theme,
                        ))
                        .children(self.message.clone().map(|(ok, m)| {
                            if ok {
                                div().text_color(theme.success).child(m)
                            } else {
                                error_text(m, &theme)
                            }
                        })),
                )
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(
                            button(
                                "cancel",
                                if done {
                                    "Close".to_string()
                                } else {
                                    s.get("cancel", false).to_string()
                                },
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        )
                        .when(!done, |d| {
                            d.child(
                                button(
                                    "export",
                                    s.get("export", false).to_string(),
                                    ButtonKind::Primary,
                                    &theme,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.export(cx))),
                            )
                        }),
                ),
        )
    }
}

// ----- connection prompts -----

/// A question a connection asks the user. The reply channel is answered
/// once; dropping it unanswered means "cancel".
pub enum PromptRequest {
    Credentials {
        host: String,
        username: Option<String>,
        reply: oneshot::Sender<Option<(String, Secret)>>,
    },
    KeyboardInteractive {
        host: String,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
        reply: oneshot::Sender<Option<Vec<Secret>>>,
    },
    HostKey {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        reply: oneshot::Sender<bool>,
    },
}

enum PromptKind {
    Credentials {
        host: String,
        reply: Option<oneshot::Sender<Option<(String, Secret)>>>,
    },
    Keyboard {
        host: String,
        name: String,
        instructions: String,
        labels: Vec<String>,
        reply: Option<oneshot::Sender<Option<Vec<Secret>>>>,
    },
    HostKey {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        reply: Option<oneshot::Sender<bool>>,
    },
}

/// Shows one [`PromptRequest`] and answers it.
pub struct PromptDialog {
    kind: PromptKind,
    fields: Vec<Entity<TextField>>,
    focus: FocusHandle,
    /// When the dialog appeared; Trust is ignored for [`TRUST_DELAY`].
    shown_at: Instant,
    _subs: Vec<Subscription>,
    _arm: Task<()>,
}

impl EventEmitter<Dismissed> for PromptDialog {}

impl Focusable for PromptDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields
            .first()
            .map_or_else(|| self.focus.clone(), |f| f.focus_handle(cx))
    }
}

impl PromptDialog {
    pub fn new(req: PromptRequest, cx: &mut Context<Self>) -> Self {
        let mut fields = Vec::new();
        let kind = match req {
            PromptRequest::Credentials {
                host,
                username,
                reply,
            } => {
                let user = username.unwrap_or_default();
                fields.push(cx.new(|cx| TextField::new(&user, cx).placeholder("Username")));
                fields.push(cx.new(|cx| TextField::new("", cx).masked().placeholder("Password")));
                PromptKind::Credentials {
                    host,
                    reply: Some(reply),
                }
            }
            PromptRequest::KeyboardInteractive {
                host,
                name,
                instructions,
                prompts,
                reply,
            } => {
                let mut labels = Vec::new();
                for (label, echo) in prompts {
                    fields.push(cx.new(|cx| {
                        let f = TextField::new("", cx);
                        if echo { f } else { f.masked() }
                    }));
                    labels.push(label);
                }
                PromptKind::Keyboard {
                    host,
                    name,
                    instructions,
                    labels,
                    reply: Some(reply),
                }
            }
            PromptRequest::HostKey {
                host,
                port,
                algorithm,
                fingerprint,
                reply,
            } => PromptKind::HostKey {
                host,
                port,
                algorithm,
                fingerprint,
                reply: Some(reply),
            },
        };
        let subs = fields
            .iter()
            .map(|f| {
                cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                    TextFieldEvent::Submit => this.accept(cx),
                    TextFieldEvent::Cancel => this.cancel(cx),
                    TextFieldEvent::Changed => {}
                })
            })
            .collect();
        // Redraw once Trust becomes active.
        let arm = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TRUST_DELAY).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        });
        PromptDialog {
            kind,
            fields,
            focus: cx.focus_handle(),
            shown_at: Instant::now(),
            _subs: subs,
            _arm: arm,
        }
    }

    fn is_host_key(&self) -> bool {
        matches!(self.kind, PromptKind::HostKey { .. })
    }

    fn text(&self, i: usize, cx: &App) -> String {
        self.fields
            .get(i)
            .map(|f| f.read(cx).text().to_string())
            .unwrap_or_default()
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        // The dialog may pop up while the user is typing elsewhere: a
        // click or key right after it appears must not trust a key.
        if self.is_host_key() && !trust_allowed(self.shown_at.elapsed()) {
            return;
        }
        let answers: Vec<String> = (0..self.fields.len()).map(|i| self.text(i, cx)).collect();
        match &mut self.kind {
            PromptKind::Credentials { reply, .. } => {
                if answers[0].trim().is_empty() {
                    return;
                }
                if let Some(r) = reply.take() {
                    let _ = r.send(Some((
                        answers[0].trim().to_string(),
                        Secret::from(answers[1].clone()),
                    )));
                }
            }
            PromptKind::Keyboard { reply, .. } => {
                if let Some(r) = reply.take() {
                    let _ = r.send(Some(answers.into_iter().map(Secret::from).collect()));
                }
            }
            PromptKind::HostKey { reply, .. } => {
                if let Some(r) = reply.take() {
                    let _ = r.send(true);
                }
            }
        }
        cx.emit(Dismissed);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        match &mut self.kind {
            PromptKind::Credentials { reply, .. } => {
                if let Some(r) = reply.take() {
                    let _ = r.send(None);
                }
            }
            PromptKind::Keyboard { reply, .. } => {
                if let Some(r) = reply.take() {
                    let _ = r.send(None);
                }
            }
            PromptKind::HostKey { reply, .. } => {
                if let Some(r) = reply.take() {
                    let _ = r.send(false);
                }
            }
        }
        cx.emit(Dismissed);
    }
}

fn mono_row(label: &str, value: String, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .gap(px(10.0))
        .child(
            div()
                .w(px(80.0))
                .flex_shrink_0()
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
        .child(
            div()
                .min_w_0()
                .font_family(theme.mono_font.clone())
                .text_size(px(12.5))
                .child(value),
        )
}

impl Render for PromptDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let title_el = |t: String| {
            div()
                .text_size(px(16.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(t)
        };
        let mut body = div().flex().flex_col().gap(px(12.0)).p(px(20.0));
        let accept_label: String;
        match &self.kind {
            PromptKind::Credentials { host, .. } => {
                body = body
                    .child(title_el(format!("Sign in to {host}")))
                    .child(field("Username", self.fields[0].clone(), &theme))
                    .child(field("Password", self.fields[1].clone(), &theme));
                accept_label = s.get("connect", false).to_string();
            }
            PromptKind::Keyboard {
                host,
                name,
                instructions,
                labels,
                ..
            } => {
                let title = if name.trim().is_empty() {
                    format!("{host} asks")
                } else {
                    name.clone()
                };
                body = body.child(title_el(title));
                if !instructions.trim().is_empty() {
                    body = body.child(
                        div()
                            .text_color(theme.text_muted)
                            .child(instructions.clone()),
                    );
                }
                for (label, f) in labels.iter().zip(&self.fields) {
                    body = body.child(field(label.trim().to_string(), f.clone(), &theme));
                }
                accept_label = "Send".into();
            }
            PromptKind::HostKey {
                host,
                port,
                algorithm,
                fingerprint,
                ..
            } => {
                body = body
                    .child(title_el("Unknown host key".into()))
                    .child(div().text_color(theme.text_muted).child(
                        "OpnTerm has not connected to this host before. Check the fingerprint \
                         with the host's owner before trusting it.",
                    ))
                    .child(mono_row("Host", format!("{host}:{port}"), &theme))
                    .child(mono_row("Algorithm", algorithm.clone(), &theme))
                    .child(mono_row("Fingerprint", fingerprint.clone(), &theme));
                accept_label = "Trust".into();
            }
        }
        backdrop().child(
            modal_panel(440.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    let k = &e.keystroke;
                    if this.is_host_key() {
                        // Enter and Space never trust; ⌘↩ does, after the delay.
                        match host_key_keypress(
                            &k.key,
                            k.modifiers.secondary(),
                            this.shown_at.elapsed(),
                        ) {
                            Some(HostKeyAnswer::Trust) => this.accept(cx),
                            Some(HostKeyAnswer::Cancel) => this.cancel(cx),
                            None => {}
                        }
                        cx.stop_propagation();
                    } else if this.fields.is_empty() {
                        match k.key.as_str() {
                            "escape" => this.cancel(cx),
                            "enter" => this.accept(cx),
                            _ => {}
                        }
                    }
                }))
                .child(body)
                .child({
                    // For a host key, Cancel is the primary (safe) action and
                    // Trust needs a deliberate click once it is armed.
                    let host_key = self.is_host_key();
                    let armed = !host_key || trust_allowed(self.shown_at.elapsed());
                    let (cancel_kind, ok_kind) = if host_key {
                        (ButtonKind::Primary, ButtonKind::Secondary)
                    } else {
                        (ButtonKind::Secondary, ButtonKind::Primary)
                    };
                    let ok = button("prompt-ok", accept_label, ok_kind, &theme);
                    let ok = if armed {
                        ok.on_click(cx.listener(|this, _, _, cx| this.accept(cx)))
                    } else {
                        disabled(ok)
                    };
                    modal_footer(&theme)
                        .when(host_key, |d| {
                            d.child(caption(
                                if cfg!(target_os = "macos") {
                                    "\u{2318}\u{21a9} to trust"
                                } else {
                                    "Ctrl+Enter to trust"
                                },
                                &theme,
                            ))
                        })
                        .child(div().flex_1())
                        .child(
                            button(
                                "prompt-cancel",
                                s.get("cancel", false).to_string(),
                                cancel_kind,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                        )
                        .child(ok)
                }),
        )
    }
}
