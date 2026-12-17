// SPDX-License-Identifier: GPL-3.0-or-later
//! The Snippets panel on the right of the terminals (mockup `Main.dc.html`):
//! a "Send to" switch (this pane, the shared keyboard's panes, all tabs) and a card per
//! snippet. Sending asks for `{variables}` first; the window then sends the
//! text to the tabs and reports how many it reached.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, EventEmitter, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, Render, StatefulInteractiveElement, Styled, Task,
    Window, anchored, deferred, div, prelude::*, px,
};
use opnterm_core::ids::{HostId, SnippetId, WorkspaceId};
use opnterm_core::model::Snippet;
use opnterm_state::{AppData, SendTarget, placeholders, preview_lines, render};

use crate::dialogs::ConfirmDialog;
use crate::history_panel::{HistoryEvent, HistoryList};
use crate::modal::ModalLayer;
use crate::profiles::Profiles;
use crate::snippet_dialogs::{SnippetDialog, VariablesDialog};
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, caption, segment, segments};

/// Width of the panel.
pub const SNIPPETS_WIDTH: f32 = 250.0;

/// How long a "Sent to …" note stays.
const TOAST_FOR: Duration = Duration::from_secs(4);

/// The window sends the text (with every line ending in Enter) to the
/// tabs `target` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnippetsEvent {
    Send {
        name: String,
        text: String,
        target: SendTarget,
        /// "Send and save output" (#17): the snippet, to save what it
        /// prints and remember where.
        save: Option<SnippetId>,
        /// The snippet sent, for the run history's Run again (#108).
        snippet: Option<SnippetId>,
    },
    /// Type this on the active tab's prompt, without Enter (History's
    /// Type, #105).
    Type(String),
}

pub struct SnippetsPanel {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workspace: Option<WorkspaceId>,
    /// The active tab's highlighting profile: `(id, name)`.
    profile: Option<(String, String)>,
    /// The active tab's saved host (snippets for other hosts are hidden).
    host: Option<HostId>,
    shared: usize,
    target: SendTarget,
    show_all: bool,
    menu: Option<(SnippetId, Point<Pixels>)>,
    toast: Option<(String, Instant)>,
    _toast_timer: Task<()>,
    /// The History tab (#105) shows instead of the snippets.
    show_history: bool,
    /// Folders closed in the list (#109), by name in lower case.
    closed: std::collections::HashSet<String>,
    history: Entity<HistoryList>,
    _history_sub: gpui::Subscription,
}

impl EventEmitter<SnippetsEvent> for SnippetsPanel {}

impl SnippetsPanel {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        let history = cx.new(|cx| HistoryList::new(data.clone(), modals.clone(), cx));
        let history_sub = cx.subscribe(&history, |_, _, e: &HistoryEvent, cx| match e {
            // Like a snippet: on this tab, approvals (#110) and run
            // history (#108) included.
            HistoryEvent::Run(c) => cx.emit(SnippetsEvent::Send {
                name: c.clone(),
                text: c.clone(),
                target: SendTarget::ThisTab,
                save: None,
                snippet: None,
            }),
            HistoryEvent::Type(c) => cx.emit(SnippetsEvent::Type(c.clone())),
        });
        SnippetsPanel {
            show_history: false,
            closed: Default::default(),
            history,
            _history_sub: history_sub,
            data,
            modals,
            workspace: None,
            profile: None,
            host: None,
            shared: 0,
            target: SendTarget::ThisTab,
            show_all: false,
            menu: None,
            toast: None,
            _toast_timer: Task::ready(()),
        }
    }

    /// What the window shows now: the workspace whose snippets to list, the
    /// active tab's profile and saved host, and how many panes share the keyboard.
    pub fn set_context(
        &mut self,
        workspace: Option<WorkspaceId>,
        profile: Option<(String, String)>,
        host: Option<HostId>,
        shared: usize,
        cx: &mut Context<Self>,
    ) {
        if (self.workspace, &self.profile, self.host, self.shared)
            != (workspace, &profile, host, shared)
        {
            self.workspace = workspace;
            self.profile = profile;
            self.host = host;
            self.shared = shared;
            if shared == 0 && self.target == SendTarget::Shared {
                self.target = SendTarget::ThisTab;
            }
            cx.notify();
        }
    }

    /// The active terminal's saved host and its workspace, for History.
    pub fn set_history_host(
        &mut self,
        host: Option<(WorkspaceId, HostId)>,
        cx: &mut Context<Self>,
    ) {
        self.history.update(cx, |h, cx| h.set_host(host, cx));
    }

    /// Shows the History tab ("History..." in the terminal's menu).
    pub fn show_history(&mut self, cx: &mut Context<Self>) {
        self.show_history = true;
        cx.notify();
    }

    /// Shows a short note at the bottom ("Sent to 3 tabs").
    pub fn show_toast(&mut self, text: String, cx: &mut Context<Self>) {
        self.toast = Some((text, Instant::now()));
        self._toast_timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_FOR).await;
            let _ = this.update(cx, |p, cx| {
                if p.toast.as_ref().is_some_and(|t| t.1.elapsed() >= TOAST_FOR) {
                    p.toast = None;
                    cx.notify();
                }
            });
        });
        cx.notify();
    }

    pub(crate) fn profile_choices(cx: &gpui::App) -> Vec<(Option<String>, String)> {
        let lib = Profiles::lib(cx);
        std::iter::once((None, "Any device".to_string()))
            .chain(
                lib.all()
                    .into_iter()
                    .map(|p| (Some(p.id.clone()), p.name.clone())),
            )
            .collect()
    }

    fn open_editor(
        &mut self,
        existing: Option<Snippet>,
        copy: Option<Snippet>,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspace else { return };
        self.menu = None;
        let data = self.data.clone();
        let profiles = Self::profile_choices(cx);
        // New snippets show for every device until the user narrows them.
        let default = None;
        // ...and every host.
        let view =
            cx.new(|cx| SnippetDialog::new(data, ws, existing, copy, profiles, default, None, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn delete(&mut self, s: Snippet, cx: &mut Context<Self>) {
        self.menu = None;
        let data = self.data.clone();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Delete \u{201c}{}\u{201d}?", s.name),
                "The snippet is removed from this workspace.",
                theme_delete(cx),
                move |cx| {
                    data.update(cx, |d, cx| {
                        let r = d.delete_snippet(s.workspace, s.id);
                        cx.notify();
                        r
                    })
                    .map_err(|e| format!("Could not delete: {e}"))
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn send(&mut self, s: Snippet, save: bool, cx: &mut Context<Self>) {
        self.menu = None;
        let target = self.target;
        let save = save.then_some(s.id);
        let snippet = Some(s.id);
        let vars = placeholders(&s.body);
        if vars.is_empty() {
            if let Ok(text) = render(&s.body, &Default::default()) {
                cx.emit(SnippetsEvent::Send {
                    name: s.name,
                    text,
                    target,
                    save,
                    snippet,
                });
            }
            return;
        }
        let this = cx.weak_entity();
        let body = s.body.clone();
        let name = s.name.clone();
        let view = cx.new(|cx| {
            VariablesDialog::new(
                &s.name,
                vars,
                move |values, cx| {
                    if let Ok(text) = render(&body, &values) {
                        let name = name.clone();
                        let _ = this.update(cx, |_, cx| {
                            cx.emit(SnippetsEvent::Send {
                                name,
                                text,
                                target,
                                save,
                                snippet,
                            })
                        });
                    }
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn card(&self, s: &Snippet, cx: &mut Context<Self>, theme: &Theme) -> AnyElement {
        let id = s.id;
        // "Save output by default" (#17) makes saving the main action.
        let saves = s.save_output;
        let send_label = if saves {
            "Save output".to_string()
        } else {
            theme.strings.get("send", false).to_string()
        };
        let colors = crate::chrome::card_colors(theme);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .font_family(theme.mono_font.clone())
            .text_size(px(11.5))
            .text_color(colors.body)
            .overflow_hidden();
        let lines = preview_lines(&s.body, 3);
        let more = s.body.lines().count() > 3;
        for (i, l) in lines.iter().enumerate() {
            let text = if more && i == 2 {
                format!("{l} \u{2026}")
            } else {
                l.clone()
            };
            body = body.child(div().whitespace_nowrap().child(text));
        }
        let vars = placeholders(&s.body);
        let send = s.clone();
        // Decorated skins send with their own button (gold connector, wax seal).
        let send_kind = if theme.variants.button == opnterm_skin::ButtonStyle::Flat {
            ButtonKind::Secondary
        } else {
            ButtonKind::Primary
        };
        crate::chrome::card(theme)
            .id(("snippet", s.id.0.as_u128() as u64 as usize))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.menu = Some((id, e.position));
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(s.name.clone()),
                    )
                    .child(
                        button(
                            ("send", id.0.as_u128() as u64 as usize),
                            send_label,
                            send_kind,
                            theme,
                        )
                        .h(px(24.0))
                        .px(px(10.0))
                        .text_size(px(11.5))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.send(send.clone(), saves, cx)),
                        ),
                    ),
            )
            .child(body)
            .when(!vars.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.body)
                        .child(format!(
                            "Asks for {}",
                            vars.iter()
                                .map(|v| format!("{{{v}}}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )),
                )
            })
            .into_any_element()
    }

    fn render_menu(&self, cx: &mut Context<Self>, theme: &Theme) -> Option<AnyElement> {
        let (id, pos) = self.menu?;
        let s = self.workspace.and_then(|ws| {
            self.data
                .read(cx)
                .snippets(ws)
                .iter()
                .find(|s| s.id == id)
                .cloned()
        })?;
        let item = |key: &'static str, label: String| {
            div()
                .id(key)
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(|h| h.bg(theme.accent_soft))
                .child(label)
        };
        let other = s.clone();
        let saves = s.save_output;
        let (e, d, x) = (s.clone(), s.clone(), s);
        let menu = div()
            .flex()
            .flex_col()
            .min_w(px(150.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .child(
                item(
                    "snippet-save",
                    if saves {
                        "Send without saving".into()
                    } else {
                        "Send and save output\u{2026}".into()
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| this.send(other.clone(), !saves, cx))),
            )
            .child(item("snippet-edit", "Edit\u{2026}".into()).on_click(
                cx.listener(move |this, _, _, cx| this.open_editor(Some(e.clone()), None, cx)),
            ))
            .child(item("snippet-dup", "Duplicate\u{2026}".into()).on_click(
                cx.listener(move |this, _, _, cx| this.open_editor(None, Some(d.clone()), cx)),
            ))
            .child(
                item("snippet-delete", theme_delete_label(theme))
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |this, _, _, cx| this.delete(x.clone(), cx))),
            );
        Some(deferred(anchored().position(pos).child(menu)).into_any_element())
    }
}

fn theme_delete(cx: &gpui::App) -> String {
    Theme::get(cx).strings.get("delete", false).to_string()
}

fn theme_delete_label(theme: &Theme) -> String {
    format!("{}\u{2026}", theme.strings.get("delete", false))
}

impl Render for SnippetsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let title = theme.strings.get("snippets", false).to_string();
        let all: Vec<Snippet> = self
            .workspace
            .map(|ws| self.data.read(cx).snippets(ws).to_vec())
            .unwrap_or_default();
        let profile_id = self.profile.as_ref().map(|p| p.0.clone());
        let host = self.host;
        let fits =
            |s: &Snippet| (s.profile.is_none() || s.profile == profile_id) && s.fits_host(host);
        let hidden = all.iter().filter(|s| !fits(s)).count();
        let shown: Vec<&Snippet> = all.iter().filter(|s| self.show_all || fits(s)).collect();

        let mut targets = segments(&theme);
        let opts = [
            (SendTarget::ThisTab, "This pane".to_string(), true),
            (
                SendTarget::Shared,
                format!("Shared ({})", self.shared),
                self.shared > 0,
            ),
            (SendTarget::All, "All".to_string(), true),
        ];
        for (i, (t, label, enabled)) in opts.into_iter().enumerate() {
            let seg = segment(("send-to", i), label, self.target == t, enabled, &theme)
                .text_size(px(11.5))
                .px(px(4.0));
            targets = targets.child(if enabled {
                seg.on_click(cx.listener(move |this, _, _, cx| {
                    this.target = t;
                    cx.notify();
                }))
            } else {
                seg
            });
        }

        let locked = self
            .workspace
            .is_none_or(|ws| !self.data.read(cx).is_unlocked(ws));
        let mut list = div()
            .id("snippet-list")
            .flex()
            .flex_col()
            .gap(px(8.0))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if locked {
            list = list.child(caption(
                theme.strings.get("vault_locked", false).to_string(),
                &theme,
            ));
        } else if shown.is_empty() {
            list = list.child(caption(
                "No snippets yet. Click + to save a command you send often.",
                &theme,
            ));
        }
        for (i, (folder, group)) in opnterm_state::by_folder(shown, |s| s.folder.as_str())
            .into_iter()
            .enumerate()
        {
            if let Some(name) = folder {
                let key = name.to_lowercase();
                let open = !self.closed.contains(&key);
                list = list.child(
                    div()
                        .id(("snippet-folder", i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(11.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .cursor_pointer()
                        .child(if open { "\u{25be}" } else { "\u{25b8}" })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(name),
                        )
                        .child(group.len().to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.closed.remove(&key) {
                                this.closed.insert(key.clone());
                            }
                            cx.notify();
                        })),
                );
                if !open {
                    continue;
                }
            }
            for s in group {
                list = list.child(self.card(s, cx, &theme));
            }
        }
        if hidden > 0 || self.show_all {
            let label = if self.show_all {
                "Show only this device\u{2019}s".to_string()
            } else {
                format!("Show all ({hidden} for other devices or hosts)")
            };
            list = list.child(
                div()
                    .id("snippets-show-all")
                    .text_size(px(11.5))
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_all = !this.show_all;
                        cx.notify();
                    })),
            );
        }

        let add = div()
            .id("snippet-add")
            .w(px(24.0))
            .h(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .text_color(theme.text_muted)
            .when(!locked, |d| {
                d.cursor_pointer()
                    .hover(|h| h.bg(theme.bg_input).text_color(theme.text))
                    .on_click(cx.listener(|this, _, _, cx| this.open_editor(None, None, cx)))
            })
            .child("+");

        let mut tabs = segments(&theme);
        for (i, (label, history)) in [(title.clone(), false), ("History".to_string(), true)]
            .into_iter()
            .enumerate()
        {
            tabs = tabs.child(
                segment(
                    ("panel-tab", i),
                    label,
                    self.show_history == history,
                    true,
                    &theme,
                )
                .text_size(px(11.5))
                .px(px(4.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_history = history;
                    cx.notify();
                })),
            );
        }
        if self.show_history {
            return div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .w(px(SNIPPETS_WIDTH))
                .h_full()
                .gap(px(10.0))
                .p(px(12.0))
                .bg(theme.bg_sidebar)
                .border_l_1()
                .border_color(theme.border)
                .child(tabs)
                .child(self.history.clone())
                .children(self.toast.as_ref().map(|(t, _)| {
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(theme.accent_soft)
                        .text_size(px(12.0))
                        .child(t.clone())
                }))
                .into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(SNIPPETS_WIDTH))
            .h_full()
            .gap(px(10.0))
            .p(px(12.0))
            .bg(theme.bg_sidebar)
            .border_l_1()
            .border_color(theme.border)
            .child(tabs)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(crate::chrome::section_header(&title, &theme))
                    .children(self.profile.as_ref().map(|p| {
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .child(p.1.clone())
                    }))
                    .child(div().flex_1())
                    .child(add),
            )
            .child(caption("Send to", &theme))
            .child(targets)
            .child(list)
            .child(
                // The script library (#18), also View > Scripts and the
                // palette.
                div()
                    .id("snippets-open-scripts")
                    .text_size(px(11.5))
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .child("Script library\u{2026}")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(crate::OpenScripts), cx)
                    }),
            )
            .children(self.toast.as_ref().map(|(t, _)| {
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(theme.accent_soft)
                    .text_size(px(12.0))
                    .child(t.clone())
            }))
            .children(self.render_menu(cx, &theme))
            .into_any_element()
    }
}
