// SPDX-License-Identifier: GPL-3.0-or-later
//! A text field: typing, selection with the mouse (click, drag,
//! double-click a word, triple-click all, shift-click) and the keyboard
//! (shift/⌥/⌘ with the arrows, ⌘A), copy, cut, paste, and masking.
//! Editing logic is [`LineEdit`] in `opnterm-state`.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, HighlightStyle, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point,
    Render, SharedString, Styled, StyledText, TextLayout, UTF16Selection, Window, canvas, div,
    fill, point, prelude::*, px, size,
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

/// One rendered run of the field's text: the char index it starts at, its
/// layout (for mapping a click to a position) and the text it shows.
struct Shown {
    start: usize,
    layout: TextLayout,
    text: SharedString,
}

/// Colours for a code field's text: byte ranges, in order and not
/// overlapping.
pub type Colors = Rc<dyn Fn(&str) -> Vec<(std::ops::Range<usize>, gpui::Hsla)>>;

/// The keyboard just moved with Tab: the field it reaches selects its text,
/// so that typing replaces it.
#[derive(Default)]
struct Tabbed(bool);

impl gpui::Global for Tabbed {}

/// Moves the keyboard to the next field (`back`: the one before).
pub fn tab(back: bool, window: &mut Window, cx: &mut App) {
    if back {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    cx.set_global(Tabbed(true));
}

pub struct TextField {
    /// It had the keyboard when it was last drawn.
    had_focus: bool,
    edit: LineEdit,
    /// Code (#18): colours for the text; tabs are kept.
    colors: Option<Colors>,
    /// The text runs of the last render, in order.
    shown: Rc<RefCell<Vec<Shown>>>,
    /// A mouse drag is selecting.
    dragging: bool,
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
            had_focus: false,
            edit: LineEdit::new(text),
            colors: None,
            shown: Rc::default(),
            dragging: false,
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

    /// A multi-line, monospace field for code: keeps tabs and colours
    /// the text with `colors`. It draws no box and grows with its text: it
    /// belongs in a box that scrolls.
    pub fn code(mut self, colors: Colors) -> Self {
        self.multiline = true;
        self.mono = true;
        self.edit = LineEdit::code(self.edit.text());
        self.colors = Some(colors);
        self
    }

    /// Changes a code field's colours (another language).
    pub fn set_colors(&mut self, colors: Colors, cx: &mut Context<Self>) {
        self.colors = Some(colors);
        cx.notify();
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

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    /// Selects all the text.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.edit.select_all();
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    /// The char index under `pos`, from the last render's layout.
    fn index_at(&self, pos: Point<Pixels>) -> usize {
        let shown = self.shown.borrow();
        let Some(last) = shown.last() else {
            return 0;
        };
        // Single-line: the run left of the caret if the click is on it,
        // else the one right of it. Multiline has one run.
        let run = shown
            .iter()
            .find(|s| pos.x <= s.layout.bounds().right())
            .unwrap_or(last);
        let mut p = pos;
        if !self.multiline {
            // Clicks above or below the text (the field's padding) land on
            // its line, not at its start or end.
            p.y = run.layout.bounds().center().y;
        }
        let byte = match run.layout.index_for_position(p) {
            Ok(i) | Err(i) => i,
        };
        run.start + LineEdit::char_index(&run.text, byte)
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.stop_propagation();
        if !self.enabled {
            return;
        }
        let at = self.index_at(e.position);
        match e.click_count {
            2 => self.edit.select_word_at(at),
            n if n >= 3 => self.edit.select_all(),
            _ => self.edit.move_to(at, e.modifiers.shift),
        }
        self.dragging = e.click_count == 1;
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging || e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let at = self.index_at(e.position);
        if at != self.edit.cursor() {
            self.edit.move_to(at, true);
            cx.notify();
        }
    }

    fn copy_selection(&self, cx: &mut Context<Self>) -> bool {
        let sel = self.edit.selected_text();
        if self.masked || sel.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(sel.to_string()));
        true
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let Some(k) = crate::typed_key::meant(&e.keystroke) else {
            return;
        };
        let m = &k.modifiers;
        let shift = m.shift;
        // ⌘ on macOS, Ctrl elsewhere.
        if m.secondary(cx) {
            match k.key.as_str() {
                "v" => {
                    if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        self.edit.insert(&t);
                        self.changed(cx);
                    }
                }
                "c" => {
                    self.copy_selection(cx);
                }
                "x" => {
                    if self.copy_selection(cx) {
                        self.edit.backspace();
                        self.changed(cx);
                    }
                }
                "a" => self.edit.select_all(),
                "left" => self.edit.move_home(shift),
                "right" => self.edit.move_end(shift),
                "up" => self.edit.move_to(0, shift),
                "down" => self.edit.move_to(self.edit.len(), shift),
                "backspace" => {
                    self.edit.delete_to_start();
                    self.changed(cx);
                }
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if m.control || m.platform {
            return;
        }
        // ⌥ moves and deletes by word.
        let word = m.alt;
        match k.key.as_str() {
            "backspace" if word => {
                self.edit.delete_word_back();
                self.changed(cx);
            }
            "backspace" => {
                self.edit.backspace();
                self.changed(cx);
            }
            "delete" => {
                self.edit.delete();
                self.changed(cx);
            }
            "left" => self.edit.move_left(shift, word),
            "right" => self.edit.move_right(shift, word),
            "home" | "up" if !self.multiline => self.edit.move_to(0, shift),
            "end" | "down" if !self.multiline => self.edit.move_to(self.edit.len(), shift),
            "up" => self.edit.move_up(shift),
            "down" => self.edit.move_down(shift),
            "home" => self.edit.move_home(shift),
            "end" => self.edit.move_end(shift),
            "enter" if self.multiline => {
                self.edit.insert("\n");
                self.changed(cx);
            }
            "enter" => cx.emit(TextFieldEvent::Submit),
            "escape" => cx.emit(TextFieldEvent::Cancel),
            "tab" => tab(shift, window, cx),
            _ => match k.key_char.as_deref() {
                Some(t) if !t.is_empty() && !t.chars().any(char::is_control) => {
                    // In place of an accent that waited for it, if any.
                    self.edit.finish_composing(t);
                    self.changed(cx);
                }
                _ => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }
}

/// Text the system hands over apart from key presses (#146). Positions are
/// counted in UTF-16, as the systems do.
impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if self.masked {
            return None;
        }
        let (a, b) = self.edit.chars_of(&range);
        *adjusted = Some(self.edit.utf16_of(a, b));
        let text = self.edit.text().chars();
        Some(text.skip(a).take(b - a).collect())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let at = self.edit.cursor();
        let (a, b) = self.edit.selection().unwrap_or((at, at));
        Some(UTF16Selection {
            range: self.edit.utf16_of(a, b),
            reversed: a < b && at == a,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.edit.composing().map(|(a, b)| self.edit.utf16_of(a, b))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.edit.composing().is_some() {
            self.edit.keep_composed();
            self.changed(cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.enabled {
            return;
        }
        let text = crate::typed_key::handed_over(text).unwrap_or_default();
        if self.edit.composing().is_some() {
            self.edit.finish_composing(text);
        } else {
            if let Some(r) = range {
                let (a, b) = self.edit.chars_of(&r);
                self.edit.move_to(a, false);
                self.edit.move_to(b, true);
            } else if text.is_empty() {
                return;
            }
            self.edit.insert(text);
        }
        self.changed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.enabled {
            self.edit.compose(text);
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.enabled
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let tabbed =
            focused && !self.had_focus && std::mem::take(&mut cx.default_global::<Tabbed>().0);
        if tabbed && !self.multiline {
            self.edit.select_all();
        }
        self.had_focus = focused;
        let theme = Theme::get(cx);
        let shown_text: String = if self.masked {
            "\u{2022}".repeat(self.edit.len())
        } else if self.colors.is_some() {
            // A tab shows as one space: the same chars and bytes.
            self.edit.text().replace('\t', " ")
        } else {
            self.edit.text().to_string()
        };
        let colors: Vec<(std::ops::Range<usize>, HighlightStyle)> = match &self.colors {
            Some(f) if self.multiline && !self.masked => f(self.edit.text())
                .into_iter()
                .map(|(r, c)| {
                    (
                        r,
                        HighlightStyle {
                            color: Some(c),
                            ..HighlightStyle::default()
                        },
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        // The selection, highlighted only while the field has the keyboard.
        let selection = self.edit.selection().filter(|_| focused);
        let highlight = HighlightStyle {
            background_color: Some(theme.accent.opacity(0.35)),
            ..HighlightStyle::default()
        };
        let mut runs: Vec<Shown> = Vec::new();
        let shown_len = shown_text.len();
        // A run of `text` starting at char `start`, with the part of the
        // selection inside it highlighted.
        let mut run = |text: String, start: usize| -> StyledText {
            let len = text.chars().count();
            let mut st = StyledText::new(text.clone());
            let mut sel = None;
            if let Some((a, b)) = selection {
                let (a, b) = (a.max(start), b.min(start + len));
                if a < b {
                    let byte = |c: usize| {
                        text.char_indices()
                            .nth(c - start)
                            .map_or(text.len(), |(i, _)| i)
                    };
                    sel = Some(byte(a)..byte(b));
                }
            }
            // Colours only apply to the whole text (code is multi-line: one
            // run from char 0).
            let spans = if start == 0 && text.len() == shown_len {
                merge_highlights(&colors, sel.map(|r| (r, highlight)))
            } else {
                sel.map(|r| vec![(r, highlight)]).unwrap_or_default()
            };
            if !spans.is_empty() {
                st = st.with_highlights(spans);
            }
            runs.push(Shown {
                start,
                layout: st.layout().clone(),
                text: text.into(),
            });
            st
        };
        let empty = self.edit.is_empty();
        // The caret is drawn over a zero-width spot, so text around it
        // does not shift when it hides (while text is selected).
        let caret = div()
            .relative()
            .flex_shrink_0()
            .w(px(0.0))
            .h(px(16.0))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(-0.75))
                    .w(px(1.5))
                    .h_full()
                    .bg(theme.accent)
                    .when(!focused || selection.is_some(), |d| d.invisible()),
            );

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
            // The caret is painted where the cursor really is, from the text's
            // own layout (works with line breaks and wrapped lines).
            let cursor_byte = shown_text
                .char_indices()
                .nth(self.edit.cursor())
                .map_or(shown_text.len(), |(i, _)| i);
            let text = run(shown_text, 0);
            let layout = text.layout().clone();
            let show_caret = focused && selection.is_none();
            let color = theme.accent;
            div()
                .relative()
                .flex()
                .flex_col()
                .min_w_0()
                .w_full()
                .child(text)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            if !show_caret {
                                return;
                            }
                            if let Some(p) = layout.position_for_index(cursor_byte) {
                                let h = layout.line_height();
                                window.paint_quad(fill(
                                    Bounds::new(point(p.x - px(0.75), p.y), size(px(1.5), h)),
                                    color,
                                ));
                            }
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
        } else {
            let cursor = self.edit.cursor();
            let split = shown_text
                .char_indices()
                .nth(cursor)
                .map_or(shown_text.len(), |(i, _)| i);
            let (before, after) = shown_text.split_at(split);
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap();
            if !before.is_empty() {
                row = row.child(div().flex_shrink_0().child(run(before.to_string(), 0)));
            }
            row = row.child(caret);
            if !after.is_empty() {
                row = row.child(div().child(run(after.to_string(), cursor)));
            }
            row
        };
        *self.shown.borrow_mut() = runs;
        let code = self.colors.is_some();
        // Composed text and text other programs type (#146).
        let (field, focus) = (cx.entity(), self.focus.clone());
        let input = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, field), cx);
            },
        )
        .absolute()
        .inset_0();

        div()
            .id("text-field")
            .track_focus(&self.focus)
            .key_context("TextField")
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dragging = false),
            )
            .cursor(if self.enabled {
                CursorStyle::IBeam
            } else {
                CursorStyle::Arrow
            })
            .flex()
            .w_full()
            .min_w_0()
            .when(code, |d| d.min_h_full().items_start())
            .when(self.multiline && !code, |d| {
                d.h(px(96.0)).items_start().py(px(6.0))
            })
            .when(!self.multiline, |d| d.h(px(34.0)).items_center())
            .overflow_hidden()
            .when(!code, |d| {
                d.px(px(10.0))
                    .rounded(px(7.0))
                    .bg(theme.bg_input)
                    .border_1()
                    .border_color(if focused { theme.accent } else { theme.border })
            })
            .text_color(theme.text)
            .when(self.mono, |d| {
                d.font_family(theme.mono_font.clone()).text_size(px(12.5))
            })
            .when(!self.enabled, |d| d.opacity(0.5))
            .relative()
            .child(input)
            .child(content)
    }
}

/// `spans` (in order, not overlapping) with the selection's highlight laid
/// over them, still in order and not overlapping.
fn merge_highlights(
    spans: &[(std::ops::Range<usize>, HighlightStyle)],
    selection: Option<(std::ops::Range<usize>, HighlightStyle)>,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let Some((sel, sel_style)) = selection else {
        return spans.to_vec();
    };
    let mut out = Vec::new();
    // Splits a span at the selection's edges.
    let mut pos = sel.start;
    for (r, st) in spans {
        if r.end <= sel.start || r.start >= sel.end {
            if r.start >= sel.end && pos < sel.end {
                out.push((pos..sel.end, sel_style));
                pos = sel.end;
            }
            out.push((r.clone(), *st));
            continue;
        }
        if r.start < sel.start {
            out.push((r.start..sel.start, *st));
        }
        let (a, b) = (r.start.max(sel.start), r.end.min(sel.end));
        if pos < a {
            out.push((pos..a, sel_style));
        }
        out.push((
            a..b,
            HighlightStyle {
                background_color: sel_style.background_color,
                ..*st
            },
        ));
        pos = b;
        if r.end > sel.end {
            out.push((sel.end..r.end, *st));
        }
    }
    if pos < sel.end {
        out.push((pos..sel.end, sel_style));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_over_colours() {
        let c = HighlightStyle {
            color: Some(gpui::red()),
            ..HighlightStyle::default()
        };
        let s = HighlightStyle {
            background_color: Some(gpui::blue()),
            ..HighlightStyle::default()
        };
        let both = HighlightStyle {
            color: Some(gpui::red()),
            background_color: Some(gpui::blue()),
            ..HighlightStyle::default()
        };
        let got = merge_highlights(&[(0..4, c), (6..8, c), (10..12, c)], Some((2..7, s)));
        assert_eq!(
            got,
            vec![
                (0..2, c),
                (2..4, both),
                (4..6, s),
                (6..7, both),
                (7..8, c),
                (10..12, c)
            ]
        );
        // A selection after every colour.
        assert_eq!(
            merge_highlights(&[(0..2, c)], Some((5..6, s))),
            vec![(0..2, c), (5..6, s)]
        );
        assert_eq!(merge_highlights(&[], Some((1..3, s))), vec![(1..3, s)]);
    }
}
