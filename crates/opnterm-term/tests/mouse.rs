// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::session::TermSize;
use opnterm_term::mouse::*;
use opnterm_term::{TermMode, TerminalModel};

fn mode_after(seq: &str) -> TermMode {
    let mut m = TerminalModel::new(
        TermSize {
            cols: 80,
            rows: 24,
            px_width: 0,
            px_height: 0,
        },
        10,
    );
    m.feed(seq.as_bytes());
    m.mode()
}

const NONE: MouseMods = MouseMods {
    shift: false,
    alt: false,
    ctrl: false,
};

#[test]
fn nothing_without_reporting() {
    let m = mode_after("");
    assert!(!mouse_reporting(m));
    assert_eq!(
        mouse_report(m, MouseButton::Left, MouseAction::Press, 0, 0, NONE),
        None
    );
}

#[test]
fn sgr_press_release_wheel() {
    // tmux with `mouse on` asks for button tracking (1002) and SGR (1006).
    let m = mode_after("\x1b[?1002h\x1b[?1006h");
    let r = |b, a, c, r| mouse_report(m, b, a, c, r, NONE).map(|v| String::from_utf8(v).unwrap());
    assert_eq!(
        r(MouseButton::Left, MouseAction::Press, 4, 2).as_deref(),
        Some("\x1b[<0;5;3M")
    );
    assert_eq!(
        r(MouseButton::Left, MouseAction::Release, 4, 2).as_deref(),
        Some("\x1b[<0;5;3m")
    );
    assert_eq!(
        r(MouseButton::Left, MouseAction::Drag, 6, 2).as_deref(),
        Some("\x1b[<32;7;3M")
    );
    assert_eq!(
        r(MouseButton::WheelUp, MouseAction::Press, 0, 0).as_deref(),
        Some("\x1b[<64;1;1M")
    );
    assert_eq!(
        r(MouseButton::WheelDown, MouseAction::Press, 299, 99).as_deref(),
        Some("\x1b[<65;300;100M")
    );
    assert_eq!(
        r(MouseButton::Right, MouseAction::Press, 0, 0).as_deref(),
        Some("\x1b[<2;1;1M")
    );
    let ctrl = MouseMods { ctrl: true, ..NONE };
    assert_eq!(
        mouse_report(m, MouseButton::Left, MouseAction::Press, 0, 0, ctrl),
        Some(b"\x1b[<16;1;1M".to_vec())
    );
}

#[test]
fn legacy_encoding_and_limits() {
    let m = mode_after("\x1b[?1000h");
    assert_eq!(
        mouse_report(m, MouseButton::Left, MouseAction::Press, 0, 0, NONE),
        Some(vec![0x1b, b'[', b'M', 32, 33, 33])
    );
    assert_eq!(
        mouse_report(m, MouseButton::Left, MouseAction::Release, 0, 0, NONE),
        Some(vec![0x1b, b'[', b'M', 35, 33, 33])
    );
    // Click-only mode: no drag reports.
    assert_eq!(
        mouse_report(m, MouseButton::Left, MouseAction::Drag, 1, 1, NONE),
        None
    );
    // Too far right for one byte.
    assert_eq!(
        mouse_report(m, MouseButton::Left, MouseAction::Press, 250, 0, NONE),
        None
    );
    // UTF-8 mode can.
    let u = mode_after("\x1b[?1000h\x1b[?1005h");
    let v = mouse_report(u, MouseButton::Left, MouseAction::Press, 250, 0, NONE).unwrap();
    assert_eq!(&v[..4], &[0x1b, b'[', b'M', 32]);
    assert_eq!(
        String::from_utf8_lossy(&v[4..]).chars().next(),
        char::from_u32(32 + 251)
    );
}

#[test]
fn osc52_copy_only() {
    let mut m = TerminalModel::new(
        TermSize {
            cols: 80,
            rows: 24,
            px_width: 0,
            px_height: 0,
        },
        10,
    );
    // "hello" in base64.
    m.feed(b"\x1b]52;c;aGVsbG8=\x07");
    assert_eq!(m.take_clipboard().as_deref(), Some("hello"));
    assert_eq!(m.take_clipboard(), None);
    // A request to read the clipboard gets no reply.
    m.feed(b"\x1b]52;c;?\x07");
    assert!(m.take_pty_writes().is_empty());
}
