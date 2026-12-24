// SPDX-License-Identifier: GPL-3.0-or-later
//! When a hover tooltip may show (#141). GPUI goes on to show a tooltip
//! that was already on its way when its button is clicked, and keeps it
//! while the pointer is over that spot, whatever opened there since. Here a
//! press keeps tooltips away until the pointer has moved on.

use std::time::{Duration, Instant};

use gpui::{App, Global, IntoElement, KeyDownEvent, MouseDownEvent, Styled, Window, canvas, px};

/// Longer than the wait before a tooltip shows, with room for the menu or
/// dialog to open.
const QUIET: Duration = Duration::from_millis(900);
/// The pointer is still on what was pressed: about a rail icon's reach.
const NEAR: f32 = 24.0;

/// The last press.
#[derive(Clone, Copy, Debug)]
pub struct Press {
    at: Instant,
    /// Where the mouse was pressed; `None` for a key.
    place: Option<(f32, f32)>,
}

/// Whether a tooltip made at `built`, with the pointer at `pointer`, may
/// show after `press`.
pub fn may_show(press: Option<Press>, built: Instant, pointer: (f32, f32)) -> bool {
    let Some(p) = press else { return true };
    // Pressed while it showed, or just before.
    if built < p.at + QUIET {
        return false;
    }
    p.place
        .is_none_or(|(x, y)| (x - pointer.0).hypot(y - pointer.1) > NEAR)
}

#[derive(Default)]
struct Presses {
    last: Option<Press>,
    /// A tooltip was made since the last press: it has to go.
    shown: bool,
}

impl Global for Presses {}

/// The last press, for [`may_show`].
pub fn last(cx: &App) -> Option<Press> {
    cx.try_global::<Presses>().and_then(|p| p.last)
}

/// A tooltip was made.
pub fn made(cx: &mut App) {
    cx.default_global::<Presses>().shown = true;
}

fn pressed(place: Option<(f32, f32)>, window: &mut Window, cx: &mut App) {
    let p = cx.default_global::<Presses>();
    p.last = Some(Press {
        at: Instant::now(),
        place,
    });
    if std::mem::take(&mut p.shown) {
        window.refresh();
    }
}

/// A key was pressed (a shortcut may open something under the pointer).
pub fn key_pressed(_: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    pressed(None, window, cx);
}

/// Watches every mouse press in the window, also those in menus and
/// dialogs. A child of the window's root.
pub fn watch() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|e: &MouseDownEvent, phase, window, cx| {
                if phase.capture() {
                    let at = (f32::from(e.position.x), f32::from(e.position.y));
                    pressed(Some(at), window, cx);
                }
            });
        },
    )
    .absolute()
    .size(px(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(at: Instant, place: Option<(f32, f32)>) -> Option<Press> {
        Some(Press { at, place })
    }

    #[test]
    fn without_a_press_tooltips_show() {
        assert!(may_show(None, Instant::now(), (5.0, 5.0)));
    }

    #[test]
    fn a_click_stops_the_tooltip_that_was_on_its_way() {
        // Hovered, clicked, and half a second later the tooltip is due: by
        // then the menu is open under it.
        let t = Instant::now();
        let due = t + Duration::from_millis(500);
        assert!(!may_show(press(t, Some((5.0, 5.0))), due, (5.0, 60.0)));
        // A shortcut that opens a dialog does the same.
        assert!(!may_show(press(t, None), due, (5.0, 60.0)));
    }

    #[test]
    fn a_click_hides_the_tooltip_that_shows() {
        let t = Instant::now();
        let p = press(t + Duration::from_secs(3), Some((500.0, 500.0)));
        assert!(!may_show(p, t, (5.0, 5.0)));
    }

    #[test]
    fn what_was_clicked_stays_quiet_until_the_pointer_leaves_it() {
        // The Hosts icon's tooltip covered the list the icon opened.
        let t = Instant::now();
        let later = t + Duration::from_secs(5);
        let p = press(t, Some((20.0, 20.0)));
        assert!(!may_show(p, later, (28.0, 25.0)));
        assert!(may_show(p, later, (28.0, 70.0)));
        // After typing, any tooltip may show again.
        assert!(may_show(press(t, None), later, (20.0, 20.0)));
    }
}
