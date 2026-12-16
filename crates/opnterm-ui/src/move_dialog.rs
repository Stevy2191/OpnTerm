// SPDX-License-Identifier: GPL-3.0-or-later
//! Move to workspace (#88): a host or folder (with everything in it) goes
//! to another unlocked workspace, then is deleted here, so it lives in one
//! place. Also "Move from Local" in a server workspace's settings.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use opnterm_core::export::Selection;
use opnterm_core::ids::WorkspaceId;
use opnterm_state::AppData;

use crate::dialogs::Dismissed;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, backdrop, button, error_text, modal_footer, modal_panel};

pub struct MoveDialog {
    data: Entity<AppData>,
    source: WorkspaceId,
    selection: Selection,
    title: SharedString,
    /// The workspaces it can go to, by name.
    targets: Vec<(WorkspaceId, String)>,
    error: Option<String>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for MoveDialog {}

impl Focusable for MoveDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MoveDialog {
    /// Moving `selection` (everything when empty) of `source`, named
    /// `what` in the title ("“web”", "everything").
    pub fn new(
        data: Entity<AppData>,
        source: WorkspaceId,
        selection: Selection,
        what: &str,
        cx: &mut Context<Self>,
    ) -> Self {
        let targets = {
            let d = data.read(cx);
            d.workspaces()
                .iter()
                .filter(|w| w.id != source && d.is_unlocked(w.id))
                .map(|w| (w.id, w.name.clone()))
                .collect()
        };
        MoveDialog {
            data,
            source,
            selection,
            title: format!("Move {what} to\u{2026}").into(),
            targets,
            error: None,
            focus: cx.focus_handle(),
        }
    }

    fn go(&mut self, target: WorkspaceId, cx: &mut Context<Self>) {
        let (source, selection) = (self.source, self.selection.clone());
        // The target's Host defaults may differ: the server learns the scope
        // of the hosts it keeps, as after a Host settings save.
        let before = crate::level2_dialogs::scopes_before(&self.data, target, cx);
        let r = self.data.update(cx, |d, cx| {
            let r = d.move_to(source, target, &selection, None);
            cx.notify();
            r
        });
        match r {
            Ok(_) => {
                crate::level2_dialogs::push_changed_scopes(&self.data, target, before, cx);
                cx.emit(Dismissed)
            }
            Err(e) => {
                self.error = Some(e.to_string());
                cx.notify();
            }
        }
    }
}

impl Render for MoveDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut list = div().flex().flex_col().gap(px(6.0));
        for (i, (id, name)) in self.targets.clone().into_iter().enumerate() {
            list = list.child(
                div()
                    .id(("move-target", i))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_panel)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.accent_soft))
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().child(name))
                    // A choice, not a field: say what clicking does.
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.accent)
                            .child("Move here \u{2192}"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.go(id, cx))),
            );
        }
        let none = self.targets.is_empty().then(|| {
            div()
                .text_color(theme.text_muted)
                .child("No other workspace is unlocked. Unlock or add one first.")
        });
        backdrop().child(
            modal_panel(420.0, &theme)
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
                        .child(div().text_color(theme.text_muted).child(
                            "Its credentials and host keys are copied with it, and it is \
                             deleted here once it is there. The credentials and snippets here \
                             are kept.",
                        ))
                        .child(list)
                        .children(none)
                        .children(self.error.clone().map(|e| error_text(e, &theme))),
                )
                .child(
                    modal_footer(&theme).child(div().flex_1()).child(
                        button("cancel", "Cancel", ButtonKind::Secondary, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    ),
                ),
        )
    }
}
