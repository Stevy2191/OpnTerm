// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page: builds an nmap command and asks the window to run it.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement, Render,
    Styled, Window, div,
};
use opnterm_state::AppData;

use crate::modal::ModalLayer;

pub enum NmapEvent {}

pub struct NmapView {
    _data: Entity<AppData>,
    _modals: Entity<ModalLayer>,
    focus: FocusHandle,
}

impl EventEmitter<NmapEvent> for NmapView {}

impl Focusable for NmapView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NmapView {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        NmapView {
            _data: data,
            _modals: modals,
            focus: cx.focus_handle(),
        }
    }

    pub fn set_target(&mut self, _target: String, cx: &mut Context<Self>) {
        cx.notify();
    }
}

impl Render for NmapView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child("Nmap")
    }
}
