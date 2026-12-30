// SPDX-License-Identifier: GPL-3.0-or-later
//! The History tab beside Snippets (#105): the commands run in the active
//! terminal's host, newest first. A click selects (Shift for a range,
//! ⌘-click or Ctrl-click to add one); Enter or a double-click runs the
//! command again; Type puts it on the prompt without running it. The menu
//! adds commands to snippets, copies or deletes them.

use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement,
    Pixels, Point, Render, StatefulInteractiveElement, Styled, Subscription, Window, anchored,
    deferred, div, prelude::*, px,
};
use opnterm_core::cmd_history::{as_snippet, snippet_name};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_state::AppData;
use opnterm_state::files::{ClickMode, click_selection};

use crate::cmd_history::{self, Histories};
use crate::dialogs::ConfirmDialog;
use crate::modal::ModalLayer;
use crate::snippet_dialogs::SnippetDialog;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, caption};

/// What the window does with a command from the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryEvent {
    /// Run it in the active terminal (the way a snippet runs).
    Run(String),
    /// Type it on the active terminal's prompt, without Enter.
    Type(String),
}

pub struct HistoryList {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    /// The active terminal's saved host and its workspace.
    host: Option<(WorkspaceId, HostId)>,
    /// What the panel's search box has.
    query: String,
    /// The selected commands, in the order shown.
    chosen: Vec<String>,
    anchor: Option<String>,
    menu: Option<Point<Pixels>>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<HistoryEvent> for HistoryList {}

impl HistoryList {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            cx.observe_global::<Histories>(|_, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        HistoryList {
            data,
            modals,
            host: None,
            query: String::new(),
            chosen: Vec::new(),
            anchor: None,
            menu: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The active terminal's host (`None`: not a saved host).
    pub fn set_host(&mut self, host: Option<(WorkspaceId, HostId)>, cx: &mut Context<Self>) {
        if self.host != host {
            self.host = host;
            self.chosen.clear();
            self.anchor = None;
            self.menu = None;
            cx.notify();
        }
    }

    fn shown(&self, cx: &mut Context<Self>) -> Vec<opnterm_core::cmd_history::Entry> {
        let Some((ws, h)) = self.host else {
            return Vec::new();
        };
        cmd_history::entries(&self.data, ws, h, &self.query, cx)
    }

    /// Lists only the commands matching `query`.
    pub fn set_query(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.query != query {
            self.query = query.to_string();
            cx.notify();
        }
    }

    /// How many commands it lists.
    pub fn found(&self, cx: &mut Context<Self>) -> usize {
        self.shown(cx).len()
    }

    fn click(
        &mut self,
        command: String,
        e: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        let m = e.modifiers();
        let mode = if m.shift {
            ClickMode::Range
        } else if m.secondary(cx) {
            ClickMode::Toggle
        } else {
            ClickMode::Single
        };
        let order: Vec<String> = self.shown(cx).into_iter().map(|e| e.command).collect();
        let (chosen, anchor) =
            click_selection(&self.chosen, self.anchor.as_deref(), &order, &command, mode);
        self.chosen = chosen;
        self.anchor = anchor;
        if e.click_count() >= 2 && mode == ClickMode::Single {
            cx.emit(HistoryEvent::Run(command));
        }
        cx.notify();
    }

    /// The one selected command, for Run and Type.
    fn single(&self) -> Option<String> {
        match self.chosen.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(c) = self.single() {
            cx.emit(HistoryEvent::Run(c));
        }
    }

    fn type_it(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(c) = self.single() {
            cx.emit(HistoryEvent::Type(c));
        }
    }

    /// One snippet from the selected commands, oldest first (the order
    /// they ran), for this host.
    fn add_to_snippets(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let Some((ws, h)) = self.host else { return };
        let lines: Vec<String> = self.chosen.iter().rev().cloned().collect();
        if lines.is_empty() {
            return;
        }
        let (name, body) = (snippet_name(&lines), as_snippet(&lines));
        let profiles = crate::snippets_panel::SnippetsPanel::profile_choices(cx);
        let data = self.data.clone();
        let view = cx.new(|cx| {
            let mut d = SnippetDialog::new(data, ws, None, None, profiles, None, Some(h), cx);
            d.prefill(&name, &body, cx);
            d
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let text = self
            .chosen
            .iter()
            .rev()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let Some((ws, h)) = self.host else { return };
        let gone = std::mem::take(&mut self.chosen);
        self.anchor = None;
        cmd_history::delete(&self.data, ws, h, &gone, cx);
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        let Some((ws, h)) = self.host else { return };
        let data = self.data.clone();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                "Clear this host\u{2019}s history?",
                "The commands kept for this host on this device are deleted.",
                "Clear",
                move |cx| {
                    cmd_history::clear_host(&data, ws, h, cx);
                    Ok(())
                },
                cx,
            )
        });
        self.chosen.clear();
        self.anchor = None;
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn render_menu(&self, cx: &mut Context<Self>, theme: &Theme) -> Option<AnyElement> {
        let pos = self.menu?;
        if self.chosen.is_empty() {
            return None;
        }
        let one = self.chosen.len() == 1;
        let item = |key: &'static str, label: &str| {
            div()
                .id(key)
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(|h| h.bg(theme.accent_soft))
                .child(label.to_string())
        };
        let mut menu = div()
            .flex()
            .flex_col()
            .min_w(px(170.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
        if one {
            menu = menu
                .child(
                    item("history-run", "Run").on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                )
                .child(
                    item("history-type", "Type")
                        .on_click(cx.listener(|this, _, _, cx| this.type_it(cx))),
                );
        }
        menu = menu
            .child(
                item("history-snippet", "Add to snippets\u{2026}")
                    .on_click(cx.listener(|this, _, _, cx| this.add_to_snippets(cx))),
            )
            .child(
                item("history-copy", "Copy").on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
            .child(
                item("history-delete", "Delete from history")
                    .text_color(theme.danger)
                    .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
            );
        Some(deferred(anchored().position(pos).child(menu)).into_any_element())
    }
}

impl Render for HistoryList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let locked = self
            .host
            .is_none_or(|(ws, _)| !self.data.read(cx).is_unlocked(ws));
        let keep = crate::settings::AppSettings::get(cx).keep_history;
        let entries = self.shown(cx);
        let now = (opnterm_state::now_ms() / 1000) as i64;
        let mut list = div()
            .id("history-list")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if this.focus.is_focused(window) && e.keystroke.key == "enter" {
                    this.run(cx);
                }
            }))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if self.host.is_none() {
            list = list.child(caption(
                "Open a saved host\u{2019}s terminal to see its command history.",
                &theme,
            ));
        } else if locked {
            list = list.child(caption(
                theme.strings.get("vault_locked", false).to_string(),
                &theme,
            ));
        } else if !keep {
            list = list.child(caption(
                "Command history is off (Settings > Terminal).",
                &theme,
            ));
        } else if entries.is_empty() && !self.query.trim().is_empty() {
            list = list.child(caption("No command matches.", &theme));
        } else if entries.is_empty() {
            list = list.child(caption(
                "Commands you run in this host\u{2019}s terminals show here. They stay on this device.",
                &theme,
            ));
        }
        for (i, e) in entries.into_iter().enumerate() {
            let selected = self.chosen.contains(&e.command);
            let (c1, c2) = (e.command.clone(), e.command.clone());
            list = list.child(
                div()
                    .id(("history-row", i))
                    .flex()
                    .flex_col()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme.accent_soft))
                    .when(!selected, |d| d.hover(|h| h.bg(theme.bg_input)))
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.0))
                            .truncate()
                            .child(e.command.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(opnterm_state::account::ago_text(now, e.at)),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.click(c1.clone(), ev, window, cx)
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            if !this.chosen.contains(&c2) {
                                this.chosen = vec![c2.clone()];
                                this.anchor = Some(c2.clone());
                            }
                            this.menu = Some(ev.position);
                            cx.notify();
                        }),
                    ),
            );
        }
        let one = self.single().is_some();
        let small = |b: gpui::Stateful<gpui::Div>| b.h(px(24.0)).px(px(10.0)).text_size(px(11.5));
        let mut actions = div().flex().flex_row().gap(px(6.0));
        let run = small(button(
            "history-run-btn",
            "Run",
            ButtonKind::Secondary,
            &theme,
        ));
        let typ = small(button(
            "history-type-btn",
            "Type",
            ButtonKind::Ghost,
            &theme,
        ));
        actions = actions
            .child(if one {
                run.on_click(cx.listener(|this, _, _, cx| this.run(cx)))
            } else {
                run.opacity(0.5)
            })
            .child(if one {
                typ.on_click(cx.listener(|this, _, _, cx| this.type_it(cx)))
            } else {
                typ.opacity(0.5)
            })
            .child(div().flex_1())
            .when(self.host.is_some() && !locked, |d| {
                d.child(
                    small(button("history-clear", "Clear", ButtonKind::Ghost, &theme))
                        .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
                )
            });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(8.0))
            .child(list)
            .child(actions)
            .children(self.render_menu(cx, &theme))
    }
}
