// SPDX-License-Identifier: GPL-3.0-or-later
//! xterm mouse reporting: the bytes sent to a program (tmux, vim, htop)
//! that asked for mouse events.

use crate::model::TermMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    /// Movement with `button` held.
    Drag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseMods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// Whether the program wants mouse events at all.
pub fn mouse_reporting(mode: TermMode) -> bool {
    mode.intersects(TermMode::MOUSE_MODE)
}

/// The report for one event at viewport cell (`col`, `row`), both 0-based,
/// or `None` when the program did not ask for this kind of event (or the
/// cell cannot be encoded in the legacy format).
pub fn mouse_report(
    mode: TermMode,
    button: MouseButton,
    action: MouseAction,
    col: u16,
    row: u16,
    mods: MouseMods,
) -> Option<Vec<u8>> {
    if !mouse_reporting(mode) {
        return None;
    }
    if action == MouseAction::Drag
        && !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
    {
        return None;
    }
    let wheel = matches!(button, MouseButton::WheelUp | MouseButton::WheelDown);
    if wheel && action != MouseAction::Press {
        return None;
    }
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let mut code: u32 = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };
    // The legacy formats cannot say which button went up.
    if action == MouseAction::Release && !sgr {
        code = 3;
    }
    if action == MouseAction::Drag {
        code += 32;
    }
    if mods.shift {
        code += 4;
    }
    if mods.alt {
        code += 8;
    }
    if mods.ctrl {
        code += 16;
    }
    let (x, y) = (u32::from(col) + 1, u32::from(row) + 1);
    if sgr {
        let end = if action == MouseAction::Release {
            'm'
        } else {
            'M'
        };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    let mut out = b"\x1b[M".to_vec();
    out.push((32 + code) as u8);
    if mode.contains(TermMode::UTF8_MOUSE) {
        for v in [x, y] {
            let c = char::from_u32(32 + v)?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
    } else {
        // One byte per coordinate: cells past 223 cannot be reported.
        if x > 223 || y > 223 {
            return None;
        }
        out.push((32 + x) as u8);
        out.push((32 + y) as u8);
    }
    Some(out)
}
