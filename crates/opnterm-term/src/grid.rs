// SPDX-License-Identifier: GPL-3.0-or-later
//! Pixel ↔ cell geometry, wheel scrolling and font zoom for the terminal
//! view. Pure logic, so the GPUI element only measures and paints.

use opnterm_core::session::TermSize;

use crate::model::TermMode;

/// Size of one terminal cell in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMetrics {
    pub cell_width: f32,
    pub cell_height: f32,
}

/// True for finite-or-infinite values above zero (false for NaN).
fn positive(v: f32) -> bool {
    v > 0.0
}

fn fit(len: f32, cell: f32) -> u16 {
    if !positive(cell) || !positive(len) {
        return 1;
    }
    ((len / cell).floor() as u32).clamp(1, u32::from(u16::MAX)) as u16
}

fn px(v: f32) -> u16 {
    if v > 0.0 {
        (v.round() as u32).min(u32::from(u16::MAX)) as u16
    } else {
        0
    }
}

/// The grid that fits into a `width` × `height` px area (at least 1 × 1).
pub fn grid_size(width: f32, height: f32, m: CellMetrics) -> TermSize {
    let cols = fit(width, m.cell_width);
    let rows = fit(height, m.cell_height);
    TermSize {
        cols,
        rows,
        px_width: px(f32::from(cols) * m.cell_width),
        px_height: px(f32::from(rows) * m.cell_height),
    }
}

/// The viewport cell `(row, col)` under a point given relative to the grid's
/// top-left corner. Points outside the grid clamp to its edge cells.
pub fn cell_at(x: f32, y: f32, m: CellMetrics, size: TermSize) -> (u16, u16) {
    let idx = |v: f32, cell: f32, n: u16| -> u16 {
        if !positive(cell) || !positive(v) {
            return 0;
        }
        ((v / cell).floor() as u32).min(u32::from(n.max(1) - 1)) as u16
    };
    (
        idx(y, m.cell_height, size.rows),
        idx(x, m.cell_width, size.cols),
    )
}

/// How many lines to scroll while a selection is dragged at `y`, for a
/// grid spanning `top..bottom`: positive (up into the scrollback) above the
/// top, negative (down) below the bottom, 0 inside. Further from the edge
/// scrolls faster, up to 10 lines per step.
pub fn autoscroll_lines(y: f32, top: f32, bottom: f32, cell_height: f32) -> i32 {
    let cell = if positive(cell_height) {
        cell_height
    } else {
        16.0
    };
    let speed = |dist: f32| (1 + (dist / cell) as i32).min(10);
    if y < top {
        speed(top - y)
    } else if y > bottom {
        -speed(y - bottom)
    } else {
        0
    }
}

/// Converts a viewport row to an absolute line (alacritty convention:
/// 0 = top of the live screen, negative = scrollback).
pub fn viewport_to_line(row: u16, display_offset: usize) -> i32 {
    i32::from(row) - display_offset as i32
}

/// The viewport row showing absolute `line`, if it is visible.
pub fn line_to_viewport(line: i32, display_offset: usize, rows: u16) -> Option<u16> {
    let r = line + display_offset as i32;
    (r >= 0 && r < i32::from(rows)).then_some(r as u16)
}

/// Turns pixel or line wheel deltas into whole lines, carrying the
/// fraction to the next event (trackpads send many small deltas).
#[derive(Debug, Default, Clone)]
pub struct ScrollAccumulator {
    rem: f32,
}

impl ScrollAccumulator {
    /// `delta_lines` is positive when scrolling up (towards history).
    pub fn lines(&mut self, delta_lines: f32) -> i32 {
        if !delta_lines.is_finite() {
            return 0;
        }
        self.rem += delta_lines;
        let whole = self.rem.trunc();
        self.rem -= whole;
        whole as i32
    }

    pub fn reset(&mut self) {
        self.rem = 0.0;
    }
}

/// What a wheel scroll should do in the current terminal mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WheelAction {
    /// Scroll the viewport by this many lines (positive = up into history).
    Scrollback(i32),
    /// Send these bytes (arrow keys) to the application: full-screen apps
    /// such as `less` or `vim` on the alternate screen.
    Send(Vec<u8>),
    Nothing,
}

/// Wheel handling: on the alternate screen with alternate-scroll mode, the
/// wheel sends cursor keys (as xterm does); otherwise it scrolls history.
pub fn wheel_action(lines: i32, mode: TermMode) -> WheelAction {
    if lines == 0 {
        return WheelAction::Nothing;
    }
    if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
        let app = mode.contains(TermMode::APP_CURSOR);
        let key: &[u8] = match (lines > 0, app) {
            (true, true) => b"\x1bOA",
            (true, false) => b"\x1b[A",
            (false, true) => b"\x1bOB",
            (false, false) => b"\x1b[B",
        };
        let n = lines.unsigned_abs().min(100) as usize;
        return WheelAction::Send(key.repeat(n));
    }
    if mode.contains(TermMode::ALT_SCREEN) {
        // No history on the alternate screen.
        return WheelAction::Nothing;
    }
    WheelAction::Scrollback(lines)
}

/// Smallest and largest terminal font size reachable with zoom.
pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 36.0;
/// One zoom step in points.
pub const ZOOM_STEP: f32 = 1.0;

/// `size` changed by `steps` zoom steps, clamped to the allowed range.
pub fn zoom(size: f32, steps: i32) -> f32 {
    (size + steps as f32 * ZOOM_STEP).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}
