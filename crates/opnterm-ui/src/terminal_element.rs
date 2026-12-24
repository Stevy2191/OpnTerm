// SPDX-License-Identifier: GPL-3.0-or-later
//! The GPUI element that paints a [`TerminalView`]'s grid: backgrounds,
//! selection and search highlights, text and the cursor.
//!
//! Written for GPUI 0.2.2. Zed's `terminal_view` element was the reference
//! for the approach (batched text runs placed on a fixed cell grid, mouse
//! drag listeners registered on the window), but no Zed code is copied.

use gpui::{
    App, Bounds, ContentMask, DispatchPhase, Element, ElementId, ElementInputHandler, Entity,
    Focusable, Font, FontFeatures, FontStyle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, MouseMoveEvent, MouseUpEvent, Pixels, Point, ShapedLine,
    SharedString, Style, TextAlign, TextRun, UnderlineStyle, Window, fill, outline, point, px,
    relative, size,
};
use opnterm_term::grid::{CellMetrics, grid_size, line_to_viewport, viewport_to_line};
use opnterm_term::layout::{HighlightKind, TermColor, layout_row};
use opnterm_term::{Rgb, TermMode};

use crate::terminal_view::{GridGeometry, TerminalView};
use crate::theme::{Theme, metrics as m};

pub struct TerminalElement {
    view: Entity<TerminalView>,
    focused: bool,
}

impl TerminalElement {
    pub fn new(view: Entity<TerminalView>, focused: bool) -> Self {
        TerminalElement { view, focused }
    }
}

struct Cursor {
    bounds: Bounds<Pixels>,
    /// The glyph under a block cursor, re-drawn in the background colour.
    glyph: Option<(Point<Pixels>, ShapedLine)>,
    block: bool,
}

pub struct PrepaintState {
    background: Hsla,
    cursor_color: Hsla,
    rects: Vec<(Bounds<Pixels>, Hsla)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<Cursor>,
    /// Text still being composed, and where it starts.
    composing: Option<(Point<Pixels>, ShapedLine)>,
    line_height: Pixels,
    bar: Option<ScrollBar>,
}

/// The scroll bar as painted: its track (shown while hovered), the thumb
/// and Find matches marked on it.
struct ScrollBar {
    track: Option<(Bounds<Pixels>, Hsla)>,
    marks: Vec<(Bounds<Pixels>, Hsla)>,
    thumb: (Bounds<Pixels>, Hsla),
    radius: Pixels,
}

fn rgb(c: Rgb) -> Hsla {
    gpui::Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: 1.0,
    }
    .into()
}

fn color(c: TermColor, theme: &Theme) -> Hsla {
    match c {
        TermColor::DefaultFg => theme.term.fg,
        TermColor::DefaultBg => theme.term.bg,
        TermColor::Palette(i) => theme.ansi[usize::from(i) % 16],
        TermColor::Rgb(c) => rgb(c),
    }
}

fn highlight(kind: HighlightKind, theme: &Theme) -> Hsla {
    match kind {
        HighlightKind::Selection => theme.term.selection,
        HighlightKind::Match => theme.warning.opacity(0.3),
        HighlightKind::ActiveMatch => theme.accent.opacity(0.6),
    }
}

fn mono_font(family: &SharedString, bold: bool, italic: bool) -> Font {
    Font {
        family: family.clone(),
        // Ligatures would merge glyphs and break the one-glyph-per-cell grid.
        features: FontFeatures::disable_ligatures(),
        fallbacks: None,
        weight: if bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        },
        style: if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        style.flex_grow = 1.0;
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> PrepaintState {
        let theme = self.view.read(cx).theme(cx);
        let font_size = px(self.view.read(cx).font_size(&theme));
        let family = self.view.read(cx).font_family(&theme);
        let ts = window.text_system().clone();
        let regular = mono_font(&family, false, false);
        let font_id = ts.resolve_font(&regular);
        let cell_w = ts
            .advance(font_id, font_size, 'm')
            .map(|s| s.width)
            .unwrap_or(font_size * 0.6);
        let cell_h = (font_size * m::TERMINAL_LINE_HEIGHT).round();
        let pad = point(px(m::TERMINAL_PADDING_X), px(m::TERMINAL_PADDING_Y));
        let origin = bounds.origin + pad;
        let cell = CellMetrics {
            cell_width: f32::from(cell_w),
            cell_height: f32::from(cell_h),
        };
        let grid = grid_size(
            f32::from(bounds.size.width - pad.x * 2.0),
            f32::from(bounds.size.height - pad.y * 2.0),
            cell,
        );
        self.view.update(cx, |v, _| {
            v.set_layout(
                GridGeometry {
                    origin,
                    cell,
                    bounds,
                },
                grid,
            )
        });

        let rows = self.view.read(cx).model.rows();
        let styles = self
            .view
            .update(cx, |v, cx| v.highlight_rows(&rows, &theme, cx));
        let v = self.view.read(cx);
        let model = &v.model;
        let offset = model.display_offset();
        let selection = v.selection_range();
        let (matches, active) = v
            .search
            .as_ref()
            .map_or((&[][..], None), |s| (s.matches.as_slice(), s.active));

        let cell_bounds = |row: usize, col: u16, cells: u16| {
            Bounds::new(
                point(
                    origin.x + cell_w * f32::from(col),
                    origin.y + cell_h * row as f32,
                ),
                size(cell_w * f32::from(cells), cell_h),
            )
        };

        let mut rects = Vec::new();
        let mut highlights = Vec::new();
        let mut lines = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            let line = viewport_to_line(r as u16, offset);
            let layout = layout_row(
                row,
                line,
                selection.as_ref(),
                matches,
                active,
                styles.get(r).map_or(&[][..], Vec::as_slice),
            );
            for b in &layout.bg {
                rects.push((cell_bounds(r, b.col, b.cells), color(b.color, &theme)));
            }
            for h in &layout.highlights {
                highlights.push((cell_bounds(r, h.col, h.cells), highlight(h.kind, &theme)));
            }
            for t in layout.text {
                let c = color(t.fg, &theme);
                let run = TextRun {
                    len: t.text.len(),
                    font: mono_font(&family, t.bold, t.italic),
                    color: c,
                    background_color: None,
                    underline: t.underline.then_some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(c),
                        wavy: false,
                    }),
                    strikethrough: None,
                };
                let shaped =
                    ts.shape_line(t.text.into(), font_size, &[run], t.grid.then_some(cell_w));
                lines.push((cell_bounds(r, t.col, 1).origin, shaped));
            }
        }
        rects.extend(highlights);

        // Cursor: hidden when the app hides it or it is scrolled out of view.
        let cursor = if model.mode().contains(TermMode::SHOW_CURSOR) {
            let (crow, ccol) = model.cursor();
            line_to_viewport(i32::from(crow), offset, grid.rows).and_then(|vr| {
                let row = rows.get(usize::from(vr))?;
                let cellsnap = row.cells.get(usize::from(ccol))?;
                let width = if cellsnap.wide { 2 } else { 1 };
                let b = cell_bounds(usize::from(vr), ccol, width);
                let block = self.focused;
                let glyph = (block && cellsnap.ch != ' ').then(|| {
                    let mut text = String::from(cellsnap.ch);
                    text.extend(cellsnap.zerowidth.iter());
                    let run = TextRun {
                        len: text.len(),
                        font: mono_font(&family, cellsnap.bold, cellsnap.italic),
                        color: theme.term.bg,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    (
                        b.origin,
                        ts.shape_line(text.into(), font_size, &[run], None),
                    )
                });
                Some(Cursor {
                    bounds: b,
                    glyph,
                    block,
                })
            })
        } else {
            None
        };

        // Text still being composed, over the cells after the cursor.
        let composing = cursor
            .as_ref()
            .filter(|_| self.focused && !v.composing.is_empty())
            .map(|cur| {
                let text = v.composing.clone();
                let run = TextRun {
                    len: text.len(),
                    font: regular.clone(),
                    color: theme.term.fg,
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(theme.term.fg),
                        wavy: false,
                    }),
                    strikethrough: None,
                };
                let line = ts.shape_line(text.into(), font_size, &[run], None);
                (cur.bounds.origin, line)
            });

        let bar = scroll_bar(v, &theme);

        PrepaintState {
            background: theme.term.bg,
            cursor_color: theme.term.cursor,
            rects,
            lines,
            cursor,
            composing,
            line_height: cell_h,
            bar,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        state: &mut PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let text_color = state.cursor_color;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, state.background));
            for (b, c) in &state.rects {
                window.paint_quad(fill(*b, *c));
            }
            if let Some(cur) = &state.cursor
                && cur.block
            {
                window.paint_quad(fill(cur.bounds, text_color));
            }
            for (origin, line) in &state.lines {
                let _ = line.paint(
                    *origin,
                    state.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            if let Some(cur) = &state.cursor {
                if let Some((origin, glyph)) = &cur.glyph {
                    let _ = glyph.paint(
                        *origin,
                        state.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                if !cur.block {
                    window.paint_quad(outline(cur.bounds, text_color, gpui::BorderStyle::Solid));
                }
            }
            if let Some((origin, line)) = &state.composing {
                let b = Bounds::new(*origin, size(line.width, state.line_height));
                window.paint_quad(fill(b, state.background));
                let _ = line.paint(
                    *origin,
                    state.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            if let Some(bar) = &state.bar {
                if let Some((b, c)) = bar.track {
                    window.paint_quad(fill(b, c).corner_radii(bar.radius));
                }
                let (b, c) = bar.thumb;
                window.paint_quad(fill(b, c).corner_radii(bar.radius));
                // On top, so the match under the thumb still shows.
                for (b, c) in &bar.marks {
                    window.paint_quad(fill(*b, *c));
                }
            }
        });

        // Composed text and text other programs type (#146).
        let focus = self.view.read(cx).focus_handle(cx);
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        // Drag selection keeps tracking outside the element's bounds.
        let view = self.view.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && e.pressed_button.is_some() {
                view.update(cx, |v, cx| v.drag_to(e.position, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                view.update(cx, |v, cx| v.mouse_up(e.position, cx));
            }
        });
    }
}

/// The scroll bar to paint, when it shows (see `TerminalView::bar_shown`).
/// Narrow at the right edge; wider, with its track, while hovered or
/// dragged. It sits in the right padding, over no text.
fn scroll_bar(v: &TerminalView, theme: &Theme) -> Option<ScrollBar> {
    if !v.bar_shown() {
        return None;
    }
    let track = v.bar_track()?;
    let pos = v.scroll_pos();
    let h = f32::from(track.size.height);
    let thumb = pos.thumb(h)?;
    let wide = v.bar_wide();
    let width = px(if wide {
        m::SCROLL_BAR_WIDTH_HOVER
    } else {
        m::SCROLL_BAR_WIDTH
    });
    // Right-aligned in the track's (hover-width) column.
    let x = track.origin.x + track.size.width - width;
    let column = |top: f32, height: f32| {
        Bounds::new(point(x, track.origin.y + px(top)), size(width, px(height)))
    };
    let marks = v
        .search
        .as_ref()
        .map(|s| {
            let active = s.active_match().map(|a| a.line);
            let mut marks: Vec<_> = pos
                .match_marks(h, s.matches.iter().map(|m| m.line))
                .into_iter()
                .map(|y| (column(y, 2.0), theme.warning))
                .collect();
            if let Some(line) = active {
                let y = pos.line_y(h, line).floor();
                marks.push((column(y, 2.0), theme.accent));
            }
            marks
        })
        .unwrap_or_default();
    let thumb_color = if wide {
        theme.text_muted.opacity(0.85)
    } else {
        theme.text_muted.opacity(0.55)
    };
    Some(ScrollBar {
        track: wide.then(|| (column(0.0, h), theme.border.opacity(0.6))),
        marks,
        thumb: (column(thumb.top, thumb.height), thumb_color),
        radius: width / 2.0,
    })
}
