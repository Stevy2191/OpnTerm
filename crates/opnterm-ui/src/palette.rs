// SPDX-License-Identifier: GPL-3.0-or-later
//! The command palette (the search hosts key: Cmd+K, Ctrl+Shift+K on
//! Linux): one box over open tabs, hosts, snippets, pages and actions.
//! Up and Down move, Enter opens, Esc closes. The search is the web
//! page's (`opnterm_core::palette`); the window makes the entries and acts
//! on the one picked ([`PalettePick`]).
//!
//! A split's new pane shows the same list to choose what goes in it
//! ([`Palette::in_pane`], #133).

use gpui::{
    App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render,
    ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window, anchored, div,
    prelude::FluentBuilder, px,
};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::model::Snippet;
use opnterm_core::palette::{Entry, Kind, search};
use opnterm_core::quick::{QuickTarget, parse_loose};
use opnterm_core::tabs::TabId;

use crate::dialogs::Dismissed;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{backdrop, modal_panel};

/// The most lines shown.
const MAX: usize = 50;

/// What an entry opens.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteTarget {
    Tab(TabId),
    /// A shell on this computer.
    Local,
    Host(WorkspaceId, HostId),
    Snippet(Snippet),
    Dashboard,
    Server,
    Discovery,
    Nmap,
    Scripts,
    Runs,
    Settings,
    NewHost,
    ImportSshConfig,
    /// An OpnTerm file, or another app's export.
    Import,
    /// Pick a serial port and open a console on it.
    Serial,
    Lock,
    /// Quick connect to an address (typed, or a recent one).
    Quick(QuickTarget),
    /// Forget the recent connections.
    ClearRecents,
}

/// The entry picked; the palette closes itself, a pane's picker stays
/// until what was picked takes its place.
pub struct PalettePick {
    pub target: PaletteTarget,
    /// Picked with Cmd/Ctrl+Enter: in a split.
    pub split: bool,
}

pub struct Palette {
    entries: Vec<Entry<PaletteTarget>>,
    field: Entity<TextField>,
    at: usize,
    scroll: ScrollHandle,
    /// In a split's new pane, not a dialog.
    in_pane: bool,
    /// Under the tab row's +, here, not in the middle of the window.
    under: Option<Point<Pixels>>,
    _sub: Subscription,
}

impl EventEmitter<Dismissed> for Palette {}
impl EventEmitter<PalettePick> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Palette {
    pub fn new(entries: Vec<Entry<PaletteTarget>>, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            TextField::new("", cx).placeholder("Hosts, tabs, snippets, or user@host\u{2026}")
        });
        let sub = cx.subscribe(&field, Self::field_event);
        Palette {
            entries,
            field,
            at: 0,
            scroll: ScrollHandle::new(),
            in_pane: false,
            under: None,
            _sub: sub,
        }
    }

    /// The tab row's +: a small list under the pointer at `at`. `entries`
    /// stay in their order until something is typed.
    pub fn new_tab(
        entries: Vec<Entry<PaletteTarget>>,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut me = Self::new(entries, cx);
        me.under = Some(at);
        me.field = cx.new(|cx| TextField::new("", cx).placeholder("Host or user@host\u{2026}"));
        me._sub = cx.subscribe(&me.field, Self::field_event);
        me
    }

    /// The picker of a split's new pane: `entries` stay in their order
    /// until something is typed.
    pub fn in_pane(entries: Vec<Entry<PaletteTarget>>, cx: &mut Context<Self>) -> Self {
        let mut me = Self::new(entries, cx);
        me.in_pane = true;
        me.field = {
            let field = cx.new(|cx| {
                TextField::new("", cx)
                    .placeholder("What goes here: a host, an open tab, or user@host\u{2026}")
            });
            me._sub = cx.subscribe(&field, Self::field_event);
            field
        };
        me
    }

    fn field_event(&mut self, _: Entity<TextField>, ev: &TextFieldEvent, cx: &mut Context<Self>) {
        match ev {
            TextFieldEvent::Submit => self.pick(self.at, false, cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {
                self.at = 0;
                cx.notify();
            }
        }
    }

    /// The lines shown. An empty box lists the recent connections first;
    /// a typed address adds "Connect to \u{2026}" last, so a saved host
    /// that matches (even a bare word) is listed above it.
    fn found(&self, cx: &App) -> Vec<Entry<PaletteTarget>> {
        let text = self.field.read(cx).text().trim().to_string();
        let mut v: Vec<Entry<PaletteTarget>> = search(&self.entries, &text, MAX)
            .into_iter()
            .cloned()
            .collect();
        if text.is_empty() && (self.in_pane || self.under.is_some()) {
            return v;
        }
        if text.is_empty() {
            // Recents, then "Clear", then the rest, each in its order.
            let rank = |e: &Entry<PaletteTarget>| match (e.kind, &e.target) {
                (Kind::Recent, _) => 0,
                (_, PaletteTarget::ClearRecents) => 1,
                _ => 2,
            };
            v.sort_by_key(rank);
            return v;
        }
        if let Some(t) = parse_loose(&text)
            && !v
                .iter()
                .any(|e| e.kind == Kind::Recent && e.title == t.text())
        {
            v.push(Entry {
                kind: Kind::Connect,
                title: format!("Connect to {}", t.text()),
                detail: "A new terminal in this workspace".into(),
                target: PaletteTarget::Quick(t),
            });
        }
        v
    }

    fn pick(&mut self, i: usize, split: bool, cx: &mut Context<Self>) {
        let Some(target) = self.found(cx).get(i).map(|e| e.target.clone()) else {
            return;
        };
        // The pick goes first: Dismissed closes the modal, which drops the
        // palette, and GPUI drops a dropped entity's listeners before it
        // delivers events still queued, so a pick sent after it was lost.
        cx.emit(PalettePick { target, split });
        if !self.in_pane {
            cx.emit(Dismissed);
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let n = self.found(cx).len();
        if n > 0 {
            self.at = (self.at as isize + by).rem_euclid(n as isize) as usize;
            self.scroll.scroll_to_item(self.at);
            cx.notify();
        }
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let found: Vec<(usize, &'static str, String, String)> = self
            .found(cx)
            .into_iter()
            .enumerate()
            .map(|(i, e)| (i, e.kind.label(), e.title.clone(), e.detail.clone()))
            .collect();
        let empty = found.is_empty();
        let at = self.at;
        let mut list = div()
            .id("palette-list")
            .flex()
            .flex_col()
            // A steady height: the dialog is centred, so a list that
            // shrank as you typed made it jump.
            .when(!self.in_pane && self.under.is_none(), |d| d.h(px(420.0)))
            .when(self.under.is_some(), |d| d.max_h(px(380.0)))
            .when(self.in_pane, |d| d.flex_1().min_h_0())
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(px(4.0));
        for (i, kind, title, detail) in found {
            list = list.child(
                div()
                    .id(("palette-item", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .when(i == at, |d| d.bg(theme.accent_soft))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.at != i {
                            this.at = i;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        this.pick(i, e.modifiers().secondary(cx), cx)
                    }))
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(kind.to_uppercase()),
                    )
                    .child(div().flex_shrink_0().whitespace_nowrap().child(title))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(detail),
                    ),
            );
        }
        let keys = cx.listener(|this, e: &KeyDownEvent, _, cx| {
            match e.keystroke.key.as_str() {
                "down" => this.step(1, cx),
                "up" => this.step(-1, cx),
                "enter" if e.keystroke.modifiers.secondary(cx) && !this.in_pane => {
                    this.pick(this.at, true, cx)
                }
                _ => return,
            }
            cx.stop_propagation();
        });
        let nothing = empty.then(|| {
            div()
                .px(px(16.0))
                .pb(px(12.0))
                .text_color(theme.text_muted)
                .child("Nothing matches.")
        });
        let hint = |text: &'static str| {
            div()
                .flex_shrink_0()
                .px(px(16.0))
                .py(px(8.0))
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .child(text)
        };
        if self.in_pane {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .min_w_0()
                .min_h_0()
                .items_center()
                .bg(theme.bg)
                .font_family(theme.ui_font.clone())
                .text_size(theme.ui_size)
                .text_color(theme.text)
                .capture_key_down(keys)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .max_w(px(620.0))
                        .child(div().p(px(12.0)).child(self.field.clone()))
                        .child(list)
                        .children(nothing)
                        .child(hint("Enter opens it here \u{b7} Esc closes this pane")),
                )
                .into_any_element();
        }
        if let Some(at) = self.under {
            let panel = modal_panel(400.0, &theme)
                .rounded(px(10.0))
                .occlude()
                .capture_key_down(keys)
                .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(Dismissed)))
                .child(div().p(px(8.0)).child(self.field.clone()))
                .child(list)
                .children(nothing);
            return div()
                .absolute()
                .inset_0()
                .occlude()
                .child(anchored().position(at).snap_to_window().child(panel))
                .into_any_element();
        }
        backdrop()
            .child(
                modal_panel(620.0, &theme)
                    .capture_key_down(keys)
                    .child(div().p(px(12.0)).child(self.field.clone()))
                    .child(list)
                    .children(nothing)
                    .child(hint(if cfg!(target_os = "macos") {
                        "Enter opens it \u{b7} \u{2318}Enter opens it in a split"
                    } else {
                        "Enter opens it \u{b7} Ctrl+Enter opens it in a split"
                    })),
            )
            .into_any_element()
    }
}
