// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor tab (#157): one file of a host, opened from Files and saved
//! back over the same connection. The text itself (undo, find, line ends)
//! is `opnterm_core::code_text`; this draws the lines in view and turns
//! keys and the mouse into changes.

use std::ops::Range;
use std::rc::Rc;
use std::time::SystemTime;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, DispatchPhase,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font,
    FontFeatures, Hsla, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, ScrollEvent, ShapedLine, SharedString, Subscription,
    TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, anchored, canvas, deferred, div,
    fill, point, prelude::*, px, size,
};
use opnterm_core::code_lang::CodeLang;
use opnterm_core::code_text::{CodeText, Drawn, EDITOR_MAX_BYTES, Pos, next_match};
use opnterm_core::files::{FileEntry, mode_text, remote_parent};
use opnterm_core::root_file::{NEEDS_SUDO_TEXT, WRONG_SUDO_TEXT, is_denied};
use opnterm_core::scripts::{ScriptEncoding, Token};
use opnterm_state::{FileStamp, clock_text, remote_changed, stamp_of};

use crate::dialogs::{Choice, ChoiceDialog, ConfirmDialog};
use crate::files::{OpenedFile, RemoteFs, close_if_last};
use crate::modal::ModalLayer;
use crate::settings::AppSettings;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, disabled, tooltip};

const LINE_HEIGHT: f32 = 1.5;
/// Space above the first line and below the last.
const PAD_Y: f32 = 8.0;
/// Between the line numbers and the text.
const GUTTER_GAP: f32 = 18.0;
const SCROLL_ZONE: f32 = 14.0;
const SCROLL_WIDTH: f32 = 8.0;
/// Below this width the undo and redo buttons go.
const NARROW: f32 = 560.0;
const MAC: bool = cfg!(target_os = "macos");

/// What the editor asks of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    /// It may have unsaved changes now, or none any more.
    Changed,
    /// Saved, and the tab was to close then.
    Close,
    /// Sign in again (the connection dropped).
    Reconnect,
}

/// What the view last drew, for the mouse and for scrolling.
struct Shown {
    bounds: Bounds<Pixels>,
    /// Where column 0 is drawn, scrolled sideways.
    text_x: Pixels,
    line_h: Pixels,
    first: usize,
    rows: Vec<(Drawn, ShapedLine)>,
    /// The scroll bar's thumb, when there is more than fits.
    thumb: Option<Bounds<Pixels>>,
    max_top: f64,
}

struct Paint {
    quads: Vec<(Bounds<Pixels>, Hsla)>,
    numbers: Vec<(Point<Pixels>, ShapedLine)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    caret: Option<Bounds<Pixels>>,
    text_area: Bounds<Pixels>,
    thumb: Option<Bounds<Pixels>>,
    line_h: Pixels,
}

struct Find {
    field: Entity<TextField>,
    /// The matches, and the text's version and query they are of.
    found: Vec<(Pos, Pos)>,
    of: Option<(u64, String)>,
    _sub: Subscription,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    More,
    Text,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Drag {
    Text,
    /// The scroll bar, held this far below the thumb's top.
    Bar(Pixels),
}

pub struct EditorView {
    host_name: String,
    path: String,
    remote: Option<Rc<dyn RemoteFs>>,
    modals: Entity<ModalLayer>,
    text: CodeText,
    lang: CodeLang,
    /// The file on the host when opened or last saved.
    entry: FileEntry,
    stamp: FileStamp,
    /// Saving or loading, as shown.
    busy: Option<&'static str>,
    /// "Saved 14:02".
    saved: Option<String>,
    error: Option<String>,
    close_when_saved: bool,
    /// The last save broke off, so the file on the host may be cut short by
    /// it: that is no one else's change.
    broke_off: bool,
    find: Option<Find>,
    menu: Option<(Menu, Point<Pixels>)>,
    /// The first line in view (with its part above the edge) and how far
    /// the text is scrolled sideways.
    top: f64,
    left: Pixels,
    /// Scroll to the cursor at the next draw.
    reveal: bool,
    drag: Option<Drag>,
    shown: Option<Shown>,
    focus: FocusHandle,
}

impl EventEmitter<EditorEvent> for EditorView {}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EditorView {
    /// An editor for a file that was read ([`OpenedFile`]) and is text.
    pub fn new(
        host_name: String,
        file: OpenedFile,
        remote: Rc<dyn RemoteFs>,
        modals: Entity<ModalLayer>,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = CodeText::from_bytes(&file.bytes).unwrap_or_else(|_| CodeText::new(""));
        EditorView {
            lang: CodeLang::detect(&file.path, &head_of(&text)),
            host_name,
            path: file.path,
            remote: Some(remote),
            modals,
            text,
            stamp: stamp_of(&file.entry),
            entry: file.entry,
            busy: None,
            saved: file.sudo.then(|| "Opened with sudo".into()),
            error: None,
            close_when_saved: false,
            broke_off: false,
            find: None,
            menu: None,
            top: 0.0,
            left: px(0.0),
            reveal: false,
            drag: None,
            shown: None,
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn name(&self) -> &str {
        name_of(&self.path)
    }

    pub fn is_unsaved(&self) -> bool {
        self.text.is_unsaved()
    }

    /// The tab is closing: ends the connection if no other tab uses it.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.remote.take() {
            close_if_last(r, cx);
        }
    }

    /// Signed in again: saves what was not saved yet.
    pub fn reconnected(&mut self, remote: Rc<dyn RemoteFs>, cx: &mut Context<Self>) {
        self.remote = Some(remote);
        self.busy = None;
        self.error = None;
        self.save(false, cx);
        cx.notify();
    }

    pub fn reconnect_failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.busy = None;
        self.error = Some(why);
        cx.notify();
    }

    // ----- saving and loading -----

    /// Saves, then asks the window to close the tab ([`EditorEvent::Close`]).
    pub fn save_and_close(&mut self, cx: &mut Context<Self>) {
        self.close_when_saved = true;
        self.save(false, cx);
    }

    /// Saves; asks first when the file changed on the host, unless `force`.
    fn save(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        if !self.text.is_unsaved() {
            if std::mem::take(&mut self.close_when_saved) {
                cx.emit(EditorEvent::Close);
            }
            return;
        }
        let Some(fs) = self.remote.clone() else {
            self.fail("Not connected.".into(), cx);
            return;
        };
        self.busy = Some("Saving\u{2026}");
        self.error = None;
        cx.notify();
        let this = cx.weak_entity();
        fs.stat(
            self.path.clone(),
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| match r {
                    Ok(e) if !force && !v.broke_off && remote_changed(v.stamp, stamp_of(&e)) => {
                        v.busy = None;
                        v.ask_changed(cx);
                    }
                    // Deleted on the host: saving puts it back. Any other
                    // error shows again when writing.
                    _ => v.write(cx),
                });
            }),
        );
    }

    /// The user saves: the tab stays open.
    fn save_only(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_none() {
            self.close_when_saved = false;
            self.save(false, cx);
        }
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        let Some(fs) = self.remote.clone() else {
            self.fail("Not connected.".into(), cx);
            return;
        };
        let version = self.text.version();
        let this = cx.weak_entity();
        fs.write_file(
            self.path.clone(),
            self.text.to_bytes(),
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| match r {
                    Ok(f) => {
                        v.busy = None;
                        v.broke_off = false;
                        v.stamp = stamp_of(&f.entry);
                        v.entry = f.entry;
                        v.text.set_saved(version);
                        let how = if f.sudo { " with sudo" } else { "" };
                        v.saved = Some(format!("Saved{how} {}", clock_text(SystemTime::now())));
                        cx.emit(EditorEvent::Changed);
                        if v.close_when_saved {
                            // What was typed meanwhile is saved too.
                            v.save(false, cx);
                        }
                        cx.notify();
                    }
                    Err(e) => {
                        let started = !is_denied(&e)
                            && !e.starts_with("Could not create")
                            && e != NEEDS_SUDO_TEXT
                            && e != WRONG_SUDO_TEXT;
                        v.broke_off |= started;
                        let why = if e.contains("session closed") {
                            format!(
                                "Not saved: the connection to {} was lost. Your changes are still here.",
                                v.host_name
                            )
                        } else {
                            format!("Not saved. {e}")
                        };
                        v.fail(why, cx)
                    }
                });
            }),
        );
    }

    fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.busy = None;
        self.close_when_saved = false;
        self.error = Some(why);
        cx.notify();
    }

    fn ask_changed(&mut self, cx: &mut Context<Self>) {
        let title = format!(
            "\u{201c}{}\u{201d} changed on {}",
            self.name(),
            self.host_name
        );
        let (load, save, stop) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let view = cx.new(|cx| {
            ChoiceDialog::new(
                title,
                "Someone changed this file since you opened it. Saving replaces their change.",
                vec![
                    Choice::new("Load theirs", ButtonKind::Secondary, move |cx| {
                        let _ = load.update(cx, |v, cx| {
                            v.close_when_saved = false;
                            v.load(cx);
                        });
                    }),
                    Choice::new("Save mine", ButtonKind::Danger, move |cx| {
                        let _ = save.update(cx, |v, cx| v.save(true, cx));
                    }),
                ],
                cx,
            )
            .on_cancel(move |cx| {
                let _ = stop.update(cx, |v, _| v.close_when_saved = false);
            })
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
        cx.notify();
    }

    /// "Reload from the host": asks first when changes would be lost.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.text.is_unsaved() {
            self.load(cx);
            return;
        }
        let this = cx.weak_entity();
        let title = format!("Reload \u{201c}{}\u{201d}?", self.name());
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                "Your unsaved changes are lost.",
                "Reload",
                move |cx| {
                    this.update(cx, |v, cx| v.load(cx))
                        .map_err(|_| "The tab is closed.".to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Reads the file again in place of the text here.
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(fs) = self.remote.clone().filter(|_| self.busy.is_none()) else {
            return;
        };
        self.busy = Some("Loading\u{2026}");
        self.error = None;
        cx.notify();
        // Typed while it loads: those changes were not meant to go.
        let version = self.text.version();
        let this = cx.weak_entity();
        fs.read_file(
            self.path.clone(),
            EDITOR_MAX_BYTES,
            cx,
            Box::new(move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.busy = None;
                    if v.text.version() != version {
                        return v.fail("Not reloaded: the text was changed meanwhile.".into(), cx);
                    }
                    let f = match r {
                        Ok(f) => f,
                        Err(e) => return v.fail(format!("Could not load the file: {e}"), cx),
                    };
                    match CodeText::from_bytes(&f.bytes) {
                        Ok(t) => {
                            let at = v.text.cursor();
                            v.text = t;
                            v.text.move_to(at, false);
                            v.broke_off = false;
                            v.stamp = stamp_of(&f.entry);
                            v.entry = f.entry;
                            v.saved = Some(format!("Loaded {}", clock_text(SystemTime::now())));
                            if let Some(find) = &mut v.find {
                                find.of = None;
                            }
                            cx.emit(EditorEvent::Changed);
                            cx.notify();
                        }
                        Err(why) => v.fail(format!("{}.", why.text(v.name()).0), cx),
                    }
                });
            }),
        );
    }

    // ----- editing -----

    /// After a change or a move: shows the cursor and tells the window.
    fn moved(&mut self, cx: &mut Context<Self>) {
        self.reveal = true;
        self.menu = None;
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let t = self.text.selected_text();
        if t.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(t));
        true
    }

    fn cut(&mut self, cx: &mut Context<Self>) {
        if self.copy(cx) {
            self.text.delete(false);
        }
        self.moved(cx);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.text.paste(&t);
        }
        self.moved(cx);
    }

    /// Keys that work in the text and in the find field.
    fn command_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if !m.secondary(cx) || m.alt {
            return;
        }
        match e.keystroke.key.as_str() {
            "s" if !m.shift => self.save_only(cx),
            "f" if !m.shift => self.open_find(window, cx),
            "g" => self.go_to_match(m.shift, cx),
            "z" if m.shift => {
                self.text.redo();
                self.moved(cx);
            }
            "z" => {
                self.text.undo();
                self.moved(cx);
            }
            "y" if !MAC => {
                self.text.redo();
                self.moved(cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(k) = crate::typed_key::meant(&e.keystroke) else {
            return;
        };
        let m = &k.modifiers;
        let shift = m.shift;
        let page = self.page_lines();
        let t = &mut self.text;
        if m.secondary(cx) && !m.alt {
            match k.key.as_str() {
                "a" if !shift => t.select_all(),
                "c" if !shift => {
                    self.copy(cx);
                    cx.stop_propagation();
                    return;
                }
                "x" if !shift => self.cut(cx),
                "v" if !shift => self.paste(cx),
                // Ctrl moves by word, ⌘ to the line's ends.
                "left" if MAC => t.move_home(shift),
                "right" if MAC => t.move_end(shift),
                "left" => t.move_left(shift, true),
                "right" => t.move_right(shift, true),
                "home" | "up" => t.move_to(Pos::default(), shift),
                "end" | "down" => t.move_to(t.end(), shift),
                "backspace" if MAC => t.delete_to_start(),
                "backspace" => t.backspace(true),
                "delete" => t.delete(true),
                _ => return,
            }
        } else if m.control || m.platform {
            return;
        } else {
            let word = m.alt;
            match k.key.as_str() {
                "backspace" => t.backspace(word),
                "delete" => t.delete(word),
                "left" => t.move_left(shift, word),
                "right" => t.move_right(shift, word),
                "up" if !word => t.move_lines(-1, shift),
                "down" if !word => t.move_lines(1, shift),
                "pageup" => t.move_lines(-page, shift),
                "pagedown" => t.move_lines(page, shift),
                "home" => t.move_home(shift),
                "end" => t.move_end(shift),
                "enter" => t.new_line(),
                "tab" if shift => t.outdent(),
                "tab" => t.indent(),
                "escape" if self.menu.is_some() => self.menu = None,
                "escape" if self.find.is_some() => self.find = None,
                _ => match k.key_char.as_deref() {
                    Some(c) if !c.is_empty() && !c.chars().any(char::is_control) => {
                        // In place of an accent that waited for it, if any.
                        t.finish_composing(c);
                    }
                    _ => return,
                },
            }
        }
        cx.stop_propagation();
        self.moved(cx);
    }

    fn page_lines(&self) -> isize {
        self.shown.as_ref().map_or(20, |s| {
            ((s.bounds.size.height / s.line_h) as isize - 1).max(1)
        })
    }

    // ----- find -----

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = Some(self.text.selected_text())
            .filter(|t| !t.is_empty() && t.len() < 200 && !t.contains('\n'));
        if self.find.is_none() {
            let field = cx.new(|cx| TextField::new("", cx).placeholder("Find").mono());
            let sub = cx.subscribe_in(&field, window, |this, _, ev, window, cx| match ev {
                TextFieldEvent::Submit => this.go_to_match(false, cx),
                TextFieldEvent::Cancel => this.close_find(window, cx),
                TextFieldEvent::Changed => this.query_changed(cx),
            });
            self.find = Some(Find {
                field,
                found: Vec::new(),
                of: None,
                _sub: sub,
            });
        }
        let Some(find) = &self.find else { return };
        find.field.update(cx, |f, cx| {
            if let Some(t) = &selected {
                f.set_text(t, cx);
            }
            f.select_all(cx);
        });
        find.field.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Brings the list of matches up to date.
    fn refresh_find(&mut self, cx: &App) {
        let Some(find) = &mut self.find else { return };
        let of = (self.text.version(), find.field.read(cx).text().to_string());
        if find.of.as_ref() != Some(&of) {
            find.found = self.text.find(&of.1);
            find.of = Some(of);
        }
    }

    /// Goes to the first match from the start of the selection, so typing
    /// on keeps the same one.
    fn query_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_find(cx);
        let from = self.text.selection().map_or(self.text.cursor(), |(a, _)| a);
        self.select_match(from, false, cx);
    }

    fn go_to_match(&mut self, back: bool, cx: &mut Context<Self>) {
        self.refresh_find(cx);
        let from = match self.text.selection() {
            Some((a, _)) if back => a,
            Some((_, b)) => b,
            None => self.text.cursor(),
        };
        self.select_match(from, back, cx);
    }

    fn select_match(&mut self, from: Pos, back: bool, cx: &mut Context<Self>) {
        if let Some(find) = &self.find
            && let Some(i) = next_match(&find.found, from, back)
        {
            let (a, b) = find.found[i];
            self.text.select(a, b);
            self.reveal = true;
        }
        cx.notify();
    }

    fn found_text(&self) -> String {
        let Some(find) = &self.find else {
            return String::new();
        };
        let n = find.found.len();
        let empty = find.of.as_ref().is_none_or(|(_, q)| q.is_empty());
        let at = self
            .text
            .selection()
            .and_then(|s| find.found.binary_search(&s).ok());
        match (n, at) {
            _ if empty => String::new(),
            (0, _) => "Not found".into(),
            (n, Some(i)) => format!("{} of {n}", i + 1),
            (n, None) => format!("{n} found"),
        }
    }

    // ----- mouse -----

    fn pos_at(&self, p: Point<Pixels>) -> Pos {
        let Some(s) = &self.shown else {
            return Pos::default();
        };
        let y = f64::from(f32::from(p.y - s.bounds.top()) - PAD_Y);
        let line = (self.top + y / f64::from(f32::from(s.line_h))).floor();
        if line < 0.0 {
            return Pos::default();
        }
        let line = line as usize;
        if line >= self.text.lines().len() {
            return self.text.end();
        }
        let byte = match line.checked_sub(s.first).and_then(|i| s.rows.get(i)) {
            Some((drawn, shaped)) => drawn.byte(shaped.closest_index_for_x(p.x - s.text_x)),
            None => 0,
        };
        Pos::new(line, byte)
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.stop_propagation();
        self.menu = None;
        if let Some(s) = &self.shown
            && let Some(thumb) = s.thumb
            && e.position.x >= s.bounds.right() - px(SCROLL_ZONE)
        {
            // On the thumb: held where it is; elsewhere: it jumps there.
            let hold = if thumb.top() <= e.position.y && e.position.y <= thumb.bottom() {
                e.position.y - thumb.top()
            } else {
                thumb.size.height / 2.0
            };
            self.drag = Some(Drag::Bar(hold));
            self.drag_to(e.position, cx);
            return;
        }
        let at = self.pos_at(e.position);
        match e.click_count {
            2 => self.text.select_word_at(at),
            n if n >= 3 => self.text.select_line(at.line),
            _ => {
                self.text.move_to(at, e.modifiers.shift);
                self.drag = Some(Drag::Text);
            }
        }
        cx.notify();
    }

    fn right_click(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let at = self.pos_at(e.position);
        let inside = self
            .text
            .selection()
            .is_some_and(|(a, b)| a <= at && at <= b);
        if !inside {
            self.text.move_to(at, false);
        }
        self.menu = Some((Menu::Text, e.position));
        cx.stop_propagation();
        cx.notify();
    }

    fn drag_to(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            None => return,
            Some(Drag::Text) => {
                let at = self.pos_at(p);
                if at == self.text.cursor() {
                    return;
                }
                self.text.move_to(at, true);
                self.reveal = true;
            }
            Some(Drag::Bar(hold)) => {
                let Some(s) = &self.shown else { return };
                let Some(thumb) = s.thumb else { return };
                let room = f32::from(s.bounds.size.height - thumb.size.height).max(1.0);
                let y = f32::from(p.y - hold - s.bounds.top()).clamp(0.0, room);
                self.top = f64::from(y / room) * s.max_top;
            }
        }
        cx.notify();
    }

    fn wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(s) = &self.shown else { return };
        let d = e.delta.pixel_delta(s.line_h);
        self.top -= f64::from(d.y / s.line_h);
        self.left -= d.x;
        // The next draw keeps both within the text.
        cx.stop_propagation();
        cx.notify();
    }

    // ----- drawing -----

    /// The colours over a line, as runs that cover all of its drawn text.
    fn runs(&self, n: usize, drawn: &Drawn, font: &Font, theme: &Theme) -> Vec<TextRun> {
        let line = &self.text.lines()[n];
        let run = |len: usize, color: Hsla, underline: bool| TextRun {
            len,
            font: font.clone(),
            color,
            background_color: None,
            underline: underline.then_some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(color),
                wavy: false,
            }),
            strikethrough: None,
        };
        if n == self.text.cursor().line
            && let Some((a, b)) = self.text.composing()
        {
            let (a, b) = (drawn.drawn(a), drawn.drawn(b));
            return [(a, false), (b - a, true), (drawn.text.len() - b, false)]
                .into_iter()
                .filter(|(len, _)| *len > 0)
                .map(|(len, u)| run(len, theme.text, u))
                .collect();
        }
        let mut out = Vec::new();
        let mut at = 0;
        for (r, tok) in self.lang.colour(line) {
            let (a, b) = (drawn.drawn(r.start), drawn.drawn(r.end));
            if a < at || b <= a {
                continue;
            }
            if a > at {
                out.push(run(a - at, theme.text, false));
            }
            let c = match tok {
                Token::Comment => theme.text_muted,
                Token::String => theme.success,
                Token::Keyword => theme.accent,
                Token::Variable | Token::Number => theme.warning,
                Token::Param => theme.danger,
            };
            out.push(run(b - a, c, false));
            at = b;
        }
        if drawn.text.len() > at {
            out.push(run(drawn.text.len() - at, theme.text, false));
        }
        out
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> Paint {
        let theme = Theme::get(cx).clone();
        let settings = AppSettings::get(cx);
        let family: SharedString = match &settings.terminal_font {
            Some(f) => f.clone().into(),
            None => theme.mono_font.clone(),
        };
        let font_size = px(settings
            .terminal_size
            .unwrap_or(f32::from(theme.mono_size))
            .clamp(6.0, 40.0));
        let font = Font {
            family,
            features: FontFeatures::disable_ligatures(),
            fallbacks: None,
            weight: Default::default(),
            style: Default::default(),
        };
        let ts = window.text_system().clone();
        let cell = ts
            .advance(ts.resolve_font(&font), font_size, 'm')
            .map(|s| s.width)
            .unwrap_or(font_size * 0.6);
        let line_h = (font_size * LINE_HEIGHT).round();
        let count = self.text.lines().len();
        let digits = count.to_string().len().max(3);
        let gutter = cell * digits as f32 + px(16.0);
        let text_left = bounds.left() + gutter + px(GUTTER_GAP);
        let view_w = (bounds.right() - text_left - px(SCROLL_ZONE)).max(cell);
        let view_h = bounds.size.height - px(PAD_Y);
        let fits = f64::from(view_h / line_h).max(1.0);
        // The last line can go up to the middle of the view.
        let max_top = (count as f64 - fits + fits.min(count as f64) / 2.0).max(0.0);
        let max_top = if count as f64 <= fits { 0.0 } else { max_top };

        let shape = |this: &Self, n: usize| {
            let drawn = Drawn::new(&this.text.lines()[n]);
            let runs = this.runs(n, &drawn, &font, &theme);
            let shaped = ts.shape_line(drawn.text.clone().into(), font_size, &runs, None);
            (drawn, shaped)
        };
        let cursor = self.text.cursor();
        if std::mem::take(&mut self.reveal) {
            let l = cursor.line as f64;
            if l < self.top {
                self.top = l;
            } else if l + 1.0 > self.top + fits {
                self.top = l + 1.0 - fits;
            }
            let (drawn, shaped) = shape(self, cursor.line);
            let x = shaped.x_for_index(drawn.drawn(cursor.byte));
            let margin = (cell * 4.0).min(view_w / 3.0);
            if x < self.left + margin {
                self.left = (x - margin).max(px(0.0));
            } else if x > self.left + view_w - margin {
                self.left = x - view_w + margin;
            }
        }
        self.top = self.top.clamp(0.0, max_top);
        let first = self.top.floor() as usize;
        let last = ((self.top + fits).ceil() as usize + 1).min(count);
        let rows: Vec<_> = (first..last).map(|n| shape(self, n)).collect();
        let longest = self.text.lines().iter().map(String::len).max().unwrap_or(0);
        let widest = rows
            .iter()
            .map(|(_, s)| s.width())
            .fold(cell * longest as f32, Pixels::max);
        self.left = self.left.min(widest + cell * 4.0 - view_w).max(px(0.0));

        let text_x = text_left - self.left;
        let y_of = |n: usize| bounds.top() + px(PAD_Y) + line_h * (n as f64 - self.top) as f32;
        let text_area = Bounds::from_corners(
            point(bounds.left() + gutter + px(GUTTER_GAP / 2.0), bounds.top()),
            bounds.bottom_right(),
        );
        let mut quads = Vec::new();
        let selection = self.text.selection();
        if selection.is_none() {
            quads.push((
                Bounds::new(
                    point(text_area.left(), y_of(cursor.line)),
                    size(text_area.size.width, line_h),
                ),
                theme.text_muted.opacity(0.09),
            ));
        }
        // A range of the text as boxes, one per line in view.
        let mut mark = |a: Pos, b: Pos, color: Hsla| {
            for n in a.line.max(first)..=b.line.min(last.saturating_sub(1)) {
                let (drawn, shaped) = &rows[n - first];
                let x = |byte| text_x + shaped.x_for_index(drawn.drawn(byte));
                let from = if n == a.line { x(a.byte) } else { text_x };
                let to = if n == b.line {
                    x(b.byte)
                } else {
                    // The line's end is selected too.
                    text_x + shaped.width() + cell * 0.5
                };
                if to > from {
                    quads.push((
                        Bounds::from_corners(point(from, y_of(n)), point(to, y_of(n) + line_h)),
                        color,
                    ));
                }
            }
        };
        if let Some(find) = &self.find {
            let from = find.found.partition_point(|(a, _)| a.line < first);
            for (a, b) in find.found[from..].iter().take_while(|(a, _)| a.line < last) {
                mark(*a, *b, theme.warning.opacity(0.3));
            }
        }
        if let Some((a, b)) = selection {
            mark(a, b, theme.accent.opacity(0.3));
        }

        let mut numbers = Vec::new();
        let mut lines = Vec::new();
        for (i, (_, shaped)) in rows.iter().enumerate() {
            let n = first + i;
            let label = (n + 1).to_string();
            let run = TextRun {
                len: label.len(),
                font: font.clone(),
                color: if n == cursor.line {
                    theme.text
                } else {
                    theme.text_muted.opacity(0.7)
                },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let number = ts.shape_line(label.into(), font_size, &[run], None);
            numbers.push((
                point(bounds.left() + gutter - number.width(), y_of(n)),
                number,
            ));
            lines.push((point(text_x, y_of(n)), shaped.clone()));
        }
        let caret =
            (self.focus.is_focused(window) && (first..last).contains(&cursor.line)).then(|| {
                let (drawn, shaped) = &rows[cursor.line - first];
                let x = text_x + shaped.x_for_index(drawn.drawn(cursor.byte));
                Bounds::new(point(x - px(1.0), y_of(cursor.line)), size(px(2.0), line_h))
            });
        let thumb = (max_top > 0.0).then(|| {
            let h = bounds.size.height;
            let part = (fits / (max_top + fits)) as f32;
            let tall = (h * part).max(px(28.0)).min(h);
            Bounds::new(
                point(
                    bounds.right() - px(SCROLL_WIDTH + 2.0),
                    bounds.top() + (h - tall) * (self.top / max_top) as f32,
                ),
                size(px(SCROLL_WIDTH), tall),
            )
        });
        self.shown = Some(Shown {
            bounds,
            text_x,
            line_h,
            first,
            rows,
            thumb,
            max_top,
        });
        Paint {
            quads,
            numbers,
            lines,
            caret,
            text_area,
            thumb,
            line_h,
        }
    }

    fn render_text(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (view, painted) = (cx.entity(), cx.entity());
        canvas(
            move |bounds, window, cx| view.update(cx, |v, cx| v.layout(bounds, window, cx)),
            move |bounds, p: Paint, window, cx| {
                paint(&painted, bounds, p, window, cx);
            },
        )
        .size_full()
    }

    fn render_bar(&self, theme: &Theme, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let unsaved = self.text.is_unsaved();
        let folder = match remote_parent(&self.path) {
            f if f.ends_with('/') => f,
            f => format!("{f}/"),
        };
        let state = match (self.busy, unsaved, &self.saved) {
            (Some(b), ..) => b.to_string(),
            (None, true, _) => "Not saved".into(),
            (None, false, Some(s)) => s.clone(),
            (None, false, None) => String::new(),
        };
        let small = |id: &'static str, label: &'static str, tip: String, on: bool| {
            let b = button(id, label, ButtonKind::Secondary, theme)
                .h(px(28.0))
                .px(px(10.0))
                .tooltip(tooltip(tip));
            if on { b } else { disabled(b) }
        };
        let (undo, redo) = (self.text.can_undo(), self.text.can_redo());
        let key = |mac: &str, other: &str| {
            if MAC {
                mac.to_string()
            } else {
                other.to_string()
            }
        };
        let can_save = unsaved && self.busy.is_none();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.0))
            .h(px(44.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .size(px(8.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .when(unsaved, |d| d.bg(theme.warning)),
            )
            .child(
                div()
                    .id("editor-path")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .font_family(theme.mono_font.clone())
                    .text_size(px(12.5))
                    .tooltip(tooltip(format!("{} on {}", self.path, self.host_name)))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(folder),
                    )
                    .child(div().flex_shrink_0().child(self.name().to_string())),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(state),
            )
            .when(!narrow, |d| {
                d.child(
                    small(
                        "editor-undo",
                        "\u{21b6}",
                        format!("Undo ({})", key("\u{2318}Z", "Ctrl+Z")),
                        undo,
                    )
                    .when(undo, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.text.undo();
                            this.moved(cx);
                        }))
                    }),
                )
                .child(
                    small(
                        "editor-redo",
                        "\u{21b7}",
                        format!("Redo ({})", key("\u{21e7}\u{2318}Z", "Ctrl+Y")),
                        redo,
                    )
                    .when(redo, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.text.redo();
                            this.moved(cx);
                        }))
                    }),
                )
            })
            .child(
                small(
                    "editor-find",
                    "Find",
                    format!("Find in this file ({})", key("\u{2318}F", "Ctrl+F")),
                    true,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.find.is_some() {
                        this.close_find(window, cx);
                    } else {
                        this.open_find(window, cx);
                    }
                })),
            )
            .child({
                let b = button("editor-save", "Save", ButtonKind::Primary, theme)
                    .h(px(28.0))
                    .tooltip(tooltip(format!(
                        "Save on {} ({})",
                        self.host_name,
                        key("\u{2318}S", "Ctrl+S")
                    )));
                if can_save {
                    b.on_click(cx.listener(|this, _, _, cx| this.save_only(cx)))
                } else {
                    disabled(b)
                }
            })
            .child(
                small("editor-more", "\u{22ee}", "More".into(), true).on_click(cx.listener(
                    |this, e: &gpui::ClickEvent, _, cx| {
                        this.menu = Some((Menu::More, e.position()));
                        cx.notify();
                    },
                )),
            )
    }

    fn render_find(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let find = self.find.as_ref()?;
        let small = |id: &'static str, label: &'static str, tip: &'static str| {
            button(id, label, ButtonKind::Secondary, theme)
                .h(px(28.0))
                .px(px(10.0))
                .tooltip(tooltip(tip))
        };
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.bg_panel)
                // Shift+Enter goes back; the field knows only Enter.
                .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    let k = &e.keystroke;
                    let step = match k.key.as_str() {
                        "enter" if k.modifiers.shift => true,
                        "up" => true,
                        "down" => false,
                        _ => return,
                    };
                    cx.stop_propagation();
                    this.go_to_match(step, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .max_w(px(420.0))
                        .child(find.field.clone()),
                )
                .child(
                    div()
                        .min_w(px(64.0))
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .whitespace_nowrap()
                        .child(self.found_text()),
                )
                .child(
                    small("find-prev", "\u{2191}", "Previous (Shift+Enter)")
                        .on_click(cx.listener(|this, _, _, cx| this.go_to_match(true, cx))),
                )
                .child(
                    small("find-next", "\u{2193}", "Next (Enter)")
                        .on_click(cx.listener(|this, _, _, cx| this.go_to_match(false, cx))),
                )
                .child(
                    small("find-close", "\u{00d7}", "Close (Esc)")
                        .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
                ),
        )
    }

    fn render_error(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let why = self.error.clone()?;
        // Signing in again does not help against missing permission.
        let denied = is_denied(&why) || why.contains("sudo");
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .bg(theme.danger_bg)
                .text_size(px(12.5))
                .child(div().flex_1().min_w_0().text_color(theme.danger).child(why))
                .when(!denied, |d| {
                    d.child(
                        button(
                            "editor-reconnect",
                            "Reconnect",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .h(px(28.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.error = None;
                            this.busy = Some("Reconnecting\u{2026}");
                            cx.emit(EditorEvent::Reconnect);
                            cx.notify();
                        })),
                    )
                })
                .when(self.text.is_unsaved(), |d| {
                    d.child(
                        button("editor-retry", "Try again", ButtonKind::Secondary, theme)
                            .h(px(28.0))
                            .on_click(cx.listener(|this, _, _, cx| this.save_only(cx))),
                    )
                })
                .child(
                    button("editor-dismiss", "\u{00d7}", ButtonKind::Ghost, theme)
                        .h(px(28.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.error = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn render_foot(&self, theme: &Theme) -> impl IntoElement {
        let (line, col) = self.text.line_and_column();
        let selected = self.text.selection().map(|_| {
            let n = self.text.selected_text().chars().count();
            format!("{n} selected")
        });
        let encoding = match self.text.encoding() {
            ScriptEncoding::Utf8 => "UTF-8",
            ScriptEncoding::Utf8Bom => "UTF-8 with BOM",
            ScriptEncoding::Utf16Le | ScriptEncoding::Utf16Be => "UTF-16",
        };
        // Without the letter that says it is a file.
        let mode = mode_text(&self.entry);
        let mode = mode.get(1..).unwrap_or("").to_string();
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(16.0))
            .h(px(26.0))
            .px(px(12.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(11.5))
            .text_color(theme.text_muted)
            .child(format!("Line {line}, column {col}"))
            .children(selected)
            .child(div().flex_1())
            .child(self.lang.label())
            .child(encoding)
            .child(self.text.line_ends().label())
            .when(!mode.is_empty(), |d| {
                d.child(div().font_family(theme.mono_font.clone()).child(mode))
            })
    }

    fn render_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (menu, at) = self.menu?;
        type Act = fn(&mut EditorView, &mut Context<EditorView>);
        let selected = self.text.selection().is_some();
        let items: Vec<(&'static str, bool, Act)> = match menu {
            Menu::More => vec![
                ("Reload from the host", self.busy.is_none(), |v, cx| {
                    v.reload(cx)
                }),
                ("Copy path", true, |v, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(v.path.clone()));
                }),
            ],
            Menu::Text => vec![
                ("Cut", selected, |v, cx| v.cut(cx)),
                ("Copy", selected, |v, cx| {
                    v.copy(cx);
                }),
                ("Paste", true, |v, cx| v.paste(cx)),
                ("Select all", true, |v, cx| {
                    v.text.select_all();
                    cx.notify();
                }),
            ],
        };
        let list = div()
            .id("editor-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(170.0))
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
            .children(items.into_iter().map(|(label, on, act)| {
                let d = div()
                    .id(label)
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(5.0))
                    .child(label);
                if on {
                    d.cursor_pointer()
                        .hover(|s| s.bg(theme.accent_soft))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            act(this, cx);
                            cx.notify();
                        }))
                } else {
                    disabled(d)
                }
            }));
        Some(deferred(anchored().position(at).snap_to_window().child(list)).with_priority(1))
    }
}

impl Render for EditorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_find(cx);
        let theme = Theme::get(cx).clone();
        let narrow = self
            .shown
            .as_ref()
            .is_some_and(|s| s.bounds.size.width < px(NARROW));
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(theme.bg)
            .text_color(theme.text)
            .text_size(theme.ui_size)
            .on_key_down(cx.listener(Self::command_key))
            .child(self.render_bar(&theme, narrow, cx))
            .children(self.render_find(&theme, cx))
            .children(self.render_error(&theme, cx))
            .child(
                div()
                    .id("editor-text")
                    .key_context("Editor")
                    .track_focus(&self.focus)
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .cursor(CursorStyle::IBeam)
                    .on_key_down(cx.listener(Self::key_down))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::right_click))
                    .on_scroll(cx.listener(|this, e, _, cx| this.wheel(e, cx)))
                    .child(self.render_text(cx)),
            )
            .child(self.render_foot(&theme))
            .children(self.render_menu(&theme, cx))
    }
}

fn paint(
    view: &Entity<EditorView>,
    bounds: Bounds<Pixels>,
    p: Paint,
    window: &mut Window,
    cx: &mut App,
) {
    let theme = Theme::get(cx).clone();
    let draw = |lines: &[(Point<Pixels>, ShapedLine)], window: &mut Window, cx: &mut App| {
        for (at, line) in lines {
            let _ = line.paint(*at, p.line_h, TextAlign::Left, None, window, cx);
        }
    };
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        draw(&p.numbers, window, cx);
        window.with_content_mask(
            Some(ContentMask {
                bounds: p.text_area,
            }),
            |window| {
                for (b, c) in &p.quads {
                    window.paint_quad(fill(*b, *c));
                }
                draw(&p.lines, window, cx);
                if let Some(c) = p.caret {
                    window.paint_quad(fill(c, theme.accent));
                }
            },
        );
        if let Some(t) = p.thumb {
            window.paint_quad(
                fill(t, theme.text_muted.opacity(0.5)).corner_radii(px(SCROLL_WIDTH / 2.0)),
            );
        }
    });
    let focus = view.read(cx).focus.clone();
    window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
    // Dragging goes on outside the text.
    let v = view.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble && e.pressed_button == Some(MouseButton::Left) {
            v.update(cx, |v, cx| v.drag_to(e.position, cx));
        }
    });
    let v = view.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble {
            v.update(cx, |v, _| v.drag = None);
        }
    });
}

/// Text the system hands over apart from key presses. It is told of the
/// cursor's line only, in UTF-16 places.
impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let line = self.cursor_line();
        let (a, b) = (byte_of(line, range.start), byte_of(line, range.end));
        *adjusted = Some(utf16_of(line, a)..utf16_of(line, b));
        Some(line.get(a..b)?.to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let at = self.text.cursor();
        let (a, b) = self
            .text
            .selection()
            .filter(|(a, b)| a.line == b.line)
            .unwrap_or((at, at));
        let line = self.cursor_line();
        Some(UTF16Selection {
            range: utf16_of(line, a.byte)..utf16_of(line, b.byte),
            reversed: a < b && at == a,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let line = self.cursor_line();
        self.text
            .composing()
            .map(|(a, b)| utf16_of(line, a)..utf16_of(line, b))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.text.keep_composed();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = crate::typed_key::handed_over(text).unwrap_or_default();
        if self.text.composing().is_none() {
            if let Some(r) = range {
                let n = self.text.cursor().line;
                let line = self.cursor_line();
                let (a, b) = (byte_of(line, r.start), byte_of(line, r.end));
                self.text.select(Pos::new(n, a), Pos::new(n, b));
            } else if text.is_empty() {
                return;
            }
        }
        self.text.finish_composing(text);
        self.moved(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.text.compose(text);
        self.moved(cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Where the list of candidates shows: at the text.
        let s = self.shown.as_ref()?;
        let n = self.text.cursor().line;
        let Some((drawn, shaped)) = n.checked_sub(s.first).and_then(|i| s.rows.get(i)) else {
            return Some(element);
        };
        let x = shaped.x_for_index(drawn.drawn(byte_of(self.cursor_line(), range.start)));
        let y = s.line_h * (n as f64 - self.top) as f32 + px(PAD_Y);
        Some(Bounds::new(
            point(s.text_x + x, s.bounds.top() + y),
            size(px(1.0), s.line_h),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl EditorView {
    fn cursor_line(&self) -> &str {
        &self.text.lines()[self.text.cursor().line]
    }
}

/// The byte of `line` at UTF-16 place `n`.
fn byte_of(line: &str, n: usize) -> usize {
    let mut at = 0;
    for (i, c) in line.char_indices() {
        if at >= n {
            return i;
        }
        at += c.len_utf16();
    }
    line.len()
}

fn utf16_of(line: &str, byte: usize) -> usize {
    line[..byte].chars().map(char::len_utf16).sum()
}

/// A path's last part.
fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Enough of the text to tell its language by.
fn head_of(text: &CodeText) -> String {
    text.lines()[..text.lines().len().min(200)].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_places() {
        let l = "a\u{e9}\u{1f600}b";
        assert_eq!(utf16_of(l, 7), 4);
        assert_eq!(byte_of(l, 4), 7);
        assert_eq!(byte_of(l, 2), 3);
        assert_eq!(byte_of(l, 99), l.len());
        assert_eq!(name_of("/etc/fstab"), "fstab");
    }
}
