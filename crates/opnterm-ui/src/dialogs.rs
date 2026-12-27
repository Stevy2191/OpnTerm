// SPDX-License-Identifier: GPL-3.0-or-later
//! Small modal dialogs: name entry (new folder, rename), confirmation
//! (delete), export, and the connection prompts (credentials,
//! keyboard-interactive, unknown host key).

use std::time::Instant;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, prelude::*, px,
};
use opnterm_core::ids::HostId;
use opnterm_core::save_login::{SaveFor, SaveOffer, TypedLogin};
use opnterm_core::secret::Secret;
use opnterm_core::winrm_text;
use opnterm_state::{
    HostKeyAnswer, TRUST_DELAY, host_key_keypress, host_key_prompt_text, trust_allowed,
};
use tokio::sync::oneshot;

use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, disabled, error_text, field, modal_footer, modal_panel,
    segment, segments,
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
    /// The action is not destructive: a normal button, not a red one.
    safe: bool,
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
            safe: false,
        }
    }

    /// Shows the action as a normal (not destructive) button.
    pub fn safe(mut self) -> Self {
        self.safe = true;
        self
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
                            button(
                                "confirm",
                                self.action.clone(),
                                if self.safe {
                                    ButtonKind::Primary
                                } else {
                                    ButtonKind::Danger
                                },
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                        ),
                ),
        )
    }
}

type Act = Box<dyn FnOnce(&mut App)>;

/// One answer in a [`ChoiceDialog`].
pub struct Choice {
    label: SharedString,
    kind: ButtonKind,
    act: Act,
}

impl Choice {
    pub fn new(
        label: impl Into<SharedString>,
        kind: ButtonKind,
        act: impl FnOnce(&mut App) + 'static,
    ) -> Choice {
        Choice {
            label: label.into(),
            kind,
            act: Box::new(act),
        }
    }
}

/// A question with more answers than one, and Cancel. Enter gives the last
/// answer when it is the primary one.
pub struct ChoiceDialog {
    title: SharedString,
    body: SharedString,
    /// Left of Cancel.
    first: Option<Choice>,
    rest: Vec<Choice>,
    on_cancel: Option<Act>,
    focus: FocusHandle,
    width: f32,
}

impl EventEmitter<Dismissed> for ChoiceDialog {}

impl Focusable for ChoiceDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ChoiceDialog {
    pub fn new(
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        rest: Vec<Choice>,
        cx: &mut Context<Self>,
    ) -> Self {
        ChoiceDialog {
            title: title.into(),
            body: body.into(),
            first: None,
            rest,
            on_cancel: None,
            focus: cx.focus_handle(),
            width: 430.0,
        }
    }

    /// Room for answers with long names.
    pub fn wide(mut self) -> Self {
        self.width = 580.0;
        self
    }

    /// An answer left of Cancel ("Don't save").
    pub fn first(mut self, c: Choice) -> Self {
        self.first = Some(c);
        self
    }

    pub fn on_cancel(mut self, f: impl FnOnce(&mut App) + 'static) -> Self {
        self.on_cancel = Some(Box::new(f));
        self
    }

    /// Closes, then answers: the answer may show another question.
    fn answer(&mut self, act: Option<Act>, cx: &mut Context<Self>) {
        cx.emit(Dismissed);
        if let Some(act) = act {
            cx.defer(act);
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        let act = self.on_cancel.take();
        self.answer(act, cx);
    }

    fn pick(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.rest.len() {
            let c = self.rest.remove(i);
            self.answer(Some(c.act), cx);
        }
    }
}

impl Render for ChoiceDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let cancel = theme.strings.get("cancel", false).to_string();
        let first = self
            .first
            .as_ref()
            .map(|c| button("choice-first", c.label.clone(), c.kind, &theme));
        let rest: Vec<_> = self
            .rest
            .iter()
            .enumerate()
            .map(|(i, c)| {
                button(("choice", i), c.label.clone(), c.kind, &theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(i, cx)))
            })
            .collect();
        backdrop().child(
            modal_panel(self.width, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    match e.keystroke.key.as_str() {
                        "escape" => this.cancel(cx),
                        "enter"
                            if this
                                .rest
                                .last()
                                .is_some_and(|c| c.kind == ButtonKind::Primary) =>
                        {
                            this.pick(this.rest.len() - 1, cx)
                        }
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
                        .child(div().text_color(theme.text_muted).child(self.body.clone())),
                )
                .child(
                    modal_footer(&theme)
                        .children(first.map(|b| {
                            b.on_click(cx.listener(|this, _, _, cx| {
                                if let Some(c) = this.first.take() {
                                    this.answer(Some(c.act), cx);
                                }
                            }))
                        }))
                        .child(div().flex_1())
                        .child(
                            button("cancel", cancel, ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                        )
                        .children(rest),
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
        /// The host the login could be saved on, if any.
        save_on: Option<HostId>,
        username: Option<String>,
        reply: oneshot::Sender<Option<(String, Secret, SaveFor)>>,
    },
    /// No question: a login typed above worked, and is to be saved.
    SaveLogin(TypedLogin),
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
        /// Key types already trusted for this host; not empty means the
        /// server switched key type, shown as a warning.
        other_key_types: Vec<String>,
        reply: oneshot::Sender<bool>,
    },
    /// Run a host's proxy command (not approved on this computer yet)?
    ProxyCommand {
        host: String,
        command: String,
        reply: oneshot::Sender<bool>,
    },
    /// Start forwards that open this computer's network to others (not
    /// approved on this computer yet)? One line per forward.
    Forwards {
        host: String,
        forwards: Vec<String>,
        reply: oneshot::Sender<bool>,
    },
}

enum PromptKind {
    Credentials {
        host: String,
        offer: Option<SaveOffer>,
        save: SaveFor,
        reply: Option<oneshot::Sender<Option<(String, Secret, SaveFor)>>>,
    },
    Nothing,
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
        other_key_types: Vec<String>,
        reply: Option<oneshot::Sender<bool>>,
    },
    ProxyCommand {
        host: String,
        command: String,
        reply: Option<oneshot::Sender<bool>>,
    },
    Forwards {
        host: String,
        forwards: Vec<String>,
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
    /// `offer`: where the login asked for can be saved.
    pub fn new(req: PromptRequest, offer: Option<SaveOffer>, cx: &mut Context<Self>) -> Self {
        let mut fields = Vec::new();
        let kind = match req {
            PromptRequest::SaveLogin(_) => PromptKind::Nothing,
            PromptRequest::Credentials {
                host,
                save_on: _,
                username,
                reply,
            } => {
                let user = username.unwrap_or_default();
                fields.push(cx.new(|cx| TextField::new(&user, cx).placeholder("Username")));
                fields.push(cx.new(|cx| TextField::new("", cx).masked().placeholder("Password")));
                PromptKind::Credentials {
                    host,
                    save: offer.as_ref().map_or(SaveFor::Nothing, |o| o.start),
                    offer,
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
                other_key_types,
                reply,
            } => PromptKind::HostKey {
                host,
                port,
                algorithm,
                fingerprint,
                other_key_types,
                reply: Some(reply),
            },
            PromptRequest::ProxyCommand {
                host,
                command,
                reply,
            } => PromptKind::ProxyCommand {
                host,
                command,
                reply: Some(reply),
            },
            PromptRequest::Forwards {
                host,
                forwards,
                reply,
            } => PromptKind::Forwards {
                host,
                forwards,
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

    /// A host key, a proxy command or open forwards: Cancel is the safe
    /// default and the yes answer needs a deliberate, delayed click or ⌘↩.
    fn is_host_key(&self) -> bool {
        matches!(
            self.kind,
            PromptKind::HostKey { .. }
                | PromptKind::ProxyCommand { .. }
                | PromptKind::Forwards { .. }
        )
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
            PromptKind::Nothing => {}
            PromptKind::Credentials { reply, save, .. } => {
                if answers[0].trim().is_empty() {
                    return;
                }
                if let Some(r) = reply.take() {
                    let _ = r.send(Some((
                        answers[0].trim().to_string(),
                        Secret::from(answers[1].clone()),
                        *save,
                    )));
                }
            }
            PromptKind::Keyboard { reply, .. } => {
                if let Some(r) = reply.take() {
                    let _ = r.send(Some(answers.into_iter().map(Secret::from).collect()));
                }
            }
            PromptKind::HostKey { reply, .. }
            | PromptKind::ProxyCommand { reply, .. }
            | PromptKind::Forwards { reply, .. } => {
                if let Some(r) = reply.take() {
                    let _ = r.send(true);
                }
            }
        }
        cx.emit(Dismissed);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        match &mut self.kind {
            PromptKind::Nothing => {}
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
            PromptKind::HostKey { reply, .. }
            | PromptKind::ProxyCommand { reply, .. }
            | PromptKind::Forwards { reply, .. } => {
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
            PromptKind::Nothing => accept_label = String::new(),
            PromptKind::Credentials {
                host, offer, save, ..
            } => {
                body = body
                    .child(title_el(format!("Sign in to {host}")))
                    .child(field("Username", self.fields[0].clone(), &theme))
                    .child(field("Password", self.fields[1].clone(), &theme));
                if let Some(o) = offer {
                    let mut row = segments(&theme);
                    for (i, (to, label)) in o.choices().into_iter().enumerate() {
                        row = row.child(
                            segment(("save-login", i), label, *save == to, true, &theme).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let PromptKind::Credentials { save, .. } = &mut this.kind {
                                        *save = to;
                                        cx.notify();
                                    }
                                }),
                            ),
                        );
                    }
                    body = body.child(field("Save this login for", row, &theme));
                }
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
                other_key_types,
                ..
            } if winrm_text::is_certificate(algorithm) => {
                let address = format!("{host}:{port}");
                let (title, lines) = winrm_text::certificate_text(host, &address, fingerprint);
                let last = lines.len().saturating_sub(1);
                body = body.child(title_el(title));
                if !other_key_types.is_empty() {
                    // Never silent about something else trusted there.
                    body = body.child(mono_row("Trusted type", other_key_types.join(", "), &theme));
                }
                for (i, line) in lines.into_iter().enumerate() {
                    body = body.child(if i == last {
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.5))
                            .child(line)
                    } else {
                        div().child(line)
                    });
                }
                body = body.child(
                    div()
                        .text_color(theme.text_muted)
                        .child(winrm_text::CERTIFICATE_NOTE),
                );
                accept_label = "Trust".into();
            }
            PromptKind::HostKey {
                host,
                port,
                algorithm,
                fingerprint,
                other_key_types,
                ..
            } => {
                let text = host_key_prompt_text(other_key_types);
                body = body.child(title_el(text.title.into()));
                body = match text.warning {
                    Some(w) => body.child(
                        div()
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.danger_bg)
                            .text_color(theme.danger)
                            .child(w),
                    ),
                    None => body.child(div().text_color(theme.text_muted).child(text.note)),
                };
                body = body.child(mono_row("Host", format!("{host}:{port}"), &theme));
                if !other_key_types.is_empty() {
                    body = body.child(mono_row("Trusted type", other_key_types.join(", "), &theme));
                }
                body = body
                    .child(mono_row("Algorithm", algorithm.clone(), &theme))
                    .child(mono_row("Fingerprint", fingerprint.clone(), &theme));
                accept_label = "Trust".into();
            }
            PromptKind::ProxyCommand { host, command, .. } => {
                body = body
                    .child(title_el(format!("Run a command to reach {host}?")))
                    .child(div().text_color(theme.text_muted).child(
                        "This host connects through a command that runs on this computer, \
                         with your permissions. Run it only if you know what it does: a host \
                         from a file or another device could have any command here. OpnTerm \
                         remembers your answer on this computer and asks again if the \
                         command changes.",
                    ))
                    .child(
                        div()
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.bg_panel)
                            .border_1()
                            .border_color(theme.border)
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.5))
                            .child(command.clone()),
                    );
                accept_label = "Run".into();
            }
            PromptKind::Forwards { host, forwards, .. } => {
                body = body
                    .child(title_el(format!("Start forwards for {host}?")))
                    .child(div().text_color(theme.text_muted).child(
                        "These forwards open a way into the networks this computer can \
                         reach: from the server (remote forwards) or from other computers \
                         (forwards that allow them). Start them only if you set them up or \
                         trust where this host came from. OpnTerm remembers your answer for \
                         this host on this computer and asks again if a forward changes. \
                         Its other forwards start either way.",
                    ));
                let mut list = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_panel)
                    .border_1()
                    .border_color(theme.border)
                    .font_family(theme.mono_font.clone())
                    .text_size(px(12.5));
                for f in forwards {
                    list = list.child(f.clone());
                }
                body = body.child(list);
                accept_label = "Start".into();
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
                            k.modifiers.secondary(cx),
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
                                match (&self.kind, cfg!(target_os = "macos")) {
                                    (PromptKind::ProxyCommand { .. }, true) => {
                                        "\u{2318}\u{21a9} to run"
                                    }
                                    (PromptKind::ProxyCommand { .. }, false) => "Ctrl+Enter to run",
                                    (PromptKind::Forwards { .. }, true) => {
                                        "\u{2318}\u{21a9} to start"
                                    }
                                    (PromptKind::Forwards { .. }, false) => "Ctrl+Enter to start",
                                    (_, true) => "\u{2318}\u{21a9} to trust",
                                    (_, false) => "Ctrl+Enter to trust",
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

// ----- changed host key -----

type Replace = Box<dyn Fn(&mut App) -> Result<(), String>>;

/// The host key differs from the saved one: a red warning with both
/// fingerprints. "Replace saved key" needs a second confirmation; keys
/// never confirm anything here (Escape closes).
pub struct HostKeyChangedDialog {
    host: String,
    port: u16,
    expected: String,
    got: String,
    on_replace: Replace,
    confirming: bool,
    error: Option<String>,
    focus: FocusHandle,
    /// It is a PowerShell host's certificate, not an SSH key.
    certificate: bool,
}

impl EventEmitter<Dismissed> for HostKeyChangedDialog {}

impl Focusable for HostKeyChangedDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl HostKeyChangedDialog {
    pub fn new(
        host: String,
        port: u16,
        expected: String,
        got: String,
        on_replace: impl Fn(&mut App) -> Result<(), String> + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        HostKeyChangedDialog {
            host,
            port,
            expected,
            got,
            on_replace: Box::new(on_replace),
            confirming: false,
            error: None,
            focus: cx.focus_handle(),
            certificate: false,
        }
    }

    /// The words for a certificate.
    pub fn certificate(mut self, yes: bool) -> Self {
        self.certificate = yes;
        self
    }

    fn replace(&mut self, cx: &mut Context<Self>) {
        match (self.on_replace)(cx) {
            Ok(()) => cx.emit(Dismissed),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
}

impl Render for HostKeyChangedDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let (title, text) = if self.certificate {
            winrm_text::certificate_changed_text()
        } else {
            (
                "Warning: the host key has changed",
                "The server sent a different key than the one you trusted before. \
                 Someone may be intercepting the connection, or the device was \
                 reinstalled. OpnTerm did not connect.",
            )
        };
        let (thing, keep, replace) = if self.certificate {
            (
                "certificate",
                "Keep saved certificate",
                "Replace saved certificate\u{2026}",
            )
        } else {
            ("key", "Keep saved key", "Replace saved key\u{2026}")
        };
        let shown = |f: &String| {
            if self.certificate {
                winrm_text::grouped(f)
            } else {
                f.clone()
            }
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(20.0))
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.danger)
                    .child(title),
            )
            .child(
                div()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.danger_bg)
                    .text_color(theme.danger)
                    .child(text),
            )
            .child(mono_row(
                "Host",
                format!("{}:{}", self.host, self.port),
                &theme,
            ))
            .child(mono_row(
                &format!("Saved {thing}"),
                shown(&self.expected),
                &theme,
            ))
            .child(mono_row(&format!("New {thing}"), shown(&self.got), &theme));
        if self.confirming {
            body = body.child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(format!(
                "Replace the saved {thing} only if you know why it changed. OpnTerm will \
                 trust the new {thing} from now on and connect.",
            )));
        }
        body = body.children(self.error.clone().map(|e| error_text(e, &theme)));
        let footer = if self.confirming {
            modal_footer(&theme)
                .child(div().flex_1())
                .child(
                    button("hk-keep", keep, ButtonKind::Primary, &theme)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                )
                .child(
                    button(
                        "hk-replace-confirm",
                        "Replace and connect",
                        ButtonKind::Danger,
                        &theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.replace(cx))),
                )
        } else {
            modal_footer(&theme)
                .child(
                    button("hk-replace", replace, ButtonKind::Ghost, &theme)
                        .text_color(theme.danger)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirming = true;
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .child(
                    button(
                        "hk-cancel",
                        s.get("cancel", false).to_string(),
                        ButtonKind::Primary,
                        &theme,
                    )
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                )
        };
        backdrop().child(
            modal_panel(480.0, &theme)
                .border_color(theme.danger)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.emit(Dismissed);
                    }
                    cx.stop_propagation();
                }))
                .child(body)
                .child(footer),
        )
    }
}
