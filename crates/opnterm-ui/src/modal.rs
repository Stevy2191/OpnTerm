// SPDX-License-Identifier: GPL-3.0-or-later
//! The window's modal stack: editors, dialogs and connection prompts, the
//! newest on top. A modal closes itself by emitting [`Dismissed`].

use gpui::{
    AnyView, App, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, div,
};

use crate::dialogs::Dismissed;

/// A view that can be shown in the [`ModalLayer`].
pub trait ModalView: Render + EventEmitter<Dismissed> + Focusable {}
impl<V: Render + EventEmitter<Dismissed> + Focusable> ModalView for V {}

/// Emitted when the last modal closed, so the window can refocus its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModalsClosed;

struct Entry {
    id: EntityId,
    view: AnyView,
    focus: Box<dyn Fn(&App) -> FocusHandle>,
    _sub: Subscription,
}

#[derive(Default)]
pub struct ModalLayer {
    stack: Vec<Entry>,
    needs_focus: bool,
}

impl EventEmitter<ModalsClosed> for ModalLayer {}

impl ModalLayer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `view` on top and gives it keyboard focus.
    pub fn show<V: ModalView>(&mut self, view: Entity<V>, cx: &mut Context<Self>) {
        let id = view.entity_id();
        let sub = cx.subscribe(&view, move |this: &mut Self, _, _: &Dismissed, cx| {
            this.close(id, cx);
        });
        let weak = view.downgrade();
        self.stack.push(Entry {
            id,
            view: view.into(),
            focus: Box::new(move |cx| {
                weak.upgrade()
                    .map(|v| v.focus_handle(cx))
                    .unwrap_or_else(|| cx.focus_handle())
            }),
            _sub: sub,
        });
        self.needs_focus = true;
        cx.notify();
    }

    /// Closes the modal with entity `id` (and nothing else).
    pub fn close(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let before = self.stack.len();
        self.stack.retain(|e| e.id != id);
        if self.stack.len() != before {
            if self.stack.is_empty() {
                cx.emit(ModalsClosed);
            } else {
                self.needs_focus = true;
            }
            cx.notify();
        }
    }

    /// Closes every modal (the vault was locked).
    pub fn close_all(&mut self, cx: &mut Context<Self>) {
        if !self.stack.is_empty() {
            self.stack.clear();
            cx.emit(ModalsClosed);
            cx.notify();
        }
    }

    pub fn is_open(&self) -> bool {
        !self.stack.is_empty()
    }
}

impl Render for ModalLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_focus {
            self.needs_focus = false;
            if let Some(top) = self.stack.last() {
                (top.focus)(cx).focus(window, cx);
            }
        }
        if self.stack.is_empty() {
            return div();
        }
        div()
            .absolute()
            .inset_0()
            .children(self.stack.iter().map(|e| e.view.clone()))
    }
}
