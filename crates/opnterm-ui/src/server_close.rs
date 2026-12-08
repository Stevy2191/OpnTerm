// SPDX-License-Identifier: GPL-3.0-or-later
//! Closing a tab that runs on the server (#116): the question asked when
//! Settings > Terminal > "When I close a server tab" is Ask each time, and
//! the short note shown at the bottom of the window ([`Toast`]), with an
//! action such as "End it" or "Undo".

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, Global, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    Window, div, prelude::FluentBuilder, px,
};

use crate::dialogs::Dismissed;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, backdrop, button, checkbox, modal_footer, modal_panel};

type Choose = Box<dyn Fn(bool, bool, &mut App)>;

/// A tab's menu chose how to close it: `(tab, end its session)`, taken by
/// the app on [`crate::CloseTabChoosing`].
#[derive(Default)]
pub struct CloseChoice(Option<(opnterm_state::TabId, bool)>);

impl Global for CloseChoice {}

impl CloseChoice {
    pub fn set(tab: opnterm_state::TabId, end: bool, cx: &mut App) {
        cx.default_global::<CloseChoice>().0 = Some((tab, end));
    }

    pub fn take(cx: &mut App) -> Option<(opnterm_state::TabId, bool)> {
        cx.default_global::<CloseChoice>().0.take()
    }
}

/// "End the session of … on the server?" with Keep running / End session
/// and "Don't ask again".
pub struct ServerCloseDialog {
    title: SharedString,
    body: SharedString,
    keep_label: SharedString,
    end_label: SharedString,
    remember: bool,
    /// Offer "Don't ask again".
    offer_remember: bool,
    /// The second button is a normal one, not a red one.
    safe: bool,
    /// `(end, remember)`.
    on_choice: Choose,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for ServerCloseDialog {}

impl Focusable for ServerCloseDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ServerCloseDialog {
    /// `on_choice(end, remember)`: `end` ends the session; `remember`
    /// ("Don't ask again") makes that the setting.
    pub fn new(
        host: &str,
        on_choice: impl Fn(bool, bool, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let (title, body) = opnterm_sync::server_tabs::ask_text(host);
        ServerCloseDialog {
            title: title.into(),
            body: body.into(),
            keep_label: "Keep running".into(),
            end_label: "End session".into(),
            remember: false,
            offer_remember: true,
            safe: false,
            on_choice: Box::new(on_choice),
            focus: cx.focus_handle(),
        }
    }

    /// Other words: the question asked when quitting.
    pub fn with_text(
        mut self,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        keep: impl Into<SharedString>,
        end: impl Into<SharedString>,
    ) -> Self {
        self.title = title.into();
        self.body = body.into();
        self.keep_label = keep.into();
        self.end_label = end.into();
        self
    }

    /// No "Don't ask again", and the second button is a normal one: the
    /// offer to attach to a detached session (`on_choice(attach, _)`).
    pub fn plain(mut self) -> Self {
        self.offer_remember = false;
        self.safe = true;
        self
    }

    fn choose(&mut self, end: bool, cx: &mut Context<Self>) {
        (self.on_choice)(end, self.remember, cx);
        cx.emit(Dismissed);
    }
}

impl Render for ServerCloseDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        backdrop().child(
            modal_panel(420.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    match e.keystroke.key.as_str() {
                        // Escape keeps it running: nothing is lost.
                        "escape" => this.choose(false, cx),
                        "enter" => this.choose(true, cx),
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
                        .when(self.offer_remember, |d| {
                            d.child(
                                checkbox(
                                    "server-close-remember",
                                    self.remember,
                                    true,
                                    div().child("Don\u{2019}t ask again"),
                                    &theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.remember = !this.remember;
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                )
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(
                            button(
                                "server-close-keep",
                                self.keep_label.clone(),
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.choose(false, cx))),
                        )
                        .child(
                            button(
                                "server-close-end",
                                self.end_label.clone(),
                                if self.safe {
                                    ButtonKind::Primary
                                } else {
                                    ButtonKind::Danger
                                },
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.choose(true, cx))),
                        ),
                ),
        )
    }
}

/// A tab for a host that runs on the server, refused at the session limit
/// (#116): what its banner lists, to end a session and connect.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LimitPanel {
    /// "You have 5 of 5 sessions running on the server".
    pub title: String,
    /// "End one to open … there, or connect from this device instead."
    pub body: String,
    pub rows: Vec<LimitRow>,
    /// Ending sessions: the buttons wait.
    pub busy: bool,
}

/// A session in [`LimitPanel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitRow {
    pub id: uuid::Uuid,
    pub host: String,
    /// "Detached", "1 device attached".
    pub state: String,
    pub detached: bool,
    /// "Started 14:02".
    pub started: String,
}

impl LimitPanel {
    /// The panel for the account's sessions (`list`), naming hosts with
    /// `name_of` and the tab's host `host`.
    pub fn new(
        list: &opnterm_proto::server_sessions::RunningList,
        host: &str,
        name_of: impl Fn(uuid::Uuid) -> Option<String>,
    ) -> Self {
        use opnterm_sync::server_tabs::{limit_body, limit_title, viewers_text};
        let mut rows: Vec<LimitRow> = list
            .sessions
            .iter()
            .map(|r| LimitRow {
                id: r.id,
                host: name_of(r.host).unwrap_or_else(|| r.address.clone()),
                state: viewers_text(r.viewers),
                detached: r.viewers == 0,
                started: format!("Started {}", opnterm_state::clock(r.started * 1000)),
            })
            .collect();
        rows.sort_by(|a, b| (!a.detached, &a.host).cmp(&(!b.detached, &b.host)));
        LimitPanel {
            title: limit_title(list),
            body: limit_body(host),
            rows,
            busy: false,
        }
    }

    /// The sessions nobody is attached to.
    pub fn detached(&self) -> Vec<uuid::Uuid> {
        self.rows
            .iter()
            .filter(|r| r.detached)
            .map(|r| r.id)
            .collect()
    }
}

/// The window's [`Toast`], so any view can show a note.
pub struct ToastSlot(pub gpui::Entity<Toast>);

impl Global for ToastSlot {}

/// Shows a note in the window's [`Toast`] (nothing when there is none).
pub fn toast(text: impl Into<SharedString>, action: Option<(&str, Action)>, cx: &mut App) {
    let Some(t) = cx.try_global::<ToastSlot>().map(|s| s.0.clone()) else {
        return;
    };
    let text = text.into();
    t.update(cx, |t, cx| t.show(text, action, cx));
}

/// Sessions ended on the Server page that wait 5 s for Undo (#117), by
/// workspace: quitting ends them at once.
#[derive(Default)]
pub struct PendingEnds(pub std::collections::HashMap<uuid::Uuid, opnterm_core::ids::WorkspaceId>);

impl Global for PendingEnds {}

impl PendingEnds {
    pub fn add(id: uuid::Uuid, ws: opnterm_core::ids::WorkspaceId, cx: &mut App) {
        cx.default_global::<PendingEnds>().0.insert(id, ws);
    }

    /// Takes `id` out; whether it was waiting.
    pub fn take(id: uuid::Uuid, cx: &mut App) -> bool {
        cx.default_global::<PendingEnds>().0.remove(&id).is_some()
    }

    pub fn contains(id: uuid::Uuid, cx: &App) -> bool {
        cx.try_global::<PendingEnds>()
            .is_some_and(|p| p.0.contains_key(&id))
    }

    /// Takes them all (quitting).
    pub fn drain(cx: &mut App) -> Vec<(opnterm_core::ids::WorkspaceId, uuid::Uuid)> {
        cx.default_global::<PendingEnds>()
            .0
            .drain()
            .map(|(id, ws)| (ws, id))
            .collect()
    }
}

/// How long a note stays.
const TOAST_FOR: Duration = Duration::from_secs(6);

pub type Action = Rc<dyn Fn(&mut App)>;
/// The text, its action, and when it was shown.
type Shown = (SharedString, Option<(SharedString, Action)>, Instant);

/// A short note at the bottom of the window, with an optional action
/// ("End it", "Undo"). A new one replaces the last.
#[derive(Default)]
pub struct Toast {
    shown: Option<Shown>,
    _timer: Option<Task<()>>,
}

impl Toast {
    pub fn show(
        &mut self,
        text: impl Into<SharedString>,
        action: Option<(&str, Action)>,
        cx: &mut Context<Self>,
    ) {
        self.shown = Some((
            text.into(),
            action.map(|(l, f)| (SharedString::from(l.to_string()), f)),
            Instant::now(),
        ));
        self._timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_FOR).await;
            let _ = this.update(cx, |t, cx| {
                if t.shown.as_ref().is_some_and(|s| s.2.elapsed() >= TOAST_FOR) {
                    t.shown = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.shown = None;
        cx.notify();
    }
}

impl Render for Toast {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let Some((text, action, _)) = self.shown.clone() else {
            return div();
        };
        div()
            .absolute()
            .bottom(px(40.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(9.0))
                    .bg(theme.bg_panel)
                    .border_1()
                    .border_color(theme.border)
                    .shadow_lg()
                    .text_size(px(13.0))
                    .child(text)
                    .children(action.map(|(label, f)| {
                        div()
                            .id("toast-action")
                            .cursor_pointer()
                            .text_color(theme.accent)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(label)
                            .on_click(cx.listener(move |t, _, _, cx| {
                                t.hide(cx);
                                f(cx);
                            }))
                    })),
            )
    }
}
