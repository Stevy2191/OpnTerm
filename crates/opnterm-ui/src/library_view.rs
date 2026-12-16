// SPDX-License-Identifier: GPL-3.0-or-later
//! The library tab (mockup `ToolScripts`): Scripts, Snippets and Run history
//! in one tab, switched in place. Each part is the view it always was
//! (`ScriptsView`, `RunsView`) or, for Snippets, a list that manages the
//! workspace's snippets (the panel beside the terminals still sends them).

use gpui::{
    AppContext, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::Snippet;
use opnterm_state::{AppData, placeholders, preview_lines};

use crate::dialogs::ConfirmDialog;
use crate::modal::ModalLayer;
use crate::runs_view::{RunsEvent, RunsView};
use crate::scripts_view::ScriptsView;
use crate::snippet_dialogs::SnippetDialog;
use crate::snippets_panel::SnippetsPanel;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, caption, segment, segments};

/// The three parts of the library tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryPart {
    Scripts,
    Snippets,
    History,
}

impl LibraryPart {
    const ALL: [(LibraryPart, &'static str); 3] = [
        (LibraryPart::Scripts, "Scripts"),
        (LibraryPart::Snippets, "Snippets"),
        (LibraryPart::History, "Run history"),
    ];
}

/// What the library tab asks of the window (the run history's Run again).
pub enum LibraryEvent {
    Runs(RunsEvent),
}

pub struct LibraryView {
    part: LibraryPart,
    scripts: Entity<ScriptsView>,
    snippets: Entity<SnippetsList>,
    runs: Entity<RunsView>,
    _sub: gpui::Subscription,
}

impl EventEmitter<LibraryEvent> for LibraryView {}

impl LibraryView {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: Option<WorkspaceId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let scripts = cx.new(|cx| ScriptsView::new(data.clone(), modals.clone(), workspace, cx));
        let snippets = cx.new(|cx| SnippetsList::new(data.clone(), modals.clone(), workspace, cx));
        let runs = cx.new(|cx| RunsView::new(data, modals, cx));
        let sub = cx.subscribe(&runs, |_, _, ev: &RunsEvent, cx| {
            cx.emit(LibraryEvent::Runs(ev.clone()))
        });
        LibraryView {
            part: LibraryPart::Scripts,
            scripts,
            snippets,
            runs,
            _sub: sub,
        }
    }

    /// Shows one part ("Run history" from the Runs command).
    pub fn show(&mut self, part: LibraryPart, cx: &mut Context<Self>) {
        self.part = part;
        cx.notify();
    }

    pub fn part(&self) -> LibraryPart {
        self.part
    }
}

impl Render for LibraryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut tabs = segments(&theme).flex_none();
        for (i, (part, label)) in LibraryPart::ALL.into_iter().enumerate() {
            tabs = tabs.child(
                segment(("library-part", i), label, self.part == part, true, &theme)
                    .flex_none()
                    .on_click(cx.listener(move |this, _, _, cx| this.show(part, cx))),
            );
        }
        let body = match self.part {
            LibraryPart::Scripts => self.scripts.clone().into_any_element(),
            LibraryPart::Snippets => self.snippets.clone().into_any_element(),
            LibraryPart::History => self.runs.clone().into_any_element(),
        };
        div()
            .id("library-tab")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .items_center()
                    .px(px(14.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(tabs),
            )
            .child(div().flex().flex_1().min_h_0().child(body))
    }
}

/// The Snippets part: every snippet of a workspace, with New, Edit,
/// Duplicate and Delete.
pub struct SnippetsList {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workspace: Option<WorkspaceId>,
}

impl SnippetsList {
    fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: Option<WorkspaceId>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        SnippetsList {
            data,
            modals,
            workspace,
        }
    }

    fn workspace(&self, cx: &gpui::App) -> Option<WorkspaceId> {
        let data = self.data.read(cx);
        self.workspace.filter(|w| data.is_unlocked(*w)).or_else(|| {
            data.workspaces()
                .iter()
                .find(|w| data.is_unlocked(w.id))
                .map(|w| w.id)
        })
    }

    fn edit(&mut self, existing: Option<Snippet>, copy: Option<Snippet>, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace(cx) else { return };
        let data = self.data.clone();
        let profiles = SnippetsPanel::profile_choices(cx);
        let view =
            cx.new(|cx| SnippetDialog::new(data, ws, existing, copy, profiles, None, None, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn delete(&mut self, s: Snippet, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let label = Theme::get(cx).strings.get("delete", false).to_string();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Delete \u{201c}{}\u{201d}?", s.name),
                "The snippet is removed from this workspace.",
                label,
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
}

impl Render for SnippetsList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let ws = self.workspace(cx);
        let all: Vec<Snippet> = ws
            .map(|w| self.data.read(cx).snippets(w).to_vec())
            .unwrap_or_default();
        let mut list = div()
            .id("library-snippets")
            .flex()
            .flex_col()
            .gap(px(8.0))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if ws.is_none() {
            list = list.child(caption("Unlock a workspace to see its snippets.", &theme));
        } else if all.is_empty() {
            list = list.child(caption(
                "No snippets yet. Use + New to save a command you send often.",
                &theme,
            ));
        }
        for (i, s) in all.into_iter().enumerate() {
            let preview = preview_lines(&s.body, 2).join("  ");
            let vars = placeholders(&s.body);
            let (e, d, x) = (s.clone(), s.clone(), s.clone());
            list = list.child(
                crate::chrome::card(&theme)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(s.name.clone()),
                            )
                            .child(
                                button(
                                    ("snip-edit", i),
                                    "Edit\u{2026}",
                                    ButtonKind::Secondary,
                                    &theme,
                                )
                                .h(px(26.0))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.edit(Some(e.clone()), None, cx),
                                )),
                            )
                            .child(
                                button(
                                    ("snip-dup", i),
                                    "Duplicate\u{2026}",
                                    ButtonKind::Secondary,
                                    &theme,
                                )
                                .h(px(26.0))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.edit(None, Some(d.clone()), cx),
                                )),
                            )
                            .child(
                                button(("snip-del", i), "Delete", ButtonKind::Danger, &theme)
                                    .h(px(26.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete(x.clone(), cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(preview),
                    )
                    .when(!vars.is_empty(), |d| {
                        d.child(caption(
                            format!(
                                "Asks for {}",
                                vars.iter()
                                    .map(|v| format!("{{{v}}}"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            &theme,
                        ))
                    }),
            );
        }
        div()
            .id("snippets-library")
            .size_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(crate::chrome::section_header("Snippets", &theme))
                    .child(div().flex_1())
                    .child(
                        button("snippets-new", "+ New", ButtonKind::Secondary, &theme)
                            .h(px(28.0))
                            .on_click(cx.listener(|this, _, _, cx| this.edit(None, None, cx))),
                    ),
            )
            .child(list)
    }
}
