// SPDX-License-Identifier: GPL-3.0-or-later
//! The Commands panel on the right of the terminals: snippets, scripts and
//! the command history behind one search box
//! ([`opnterm_core::commands_panel`]). Sending a snippet asks for
//! `{variables}` first; the window then sends the text to the tabs ("Send
//! to": this pane, the shared keyboard's panes, all tabs) and reports how
//! many it reached. A script runs through the run dialog, this host ticked.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, EventEmitter, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement,
    Styled, Task, Window, anchored, deferred, div, prelude::*, px,
};
use opnterm_core::commands_panel::{
    PanelTab, TITLE, pinned_first, script_line, script_matches, snippet_line, snippet_matches,
    toggle_pin,
};
use opnterm_core::ids::{HostId, ScriptId, SnippetId, WorkspaceId};
use opnterm_core::model::Snippet;
use opnterm_core::scripts::Script;
use opnterm_state::{AppData, SendTarget, placeholders, render};

use crate::dialogs::ConfirmDialog;
use crate::history_panel::{HistoryEvent, HistoryList};
use crate::modal::ModalLayer;
use crate::profiles::Profiles;
use crate::settings::AppSettings;
use crate::snippet_dialogs::{SnippetDialog, VariablesDialog};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, caption, segment, segments};

/// Width of the panel.
pub const SNIPPETS_WIDTH: f32 = 280.0;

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

/// Whether the panel shows now, for the button and menus that toggle it
/// (the window says so: a split has its own answer, #123).
#[derive(Clone, Copy, Default)]
pub struct CommandsShown(pub bool);

impl gpui::Global for CommandsShown {}

impl CommandsShown {
    pub fn get(cx: &gpui::App) -> bool {
        cx.try_global::<Self>().is_some_and(|s| s.0)
    }
}

/// What a row's right-click menu is about.
#[derive(Clone, Copy, PartialEq)]
enum MenuOn {
    Snippet(SnippetId),
    Script(ScriptId),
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
    menu: Option<(MenuOn, Point<Pixels>)>,
    toast: Option<(String, Instant)>,
    _toast_timer: Task<()>,
    /// The active tab's host by workspace, for Run here.
    here: Option<(WorkspaceId, HostId)>,
    /// How many terminals are open: with one there is nothing to choose
    /// for "Send to".
    terminals: usize,
    tab: PanelTab,
    /// One search for all three lists.
    query: Entity<TextField>,
    /// Folders closed in the list (#109), by name in lower case.
    closed: std::collections::HashSet<String>,
    history: Entity<HistoryList>,
    _history_sub: gpui::Subscription,
}

impl EventEmitter<SnippetsEvent> for SnippetsPanel {}

impl SnippetsPanel {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        let query =
            cx.new(|cx| TextField::new("", cx).placeholder(PanelTab::Snippets.search_hint()));
        cx.subscribe(&query, |this: &mut Self, q, e, cx| {
            if matches!(e, TextFieldEvent::Changed) {
                let text = q.read(cx).text().to_string();
                this.history.update(cx, |h, cx| h.set_query(&text, cx));
                cx.notify();
            }
        })
        .detach();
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
            here: None,
            terminals: 0,
            tab: PanelTab::Snippets,
            query,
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
    /// active tab's profile and saved host, how many panes share the keyboard
    /// and how many terminals are open.
    pub fn set_context(
        &mut self,
        workspace: Option<WorkspaceId>,
        profile: Option<(String, String)>,
        host: Option<HostId>,
        shared: usize,
        terminals: usize,
        cx: &mut Context<Self>,
    ) {
        if (
            self.workspace,
            &self.profile,
            self.host,
            self.shared,
            self.terminals,
        ) != (workspace, &profile, host, shared, terminals)
        {
            self.terminals = terminals;
            if terminals < 2 {
                self.target = SendTarget::ThisTab;
            }
            self.workspace = workspace;
            self.profile = profile;
            self.host = host;
            self.target = self.target.with_sharing(self.shared, shared);
            self.shared = shared;
            cx.notify();
        }
    }

    /// The active terminal's saved host and its workspace, for History.
    pub fn set_history_host(
        &mut self,
        host: Option<(WorkspaceId, HostId)>,
        cx: &mut Context<Self>,
    ) {
        self.here = host;
        self.history.update(cx, |h, cx| h.set_host(host, cx));
    }

    fn show(&mut self, tab: PanelTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.menu = None;
        self.query
            .update(cx, |q, cx| q.set_placeholder(tab.search_hint(), cx));
        cx.notify();
    }

    /// Whether the search box has the keyboard.
    pub fn has_keyboard(&self, window: &Window, cx: &gpui::App) -> bool {
        gpui::Focusable::focus_handle(self.query.read(cx), cx).contains_focused(window, cx)
    }

    /// Escape: an open menu or a search goes first (true); with neither the
    /// window decides.
    pub fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        let busy = self.menu.take().is_some() || !self.query.read(cx).text().is_empty();
        if busy {
            self.query.update(cx, |q, cx| q.set_text("", cx));
            self.history.update(cx, |h, cx| h.set_query("", cx));
            cx.notify();
        }
        busy
    }

    /// Shows the History tab ("History..." in the terminal's menu).
    pub fn show_history(&mut self, cx: &mut Context<Self>) {
        self.show(PanelTab::History, cx);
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

    fn run_script(&mut self, id: ScriptId, hosts: Vec<HostId>, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(ws) = self.workspace else { return };
        let data = self.data.clone();
        let view = cx.new(|cx| crate::run_dialog::RunDialog::new(data, ws, Some(id), hosts, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// The active tab's host, when `script` runs on it.
    fn runs_here(&self, script: &Script, cx: &gpui::App) -> Option<HostId> {
        let (ws, h) = self.here.filter(|h| Some(h.0) == self.workspace)?;
        let host = self
            .data
            .read(cx)
            .snapshot(ws)?
            .hosts
            .iter()
            .find(|x| x.id == h)?;
        crate::run_dialog::runs_on(script.kind, host).then_some(h)
    }

    /// One row: its name, a line under it, and a button that shows while
    /// the pointer is on it.
    fn row(
        &self,
        id: (&'static str, uuid::Uuid),
        (name, line): (&str, String),
        star: bool,
        on: MenuOn,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (gpui::Stateful<gpui::Div>, SharedString) {
        let key: SharedString = format!("{}-{}", id.0, id.1).into();
        let open = self.menu.is_some_and(|m| m.0 == on);
        let row = div()
            .id(gpui::ElementId::Name(key.clone()))
            .group(key.clone())
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .when(open, |d| d.bg(theme.accent_soft))
            .hover(|h| h.bg(theme.accent_soft))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.menu = Some((on, e.position));
                    cx.notify();
                }),
            )
            .when(star, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme.accent)
                        .text_size(px(11.0))
                        .child("\u{2605}"),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_size(px(12.5)).child(name.to_string()))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .when(matches!(on, MenuOn::Snippet(_)), |d| {
                                d.font_family(theme.mono_font.clone())
                            })
                            .child(line),
                    ),
            );
        (row, key)
    }

    fn row_button(
        id: (&'static str, uuid::Uuid),
        label: String,
        group: SharedString,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        button(
            (id.0, id.1.as_u128() as u64 as usize),
            label,
            ButtonKind::Primary,
            theme,
        )
        .h(px(24.0))
        .px(px(10.0))
        .text_size(px(11.5))
        .flex_shrink_0()
        .invisible()
        .group_hover(group, |s| s.visible())
    }

    fn snippet_row(
        &self,
        s: &Snippet,
        pinned: bool,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> AnyElement {
        // "Save output by default" (#17) makes saving the main action.
        let saves = s.save_output;
        let label = if saves {
            "Save output".to_string()
        } else {
            theme.strings.get("send", false).to_string()
        };
        let (row, key) = self.row(
            ("snippet", s.id.0),
            (&s.name, snippet_line(s)),
            pinned,
            MenuOn::Snippet(s.id),
            theme,
            cx,
        );
        let send = s.clone();
        row.child(
            Self::row_button(("send", s.id.0), label, key, theme)
                .on_click(cx.listener(move |this, _, _, cx| this.send(send.clone(), saves, cx))),
        )
        .when(s.body.trim().lines().count() > 1, |d| {
            d.tooltip(crate::widgets::tooltip_lines(
                s.body.lines().take(12).map(str::to_string).collect(),
            ))
        })
        .into_any_element()
    }

    fn script_row(
        &self,
        s: &Script,
        runs: &[opnterm_core::run_history::RunEntry],
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> AnyElement {
        let last = opnterm_core::run_history::last_runs(runs, s.id);
        let now = opnterm_state::now_ms() as i64;
        let line = script_line(s, &last, |t| {
            opnterm_state::account::ago_text(now / 1000, t / 1000)
        });
        let (row, key) = self.row(
            ("script", s.id.0),
            (&s.name, line),
            false,
            MenuOn::Script(s.id),
            theme,
            cx,
        );
        let id = s.id;
        let here = self.runs_here(s, cx);
        let label = if here.is_some() {
            "Run here\u{2026}"
        } else {
            "Run\u{2026}"
        };
        row.child(
            Self::row_button(("run", s.id.0), label.into(), key, theme).on_click(cx.listener(
                move |this, _, _, cx| this.run_script(id, here.into_iter().collect(), cx),
            )),
        )
        .into_any_element()
    }

    fn header(&self, name: &str, theme: &Theme) -> gpui::Div {
        div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.0))
            .pt(px(4.0))
            .px(px(8.0))
            .text_size(px(11.5))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text_muted)
            .child(div().flex_1().min_w_0().truncate().child(name.to_string()))
    }

    fn snippets_list(
        &self,
        shown: Vec<&Snippet>,
        hidden: usize,
        searching: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if shown.is_empty() {
            let text = if searching {
                "No snippet matches."
            } else {
                "No snippets yet. Click + to save a command you send often."
            };
            out.push(caption(text, theme).into_any_element());
        }
        let pins = AppSettings::get(cx).pinned_snippets;
        let (pinned, rest) = pinned_first(shown, &pins);
        if !pinned.is_empty() {
            out.push(self.header("Pinned", theme).into_any_element());
            for s in &pinned {
                out.push(self.snippet_row(s, true, cx, theme));
            }
        }
        let folders = rest.iter().any(|s| !s.folder.trim().is_empty());
        for (i, (folder, group)) in opnterm_state::by_folder(rest, |s| s.folder.as_str())
            .into_iter()
            .enumerate()
        {
            // Without a folder: under a name only when something else has one.
            let name =
                folder.or_else(|| (folders || !pinned.is_empty()).then(|| "No folder".to_string()));
            if let Some(name) = name {
                let key = name.to_lowercase();
                // A search opens every folder.
                let open = searching || !self.closed.contains(&key);
                out.push(
                    self.header(&name, theme)
                        .id(("snippet-folder", i))
                        .cursor_pointer()
                        .child(group.len().to_string())
                        .child(if open { "\u{25be}" } else { "\u{25b8}" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.closed.remove(&key) {
                                this.closed.insert(key.clone());
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                if !open {
                    continue;
                }
            }
            for s in group {
                out.push(self.snippet_row(s, false, cx, theme));
            }
        }
        if hidden > 0 || self.show_all {
            let label = if self.show_all {
                "Show only this device\u{2019}s".to_string()
            } else {
                format!("Show all ({hidden} for other devices or hosts)")
            };
            out.push(
                div()
                    .id("snippets-show-all")
                    .px(px(8.0))
                    .pt(px(6.0))
                    .text_size(px(11.5))
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_all = !this.show_all;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    /// "Send to": only with more than one terminal to choose from.
    fn send_to(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.terminals < 2 {
            return None;
        }
        let mut targets = segments(theme);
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
            let seg = segment(("send-to", i), label, self.target == t, enabled, theme)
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
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(caption("Send to", theme))
                .child(targets),
        )
    }

    fn render_menu(&self, cx: &mut Context<Self>, theme: &Theme) -> Option<AnyElement> {
        let (on, pos) = self.menu?;
        let id = match on {
            MenuOn::Snippet(id) => id,
            MenuOn::Script(id) => return Some(self.script_menu(id, pos, cx, theme)),
        };
        let s = self.workspace.and_then(|ws| {
            self.data
                .read(cx)
                .snippets(ws)
                .iter()
                .find(|s| s.id == id)
                .cloned()
        })?;
        let item = |key: &'static str, label: String| menu_item(key, label, theme);
        let pinned = AppSettings::get(cx).pinned_snippets.contains(&id);
        let other = s.clone();
        let saves = s.save_output;
        let (e, d, x) = (s.clone(), s.clone(), s);
        let menu = self
            .menu_box(theme, cx)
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
            .child(
                item(
                    "snippet-pin",
                    if pinned { "Unpin" } else { "Pin to the top" }.into(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    AppSettings::update(cx, |s| toggle_pin(&mut s.pinned_snippets, id));
                    cx.notify();
                })),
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

    fn menu_box(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .occlude()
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
    }

    fn script_menu(
        &self,
        id: ScriptId,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> AnyElement {
        let menu = self
            .menu_box(theme, cx)
            .child(
                menu_item("script-run", "Run on other hosts\u{2026}".into(), theme).on_click(
                    cx.listener(move |this, _, _, cx| this.run_script(id, Vec::new(), cx)),
                ),
            )
            .child(
                menu_item("script-open", "Open Scripts page".into(), theme).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.menu = None;
                        window.dispatch_action(Box::new(crate::OpenScripts), cx);
                    },
                )),
            );
        deferred(anchored().position(pos).child(menu)).into_any_element()
    }
}

fn menu_item(key: &'static str, label: String, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(key)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .hover(|h| h.bg(theme.accent_soft))
        .child(label)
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
        let query = self.query.read(cx).text().to_string();
        let searching = !query.trim().is_empty();
        let profile_id = self.profile.as_ref().map(|p| p.0.clone());
        let host = self.host;
        let locked = self
            .workspace
            .is_none_or(|ws| !self.data.read(cx).is_unlocked(ws));
        let found: Vec<Snippet> = self
            .workspace
            .map(|ws| self.data.read(cx).snippets(ws).to_vec())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| snippet_matches(s, &query))
            .collect();
        let fits =
            |s: &Snippet| (s.profile.is_none() || s.profile == profile_id) && s.fits_host(host);
        let hidden = found.iter().filter(|s| !fits(s)).count();
        let shown: Vec<&Snippet> = found.iter().filter(|s| self.show_all || fits(s)).collect();
        let scripts: Vec<Script> = self
            .workspace
            .map(|ws| self.data.read(cx).scripts(ws).to_vec())
            .unwrap_or_default();
        let any_script = !scripts.is_empty();
        let scripts: Vec<Script> = opnterm_core::scripts::sorted(&scripts)
            .into_iter()
            .filter(|s| script_matches(s, &query))
            .cloned()
            .collect();

        // The three lists, with how many a search finds in each.
        let mut tabs = segments(&theme);
        for (i, tab) in PanelTab::ALL.into_iter().enumerate() {
            let (name, n) = match tab {
                PanelTab::Snippets => (theme.strings.get("snippets", false), shown.len()),
                PanelTab::Scripts => ("Scripts", scripts.len()),
                PanelTab::History if searching => {
                    ("History", self.history.update(cx, |h, cx| h.found(cx)))
                }
                PanelTab::History => ("History", 0),
            };
            let label = tab.label(name, searching.then_some(n));
            tabs = tabs.child(
                segment(("panel-tab", i), label, self.tab == tab, true, &theme)
                    .text_size(px(11.5))
                    .px(px(4.0))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(tab, cx))),
            );
        }

        let tool = |id: &'static str, tip: &'static str| {
            div()
                .id(id)
                .size(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .text_color(theme.text_muted)
                .cursor_pointer()
                .hover(|h| h.bg(theme.bg_input).text_color(theme.text))
                .tooltip(crate::widgets::tooltip(tip))
        };
        let over = AppSettings::get(cx).commands_over;
        let head = div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(2.0))
            .child(crate::chrome::section_header(TITLE, &theme))
            .child(div().flex_1())
            .when(!locked && self.tab == PanelTab::Snippets, |d| {
                d.child(
                    tool("snippet-add", "New snippet")
                        .child("+")
                        .on_click(cx.listener(|this, _, _, cx| this.open_editor(None, None, cx))),
                )
            })
            .child(
                tool(
                    "commands-pin",
                    if over {
                        "Keep it beside the terminal"
                    } else {
                        "Let it slide over the terminal instead of taking room from it"
                    },
                )
                .when(!over, |d| d.bg(theme.accent_soft))
                .child(crate::icons::icon(
                    crate::icons::PIN,
                    14.0,
                    if over { theme.text_muted } else { theme.accent },
                ))
                .on_click(cx.listener(|_, _, _, cx| {
                    AppSettings::update(cx, |s| s.commands_over = !s.commands_over);
                    cx.notify();
                })),
            )
            .child(
                tool("commands-close", "Close the panel")
                    .child("\u{bb}")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(crate::ToggleSnippets), cx)
                    }),
            );

        let mut body = div()
            .id("commands-list")
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let mut foot = None;
        if locked && self.tab != PanelTab::History {
            body = body.child(caption(
                theme.strings.get("vault_locked", false).to_string(),
                &theme,
            ));
        } else if self.tab == PanelTab::Snippets {
            body = body.children(self.snippets_list(shown, hidden, searching, &theme, cx));
            foot = self.send_to(&theme, cx);
        } else if self.tab == PanelTab::Scripts {
            if scripts.is_empty() {
                body = body.child(caption(
                    if any_script {
                        "No script matches."
                    } else {
                        "No scripts yet. Add yours on the Scripts page."
                    },
                    &theme,
                ));
            }
            let runs = crate::run_books::all_runs(&self.data, cx);
            for s in &scripts {
                body = body.child(self.script_row(s, &runs, cx, &theme));
            }
            // Editing, importing and folders of hosts are on the page (#18).
            foot = Some(
                div().child(
                    div()
                        .id("snippets-open-scripts")
                        .text_size(px(11.5))
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .child("Open Scripts page")
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(crate::OpenScripts), cx)
                        }),
                ),
            );
        }
        let history = self.tab == PanelTab::History;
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
            .child(head)
            .child(tabs)
            .child(self.query.clone())
            .when(history, |d| d.child(self.history.clone()))
            .when(!history, |d| d.child(body))
            .children(foot)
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
    }
}
