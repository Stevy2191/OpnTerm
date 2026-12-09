// SPDX-License-Identifier: GPL-3.0-or-later
//! The split-pane area. Each pane shows its active tab's terminal, or a
//! placeholder (the tab's title, or why it could not start) until one exists.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    RenderOnce, SharedString, Styled, Window, div, prelude::*, px, relative,
};
use opnterm_state::{Layout, SplitDir, TabId, TabKind, Workbench};

use crate::files::FilesView;
use crate::terminal_view::TerminalView;
use crate::theme::{Theme, metrics as m};

/// Terminal and Files views by tab, and messages for tabs that have none.
#[derive(Clone, Default)]
pub struct PaneContent {
    pub terminals: HashMap<TabId, Entity<TerminalView>>,
    pub files: HashMap<TabId, Entity<FilesView>>,
    pub tmux: HashMap<TabId, Entity<crate::tmux_view::TmuxView>>,
    /// Services tabs (#107).
    pub services: HashMap<TabId, Entity<crate::services_view::ServicesView>>,
    /// Docker tabs (#106).
    pub docker: HashMap<TabId, Entity<crate::docker_view::DockerView>>,
    pub messages: HashMap<TabId, String>,
    /// The window's Dashboard (shown by its Dashboard tab).
    pub dashboard: Option<Entity<crate::dashboard::DashboardView>>,
    /// Metrics tabs' pages by tab.
    pub metrics: HashMap<TabId, Entity<crate::metrics_page::MetricsView>>,
    /// The Discovery tab's view (one per window), by tab.
    pub discovery: HashMap<TabId, Entity<crate::discovery::DiscoveryView>>,
    /// The Server tab's view (one per window), by tab (#86).
    pub server: HashMap<TabId, Entity<crate::workspace_settings::WorkspacesPane>>,
    /// The Scripts tab's view (one per window), by tab (#18).
    pub scripts: HashMap<TabId, Entity<crate::scripts_view::ScriptsView>>,
    /// The Runs tab's view (one per window), by tab (#19).
    pub runs: HashMap<TabId, Entity<crate::runs_view::RunsView>>,
}

/// Renders a [`Workbench`] layout: splits with 1 px dividers, and panes.
#[derive(IntoElement)]
pub struct PaneView {
    workbench: Entity<Workbench>,
    content: Rc<PaneContent>,
}

impl PaneView {
    pub fn new(workbench: Entity<Workbench>, content: Rc<PaneContent>) -> Self {
        PaneView { workbench, content }
    }
}

struct Ctx<'a> {
    wb: &'a Workbench,
    entity: &'a Entity<Workbench>,
    theme: &'a Theme,
    split: bool,
    content: &'a PaneContent,
}

fn render_layout(l: &Layout, cx: &Ctx) -> AnyElement {
    match l {
        Layout::Split { dir, ratio, a, b } => {
            let first = div().flex().min_w_0().min_h_0().flex_shrink_0();
            let first = match dir {
                SplitDir::Horizontal => first.h_full().w(relative(*ratio)),
                SplitDir::Vertical => first.w_full().h(relative(*ratio)),
            };
            let divider = div().flex_shrink_0().bg(cx.theme.border);
            let divider = match dir {
                SplitDir::Horizontal => divider.h_full().w(px(m::DIVIDER)),
                SplitDir::Vertical => divider.w_full().h(px(m::DIVIDER)),
            };
            let container = div().flex().size_full().min_w_0().min_h_0();
            let container = match dir {
                SplitDir::Horizontal => container.flex_row(),
                SplitDir::Vertical => container.flex_col(),
            };
            container
                .child(first.child(render_layout(a, cx)))
                .child(divider)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(render_layout(b, cx)),
                )
                .into_any_element()
        }
        Layout::Pane { id, active, .. } => {
            let pane = *id;
            let focused = cx.wb.focused() == pane;
            let terminal = active.and_then(|t| cx.content.terminals.get(&t)).cloned();
            let files = active.and_then(|t| cx.content.files.get(&t)).cloned();
            let tmux = active
                .and_then(|t| cx.content.tmux.get(&t))
                .cloned()
                .map(|v| v.into_any_element());
            let services = active
                .and_then(|t| cx.content.services.get(&t))
                .cloned()
                .map(|v| v.into_any_element());
            let docker = active
                .and_then(|t| cx.content.docker.get(&t))
                .cloned()
                .map(|v| v.into_any_element());
            let tmux = tmux.or(services).or(docker);
            let dashboard = active
                .filter(|t| cx.wb.tab(*t).is_some_and(|t| t.kind == TabKind::Dashboard))
                .and(cx.content.dashboard.clone());
            let title: SharedString = active
                .and_then(|t| {
                    cx.content
                        .messages
                        .get(&t)
                        .cloned()
                        .or_else(|| cx.wb.tab(t).map(|t| t.title.clone()))
                })
                .unwrap_or_default()
                .into();
            let entity = cx.entity.clone();
            let theme = cx.theme;
            let pane_div = div()
                .id(("pane", pane.0))
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .bg(theme.bg)
                .font_family(theme.mono_font.clone())
                .text_size(theme.mono_size)
                .text_color(if focused {
                    theme.text
                } else {
                    theme.text_muted
                })
                .when(cx.split, |d| {
                    d.border_1().border_color(if focused {
                        theme.accent_soft
                    } else {
                        gpui::transparent_black()
                    })
                })
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    entity.update(cx, |w, cx| {
                        if w.focused() != pane {
                            w.focus(pane);
                            cx.notify();
                        }
                    });
                });
            let metrics = active.and_then(|t| cx.content.metrics.get(&t)).cloned();
            if let Some(view) = active.and_then(|t| cx.content.server.get(&t)).cloned() {
                return pane_div
                    .min_w_0()
                    .min_h_0()
                    .items_stretch()
                    .justify_start()
                    .font_family(theme.ui_font.clone())
                    .text_size(theme.ui_size)
                    .bg(theme.bg_panel)
                    .child(
                        div()
                            .id("server-page")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .px(px(28.0))
                            .py(px(20.0))
                            .child(
                                div()
                                    .max_w(px(900.0))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(20.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .pb(px(6.0))
                                            .child("Server"),
                                    )
                                    .child(view),
                            ),
                    )
                    .into_any_element();
            }
            if let Some(view) = active.and_then(|t| cx.content.scripts.get(&t)).cloned() {
                return pane_div
                    .min_w_0()
                    .min_h_0()
                    .items_stretch()
                    .justify_start()
                    .font_family(theme.ui_font.clone())
                    .text_size(theme.ui_size)
                    .child(view)
                    .into_any_element();
            }
            if let Some(view) = active.and_then(|t| cx.content.runs.get(&t)).cloned() {
                return pane_div
                    .min_w_0()
                    .min_h_0()
                    .items_stretch()
                    .justify_start()
                    .font_family(theme.ui_font.clone())
                    .text_size(theme.ui_size)
                    .child(view)
                    .into_any_element();
            }
            if let Some(view) = active.and_then(|t| cx.content.discovery.get(&t)).cloned() {
                return pane_div
                    .min_w_0()
                    .min_h_0()
                    .items_stretch()
                    .justify_start()
                    .font_family(theme.ui_font.clone())
                    .text_size(theme.ui_size)
                    .child(view)
                    .into_any_element();
            }
            if let Some(view) = metrics {
                return pane_div
                    .min_w_0()
                    .min_h_0()
                    .items_stretch()
                    .justify_start()
                    .font_family(theme.ui_font.clone())
                    .text_size(theme.ui_size)
                    .child(view)
                    .into_any_element();
            }
            if let Some(view) = dashboard {
                return pane_div
                    .min_w_0()
                    .min_h_0()
                    .items_stretch()
                    .justify_start()
                    .font_family(theme.ui_font.clone())
                    .text_size(theme.ui_size)
                    .child(view)
                    .into_any_element();
            }
            match (terminal, files) {
                (Some(view), _) => {
                    pane_div
                        .min_w_0()
                        .min_h_0()
                        .child(crate::chrome::terminal_frame(
                            view.into_any_element(),
                            theme,
                        ))
                }
                (None, Some(view)) => pane_div
                    .min_w_0()
                    .min_h_0()
                    .font_family(theme.ui_font.clone())
                    .text_size(theme.ui_size)
                    .child(view),
                (None, None) => match tmux {
                    Some(view) => pane_div
                        .min_w_0()
                        .min_h_0()
                        .font_family(theme.ui_font.clone())
                        .text_size(theme.ui_size)
                        .child(view),
                    None => pane_div.child(title),
                },
            }
            .into_any_element()
        }
    }
}

impl RenderOnce for PaneView {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx);
        let wb = self.workbench.read(cx);
        let ctx = Ctx {
            wb,
            entity: &self.workbench,
            theme,
            split: matches!(wb.layout(), Layout::Split { .. }),
            content: &self.content,
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(theme.bg)
            .child(render_layout(wb.layout(), &ctx))
    }
}
