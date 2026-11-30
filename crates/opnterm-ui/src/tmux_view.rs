// SPDX-License-Identifier: GPL-3.0-or-later
//! The tmux tab of an SSH host: every session, window and pane on the
//! server as a tree, a live preview of the selected pane, and actions
//! (new, rename, split, kill, attach in a terminal tab). Commands run over
//! the tab's own SSH connection through [`RemoteTmux`].

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::*, px,
};
use opnterm_state::{
    TMUX_MISSING_STATUS, TmuxOp, TmuxSession, clean_tmux_name, parse_tmux_list,
    tmux_capture_command, tmux_list_command, tmux_op_command, tmux_session_summary,
};

use crate::dialogs::{ConfirmDialog, NameDialog};
use crate::modal::ModalLayer;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, caption, disabled, error_text};

/// What a command printed and its exit status.
pub type RunDone = Box<dyn FnOnce(Result<(String, Option<u32>), String>, &mut App)>;

/// Runs commands on the host (implemented by the app over SSH).
pub trait RemoteTmux {
    fn run(&self, command: String, cx: &mut App, done: RunDone);
    fn close(&self, cx: &mut App);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TmuxEvent {
    /// Sign in again after a failure.
    Reconnect,
    /// Open a terminal tab attached to this session.
    Attach(String),
}

/// A toolbar action.
type Action = fn(&mut TmuxView, &mut Context<TmuxView>);

/// How often the tree and preview refresh.
const REFRESH: Duration = Duration::from_secs(3);
/// Preview lines kept (the bottom of the pane).
const PREVIEW_LINES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Selected {
    Session(String),
    Window(String),
    Pane(String),
}

enum State {
    Connecting,
    Failed(String),
    NoTmux,
    Ready,
}

pub struct TmuxView {
    host: String,
    modals: Entity<ModalLayer>,
    remote: Option<Rc<dyn RemoteTmux>>,
    state: State,
    sessions: Vec<TmuxSession>,
    collapsed: HashSet<String>,
    selected: Option<Selected>,
    preview: Vec<String>,
    note: Option<(String, bool)>,
    busy: bool,
    _poll: Task<()>,
}

impl EventEmitter<TmuxEvent> for TmuxView {}

impl TmuxView {
    pub fn new(host: String, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                if this.update(cx, |v, cx| v.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        TmuxView {
            host,
            modals,
            remote: None,
            state: State::Connecting,
            sessions: Vec::new(),
            collapsed: HashSet::new(),
            selected: None,
            preview: Vec::new(),
            note: None,
            busy: false,
            _poll: poll,
        }
    }

    /// Signed in: list the sessions.
    pub fn connected(&mut self, remote: Rc<dyn RemoteTmux>, cx: &mut Context<Self>) {
        self.remote = Some(remote);
        self.state = State::Ready;
        self.refresh(cx);
        cx.notify();
    }

    pub fn failed(&mut self, reason: String, cx: &mut Context<Self>) {
        self.remote = None;
        self.state = State::Failed(reason);
        cx.notify();
    }

    /// Closes the connection (the tab is closing).
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.remote.take() {
            r.close(cx);
        }
    }

    fn run(
        &self,
        command: String,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(String, Option<u32>), String>, &mut Context<Self>)
        + 'static,
    ) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        let this = cx.weak_entity();
        remote.run(
            command,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| then(v, r, cx));
            }),
        );
    }

    /// Lists sessions and captures the preview pane.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.remote.is_none() || matches!(self.state, State::Failed(_)) {
            return;
        }
        self.busy = true;
        self.run(tmux_list_command(), cx, |v, r, cx| {
            v.busy = false;
            match r {
                Ok((_, Some(TMUX_MISSING_STATUS))) => v.state = State::NoTmux,
                Ok((text, _)) => {
                    v.state = State::Ready;
                    v.sessions = parse_tmux_list(&text);
                    v.keep_selection();
                    v.capture(cx);
                }
                Err(e) => {
                    v.remote = None;
                    v.state = State::Failed(e);
                }
            }
            cx.notify();
        });
    }

    /// Drops a selection whose item is gone; picks the first session if
    /// nothing is selected.
    fn keep_selection(&mut self) {
        let exists = |sel: &Selected, s: &[TmuxSession]| match sel {
            Selected::Session(id) => s.iter().any(|x| &x.id == id),
            Selected::Window(id) => s.iter().flat_map(|x| &x.windows).any(|w| &w.id == id),
            Selected::Pane(id) => s
                .iter()
                .flat_map(|x| &x.windows)
                .flat_map(|w| &w.panes)
                .any(|p| &p.id == id),
        };
        if self
            .selected
            .as_ref()
            .is_some_and(|s| !exists(s, &self.sessions))
        {
            self.selected = None;
        }
        if self.selected.is_none() {
            self.selected = self
                .sessions
                .first()
                .map(|s| Selected::Session(s.id.clone()));
        }
    }

    /// The session, window and pane the selection points at (for a session
    /// or window: its active window and pane).
    fn target(&self) -> Option<(&TmuxSession, String, String)> {
        let sel = self.selected.as_ref()?;
        for s in &self.sessions {
            for w in &s.windows {
                for p in &w.panes {
                    let hit = match sel {
                        Selected::Session(id) => {
                            id == &s.id && w.active && (p.active || w.panes.len() == 1)
                        }
                        Selected::Window(id) => id == &w.id && (p.active || w.panes.len() == 1),
                        Selected::Pane(id) => id == &p.id,
                    };
                    if hit {
                        return Some((s, w.id.clone(), p.id.clone()));
                    }
                }
            }
            if matches!(sel, Selected::Session(id) if id == &s.id) {
                let w = s.windows.first()?;
                let p = w.panes.first()?;
                return Some((s, w.id.clone(), p.id.clone()));
            }
        }
        None
    }

    fn capture(&mut self, cx: &mut Context<Self>) {
        let Some((_, _, pane)) = self.target() else {
            self.preview.clear();
            return;
        };
        self.run(tmux_capture_command(&pane), cx, |v, r, cx| {
            if let Ok((text, _)) = r {
                let lines: Vec<String> = text.lines().map(str::to_string).collect();
                // Drop the empty rows below the last output.
                let end = lines
                    .iter()
                    .rposition(|l| !l.trim().is_empty())
                    .map_or(0, |i| i + 1);
                let start = end.saturating_sub(PREVIEW_LINES);
                v.preview = lines[start..end].to_vec();
                cx.notify();
            }
        });
    }

    fn select(&mut self, sel: Selected, cx: &mut Context<Self>) {
        self.selected = Some(sel);
        self.capture(cx);
        cx.notify();
    }

    /// Runs an operation, then refreshes.
    fn op(&mut self, op: TmuxOp, done_note: Option<String>, cx: &mut Context<Self>) {
        self.run(tmux_op_command(&op), cx, move |v, r, cx| {
            v.note = match r {
                Ok((_, Some(0))) | Ok((_, None)) => done_note.map(|n| (n, false)),
                Ok((_, Some(code))) => {
                    Some((format!("tmux could not do that (exit {code})."), true))
                }
                Err(e) => Some((e, true)),
            };
            v.refresh(cx);
            cx.notify();
        });
    }

    fn ask_name(
        &mut self,
        title: &str,
        action: &str,
        initial: &str,
        make: impl Fn(String) -> TmuxOp + 'static,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            NameDialog::new(
                title.to_string(),
                action.to_string(),
                initial,
                move |name, cx| {
                    let Some(name) = clean_tmux_name(&name) else {
                        return Err("Enter a name.".into());
                    };
                    let op = make(name);
                    this.update(cx, |v, cx| v.op(op, None, cx))
                        .map_err(|_| "The tab is closed.".to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn new_session(&mut self, cx: &mut Context<Self>) {
        self.ask_name("New tmux session", "Create", "", TmuxOp::NewSession, cx);
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.selected.clone() else {
            return;
        };
        match sel {
            Selected::Session(id) => {
                let current = self
                    .sessions
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                self.ask_name(
                    "Rename session",
                    "Rename",
                    &current,
                    move |name| TmuxOp::RenameSession {
                        id: id.clone(),
                        name,
                    },
                    cx,
                );
            }
            Selected::Window(id) => {
                let current = self
                    .sessions
                    .iter()
                    .flat_map(|s| &s.windows)
                    .find(|w| w.id == id)
                    .map(|w| w.name.clone())
                    .unwrap_or_default();
                self.ask_name(
                    "Rename window",
                    "Rename",
                    &current,
                    move |name| TmuxOp::RenameWindow {
                        id: id.clone(),
                        name,
                    },
                    cx,
                );
            }
            Selected::Pane(_) => {}
        }
    }

    fn kill(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.selected.clone() else {
            return;
        };
        let (what, op) = match &sel {
            Selected::Session(id) => {
                let name = self
                    .sessions
                    .iter()
                    .find(|s| &s.id == id)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                (
                    format!("the session \u{201c}{name}\u{201d}"),
                    TmuxOp::KillSession(id.clone()),
                )
            }
            Selected::Window(id) => ("this window".to_string(), TmuxOp::KillWindow(id.clone())),
            Selected::Pane(id) => ("this pane".to_string(), TmuxOp::KillPane(id.clone())),
        };
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Kill {what}?"),
                "Every program running in it is stopped. This cannot be undone.",
                "Kill",
                move |cx| {
                    let op = op.clone();
                    this.update(cx, |v, cx| v.op(op, None, cx))
                        .map_err(|_| "The tab is closed.".to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn split(&mut self, right: bool, cx: &mut Context<Self>) {
        if let Some((_, _, pane)) = self.target() {
            self.op(TmuxOp::Split { pane, right }, None, cx);
        }
    }

    fn new_window(&mut self, cx: &mut Context<Self>) {
        if let Some((s, _, _)) = self.target() {
            let id = s.id.clone();
            self.op(TmuxOp::NewWindow(id), None, cx);
        }
    }

    /// Opens a terminal attached to the session, showing the selected
    /// window and pane.
    fn attach(&mut self, cx: &mut Context<Self>) {
        let Some((s, window, pane)) = self.target() else {
            return;
        };
        let name = s.name.clone();
        let select = !matches!(self.selected, Some(Selected::Session(_)));
        if select {
            self.run(
                tmux_op_command(&TmuxOp::Select { window, pane }),
                cx,
                move |_, _, cx| cx.emit(TmuxEvent::Attach(name)),
            );
        } else {
            cx.emit(TmuxEvent::Attach(name));
        }
    }

    // ----- rendering -----

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        id: impl Into<gpui::ElementId>,
        indent: f32,
        label: String,
        detail: String,
        sel: Selected,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let on = self.selected.as_ref() == Some(&sel);
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .pl(px(8.0 + indent))
            .pr(px(8.0))
            .py(px(4.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .when(on, |d| d.bg(theme.accent_soft).text_color(theme.text))
            .when(!on, |d| d.hover(|h| h.bg(theme.bg_input)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(label),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(detail),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.select(sel.clone(), cx)))
    }

    fn tree(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let mut list = div()
            .id("tmux-tree")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .p(px(8.0))
            .overflow_y_scroll();
        for (si, s) in self.sessions.iter().enumerate() {
            let open = !self.collapsed.contains(&s.id);
            let sid = s.id.clone();
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .id(("tmux-fold", si))
                            .w(px(16.0))
                            .text_color(theme.text_muted)
                            .cursor_pointer()
                            .child(if open { "\u{25be}" } else { "\u{25b8}" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.collapsed.remove(&sid) {
                                    this.collapsed.insert(sid.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        self.row(
                            ("tmux-s", si),
                            0.0,
                            s.name.clone(),
                            tmux_session_summary(s),
                            Selected::Session(s.id.clone()),
                            theme,
                            cx,
                        )
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD),
                    ),
            );
            if !open {
                continue;
            }
            for (wi, w) in s.windows.iter().enumerate() {
                let star = if w.active { " *" } else { "" };
                list = list.child(self.row(
                    ("tmux-w", si * 1000 + wi),
                    20.0,
                    format!("{}: {}{star}", w.index, w.name),
                    format!(
                        "{} pane{}",
                        w.panes.len(),
                        if w.panes.len() == 1 { "" } else { "s" }
                    ),
                    Selected::Window(w.id.clone()),
                    theme,
                    cx,
                ));
                if w.panes.len() < 2 {
                    continue;
                }
                for (pi, p) in w.panes.iter().enumerate() {
                    list = list.child(self.row(
                        ("tmux-p", (si * 1000 + wi) * 100 + pi),
                        40.0,
                        format!("pane {} \u{b7} {}", p.index, p.command),
                        format!("{}\u{d7}{}", p.width, p.height),
                        Selected::Pane(p.id.clone()),
                        theme,
                        cx,
                    ));
                }
            }
        }
        if self.sessions.is_empty() {
            list = list.child(div().p(px(8.0)).child(caption(
                "No tmux sessions on this server. Create one, or turn on Start in tmux for the host.",
                theme,
            )));
        }
        list
    }

    fn toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let has = self.target().is_some();
        let pane_sel = matches!(self.selected, Some(Selected::Pane(_)));
        let btn = |id: &'static str, label: &'static str, enabled: bool| {
            let b = button(id, label, ButtonKind::Secondary, theme).h(px(28.0));
            (b, enabled)
        };
        let mut bar = div().flex().flex_row().flex_wrap().gap(px(6.0));
        let attach = button("tmux-attach", "Attach", ButtonKind::Primary, theme).h(px(28.0));
        bar = bar.child(if has {
            attach.on_click(cx.listener(|this, _, _, cx| this.attach(cx)))
        } else {
            disabled(attach)
        });
        let items: [(_, Action); 6] = [
            (btn("tmux-new-window", "New window", has), |v, cx| {
                v.new_window(cx)
            }),
            (btn("tmux-split-right", "Split right", has), |v, cx| {
                v.split(true, cx)
            }),
            (btn("tmux-split-down", "Split down", has), |v, cx| {
                v.split(false, cx)
            }),
            (
                btn("tmux-rename", "Rename\u{2026}", has && !pane_sel),
                |v, cx| v.rename(cx),
            ),
            (btn("tmux-kill", "Kill\u{2026}", has), |v, cx| v.kill(cx)),
            (btn("tmux-new", "New session\u{2026}", true), |v, cx| {
                v.new_session(cx)
            }),
        ];
        for ((b, enabled), f) in items {
            bar = bar.child(if enabled {
                b.on_click(cx.listener(move |this, _, _, cx| f(this, cx)))
            } else {
                disabled(b)
            });
        }
        bar
    }
}

impl Render for TmuxView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let message = match &self.state {
            State::Connecting => Some((format!("Connecting to {}\u{2026}", self.host), false)),
            State::Failed(e) => Some((e.clone(), true)),
            State::NoTmux => Some(("tmux is not installed on this server.".to_string(), true)),
            State::Ready => None,
        };
        if let Some((text, failed)) = message {
            let mut d = div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .bg(theme.bg)
                .text_color(theme.text_muted)
                .child(text);
            if failed && matches!(self.state, State::Failed(_)) {
                d = d.child(
                    button("tmux-reconnect", "Reconnect", ButtonKind::Primary, &theme)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(TmuxEvent::Reconnect))),
                );
            }
            return d.into_any_element();
        }
        let title: SharedString = match self.target() {
            Some((s, _, _)) => format!("{} \u{b7} {}", self.host, s.name).into(),
            None => self.host.clone().into(),
        };
        let mut preview = div()
            .id("tmux-preview")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(px(12.0))
            .rounded(px(8.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(theme.border)
            .font_family(theme.mono_font.clone())
            .text_size(px(12.0))
            .overflow_y_scroll();
        for line in &self.preview {
            preview = preview.child(div().whitespace_nowrap().child(line.clone()));
        }
        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .child(
                div()
                    .w(px(300.0))
                    .h_full()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(theme.border)
                    .bg(theme.bg_sidebar)
                    .child(
                        div()
                            .px(px(14.0))
                            .pt(px(12.0))
                            .pb(px(4.0))
                            .child(crate::chrome::section_header("tmux sessions", &theme)),
                    )
                    .child(self.tree(&theme, cx).flex_1().min_h_0()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(14.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(self.toolbar(&theme, cx))
                    .children(self.note.clone().map(|(t, err)| {
                        if err {
                            error_text(t, &theme)
                        } else {
                            caption(t, &theme)
                        }
                    }))
                    .child(caption(
                        "Live preview \u{b7} Attach opens a terminal tab in this session.",
                        &theme,
                    ))
                    .child(preview),
            )
            .into_any_element()
    }
}
