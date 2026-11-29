// SPDX-License-Identifier: GPL-3.0-or-later
//! A minimal text field: typing, cursor keys, paste, masking. Editing
//! logic is [`LineEdit`] in `opnterm-state`.

use gpui::{
    App, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::*, px,
};
use opnterm_state::LineEdit;

use crate::theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFieldEvent {
    /// The text changed.
    Changed,
    /// Enter was pressed (single-line fields).
    Submit,
    /// Escape was pressed.
    Cancel,
}

pub struct TextField {
    edit: LineEdit,
    focus: FocusHandle,
    placeholder: SharedString,
    masked: bool,
    mono: bool,
    multiline: bool,
    enabled: bool,
}

impl EventEmitter<TextFieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    pub fn new(text: &str, cx: &mut Context<Self>) -> Self {
        TextField {
            edit: LineEdit::new(text),
            focus: cx.focus_handle().tab_stop(true),
            placeholder: SharedString::default(),
            masked: false,
            mono: false,
            multiline: false,
            enabled: true,
        }
    }

    pub fn placeholder(mut self, p: impl Into<SharedString>) -> Self {
        self.placeholder = p.into();
        self
    }

    /// Shows dots instead of the text (passwords).
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    /// Monospace text (addresses, ports, keys).
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    /// Keeps line breaks; Enter inserts one.
    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self.edit = LineEdit::multiline(self.edit.text());
        self
    }

    pub fn text(&self) -> &str {
        self.edit.text()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.edit.text() != text {
            self.edit.set(text);
            cx.notify();
        }
    }

    pub fn set_placeholder(&mut self, p: impl Into<SharedString>, cx: &mut Context<Self>) {
        let p = p.into();
        if self.placeholder != p {
            self.placeholder = p;
            cx.notify();
        }
    }

    /// Shows or hides the text (a password's "Show" toggle).
    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        if self.masked != masked {
            self.masked = masked;
            cx.notify();
        }
    }

    pub fn is_masked(&self) -> bool {
        self.masked
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window) {
        self.focus.focus(window);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let k = &e.keystroke;
        let m = &k.modifiers;
        if m.secondary() {
            match k.key.as_str() {
                "v" => {
                    if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        self.edit.insert(&t);
                        self.changed(cx);
                    }
                    cx.stop_propagation();
                }
                "c" | "x" if !self.masked => {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.edit.text().into()));
                    if k.key == "x" {
                        self.edit.set("");
                        self.changed(cx);
                    }
                    cx.stop_propagation();
                }
                "a" => {
                    self.edit.home();
                    cx.notify();
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }
        if m.control || m.platform {
            return;
        }
        match k.key.as_str() {
            "backspace" => {
                self.edit.backspace();
                self.changed(cx);
            }
            "delete" => {
                self.edit.delete();
                self.changed(cx);
            }
            "left" => self.edit.left(),
            "right" => self.edit.right(),
            "home" | "up" if !self.multiline => self.edit.home(),
            "end" | "down" if !self.multiline => self.edit.end(),
            "home" => self.edit.home(),
            "end" => self.edit.end(),
            "enter" if self.multiline => {
                self.edit.insert("\n");
                self.changed(cx);
            }
            "enter" => cx.emit(TextFieldEvent::Submit),
            "escape" => cx.emit(TextFieldEvent::Cancel),
            "tab" => {
                if m.shift {
                    window.focus_prev();
                } else {
                    window.focus_next();
                }
            }
            _ => match k.key_char.as_deref() {
                Some(t) if !t.is_empty() && !t.chars().any(char::is_control) => {
                    self.edit.insert(t);
                    self.changed(cx);
                }
                _ => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let focused = self.focus.is_focused(window);
        let shown = |s: &str| -> SharedString {
            if self.masked {
                "\u{2022}".repeat(s.chars().count()).into()
            } else {
                s.to_string().into()
            }
        };
        let (before, after) = self.edit.split();
        let empty = self.edit.text().is_empty();
        let caret = div()
            .flex_shrink_0()
            .w(px(1.5))
            .h(px(16.0))
            .bg(theme.accent)
            .when(!focused, |d| d.invisible());

        let content = if empty {
            div()
                .flex()
                .flex_row()
                .items_center()
                .min_w_0()
                .child(caret)
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(self.placeholder.clone()),
                )
        } else if self.multiline {
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(div().child(shown(self.edit.text())))
                .child(caret)
        } else {
            div()
                .flex()
                .flex_row()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(div().flex_shrink_0().child(shown(before)))
                .child(caret)
                .child(div().child(shown(after)))
        };

        let focus = self.focus.clone();
        div()
            .id("text-field")
            .track_focus(&self.focus)
            .key_context("TextField")
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                focus.focus(window);
                cx.stop_propagation();
            })
            .cursor(if self.enabled {
                CursorStyle::IBeam
            } else {
                CursorStyle::Arrow
            })
            .flex()
            .w_full()
            .min_w_0()
            .when(self.multiline, |d| d.h(px(96.0)).items_start().py(px(6.0)))
            .when(!self.multiline, |d| d.h(px(34.0)).items_center())
            .overflow_hidden()
            .px(px(10.0))
            .rounded(px(7.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(if focused { theme.accent } else { theme.border })
            .text_color(theme.text)
            .when(self.mono, |d| {
                d.font_family(theme.mono_font.clone()).text_size(px(12.5))
            })
            .when(!self.enabled, |d| d.opacity(0.5))
            .child(content)
    }
}
