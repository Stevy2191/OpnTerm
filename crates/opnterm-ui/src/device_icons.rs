// SPDX-License-Identifier: GPL-3.0-or-later
//! Small stroke icons for device types (Discovery tab), drawn with paths on
//! a 16 × 16 grid in the colour given (a theme token), so they follow the
//! theme and stay sharp at any size.

use std::f32::consts::PI;

use gpui::{Bounds, Div, Hsla, ParentElement, PathBuilder, Pixels, Styled, canvas, div, point, px};
use opnterm_core::about::Icon;
use opnterm_state::device_kind::DeviceKind;

/// One stroke: a polyline on the 16 × 16 grid, closed or open.
struct Stroke {
    points: Vec<(f32, f32)>,
    closed: bool,
}

fn line(points: &[(f32, f32)]) -> Stroke {
    Stroke {
        points: points.to_vec(),
        closed: false,
    }
}

fn shape(points: &[(f32, f32)]) -> Stroke {
    Stroke {
        points: points.to_vec(),
        closed: true,
    }
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Stroke {
    shape(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
}

/// An arc from `a0` to `a1` degrees (0 is right, 90 down).
fn arc(cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Stroke {
    let n = 12;
    let points = (0..=n)
        .map(|i| {
            let a = (a0 + (a1 - a0) * i as f32 / n as f32) * PI / 180.0;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect();
    Stroke {
        points,
        closed: false,
    }
}

/// An elliptic arc from `a0` to `a1` degrees.
fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32, a0: f32, a1: f32) -> Stroke {
    let n = 16;
    let points = (0..=n)
        .map(|i| {
            let a = (a0 + (a1 - a0) * i as f32 / n as f32) * PI / 180.0;
            (cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect();
    Stroke {
        points,
        closed: false,
    }
}

fn circle(cx: f32, cy: f32, r: f32) -> Stroke {
    let mut s = arc(cx, cy, r, 0.0, 360.0);
    s.closed = true;
    s
}

/// The strokes of a type's icon.
fn strokes(kind: DeviceKind) -> Vec<Stroke> {
    match kind {
        // The usual symbols of network drawings: a circle with arrows in
        // and out, and a box with arrows both ways.
        DeviceKind::Router => vec![
            circle(8.0, 8.0, 6.75),
            line(&[(2.75, 8.0), (6.25, 8.0)]),
            line(&[(4.75, 6.5), (6.25, 8.0), (4.75, 9.5)]),
            line(&[(13.25, 8.0), (9.75, 8.0)]),
            line(&[(11.25, 6.5), (9.75, 8.0), (11.25, 9.5)]),
            line(&[(8.0, 6.25), (8.0, 2.75)]),
            line(&[(6.5, 4.25), (8.0, 2.75), (9.5, 4.25)]),
            line(&[(8.0, 9.75), (8.0, 13.25)]),
            line(&[(6.5, 11.75), (8.0, 13.25), (9.5, 11.75)]),
        ],
        DeviceKind::Switch => vec![
            rect(1.25, 2.5, 14.75, 13.5),
            line(&[(3.5, 6.0), (12.5, 6.0)]),
            line(&[(10.75, 4.25), (12.5, 6.0), (10.75, 7.75)]),
            line(&[(12.5, 10.0), (3.5, 10.0)]),
            line(&[(5.25, 8.25), (3.5, 10.0), (5.25, 11.75)]),
        ],
        DeviceKind::AccessPoint => vec![
            arc(8.0, 12.5, 3.0, 225.0, 315.0),
            arc(8.0, 12.5, 6.0, 225.0, 315.0),
            arc(8.0, 12.5, 9.0, 230.0, 310.0),
            circle(8.0, 12.5, 0.8),
        ],
        DeviceKind::Firewall => vec![
            rect(1.5, 3.0, 14.5, 13.0),
            line(&[(1.5, 6.33), (14.5, 6.33)]),
            line(&[(1.5, 9.67), (14.5, 9.67)]),
            line(&[(8.0, 3.0), (8.0, 6.33)]),
            line(&[(5.0, 6.33), (5.0, 9.67)]),
            line(&[(11.0, 6.33), (11.0, 9.67)]),
            line(&[(8.0, 9.67), (8.0, 13.0)]),
        ],
        DeviceKind::Printer => vec![
            shape(&[(4.5, 6.0), (4.5, 2.0), (11.5, 2.0), (11.5, 6.0)]),
            rect(1.5, 6.0, 14.5, 11.0),
            rect(4.5, 9.0, 11.5, 14.0),
            line(&[(12.0, 8.0), (12.5, 8.0)]),
        ],
        DeviceKind::Nas => vec![
            rect(3.5, 1.5, 12.5, 14.5),
            line(&[(5.5, 4.5), (10.5, 4.5)]),
            line(&[(5.5, 7.0), (10.5, 7.0)]),
            circle(8.0, 11.0, 1.0),
        ],
        DeviceKind::Camera => vec![
            rect(1.5, 5.0, 10.5, 11.5),
            shape(&[(10.5, 7.25), (14.5, 5.0), (14.5, 11.5), (10.5, 9.25)]),
            circle(4.0, 7.5, 0.6),
        ],
        DeviceKind::Phone => vec![
            rect(4.5, 1.5, 11.5, 14.5),
            line(&[(7.0, 12.5), (9.0, 12.5)]),
        ],
        DeviceKind::Tablet => vec![
            rect(2.5, 2.0, 13.5, 14.0),
            line(&[(7.0, 12.0), (9.0, 12.0)]),
        ],
        DeviceKind::Mac => vec![
            rect(2.5, 3.0, 13.5, 10.0),
            shape(&[(2.5, 10.0), (0.75, 13.0), (15.25, 13.0), (13.5, 10.0)]),
        ],
        DeviceKind::WindowsPc => vec![
            rect(1.5, 2.0, 14.5, 11.0),
            line(&[(8.0, 11.0), (8.0, 14.0)]),
            line(&[(5.0, 14.0), (11.0, 14.0)]),
            rect(5.5, 4.0, 10.5, 9.0),
            line(&[(8.0, 4.0), (8.0, 9.0)]),
            line(&[(5.5, 6.5), (10.5, 6.5)]),
        ],
        DeviceKind::LinuxServer => vec![
            rect(1.5, 2.0, 14.5, 7.0),
            rect(1.5, 9.0, 14.5, 14.0),
            line(&[(3.5, 4.5), (6.0, 4.5)]),
            line(&[(3.5, 11.5), (6.0, 11.5)]),
            circle(12.0, 4.5, 0.6),
            circle(12.0, 11.5, 0.6),
        ],
        DeviceKind::VirtualMachine => vec![
            rect(1.5, 2.0, 14.5, 14.0),
            rect(4.0, 4.5, 12.0, 11.5),
            line(&[(4.0, 8.0), (12.0, 8.0)]),
        ],
        DeviceKind::MediaPlayer => vec![
            rect(1.0, 2.5, 15.0, 11.5),
            line(&[(5.0, 14.0), (11.0, 14.0)]),
            shape(&[(6.75, 5.0), (10.5, 7.0), (6.75, 9.0)]),
        ],
        DeviceKind::SmartHome => vec![
            line(&[(1.5, 8.0), (8.0, 2.0), (14.5, 8.0)]),
            line(&[(3.5, 6.5), (3.5, 14.0), (12.5, 14.0), (12.5, 6.5)]),
            line(&[(6.5, 14.0), (6.5, 10.0), (9.5, 10.0), (9.5, 14.0)]),
        ],
        DeviceKind::GameConsole => vec![
            shape(&[
                (3.0, 4.5),
                (13.0, 4.5),
                (15.0, 12.0),
                (12.5, 12.5),
                (10.5, 10.0),
                (5.5, 10.0),
                (3.5, 12.5),
                (1.0, 12.0),
            ]),
            line(&[(3.75, 7.25), (6.25, 7.25)]),
            line(&[(5.0, 6.0), (5.0, 8.5)]),
            circle(10.5, 6.75, 0.6),
            circle(12.0, 8.0, 0.6),
        ],
        DeviceKind::Hypervisor => vec![
            rect(5.0, 1.5, 14.5, 11.0),
            line(&[
                (5.0, 4.5),
                (2.0, 4.5),
                (2.0, 14.5),
                (11.5, 14.5),
                (11.5, 11.0),
            ]),
        ],
        DeviceKind::Ups => vec![
            rect(1.5, 4.5, 13.0, 11.5),
            shape(&[(13.0, 6.5), (14.75, 6.5), (14.75, 9.5), (13.0, 9.5)]),
            line(&[(8.5, 5.5), (6.25, 8.25), (8.75, 8.0), (6.75, 10.75)]),
        ],
        DeviceKind::Unknown => vec![
            circle(8.0, 8.0, 6.5),
            line(&[
                (6.0, 6.25),
                (6.4, 5.0),
                (8.0, 4.25),
                (9.6, 5.0),
                (10.0, 6.25),
                (9.0, 7.5),
                (8.0, 8.25),
                (8.0, 9.5),
            ]),
            circle(8.0, 11.6, 0.5),
        ],
    }
}

/// The strokes of a host's icon (#103): a device type's where one fits.
fn host_strokes(icon: Icon) -> Vec<Stroke> {
    match icon {
        Icon::Server => strokes(DeviceKind::LinuxServer),
        Icon::Router => strokes(DeviceKind::Router),
        Icon::Switch => strokes(DeviceKind::Switch),
        Icon::Firewall => strokes(DeviceKind::Firewall),
        Icon::Nas => strokes(DeviceKind::Nas),
        Icon::Desktop => strokes(DeviceKind::WindowsPc),
        Icon::Laptop => strokes(DeviceKind::Mac),
        Icon::Vm => strokes(DeviceKind::VirtualMachine),
        Icon::Pi => vec![
            rect(1.5, 3.0, 14.5, 13.0),
            rect(5.5, 6.0, 10.5, 10.5),
            line(&[(3.5, 3.0), (3.5, 1.5)]),
            line(&[(6.5, 3.0), (6.5, 1.5)]),
            line(&[(9.5, 3.0), (9.5, 1.5)]),
            line(&[(12.5, 3.0), (12.5, 1.5)]),
        ],
        Icon::Cloud => vec![shape(&[
            (4.0, 12.5),
            (2.0, 11.5),
            (1.5, 9.5),
            (2.75, 7.75),
            (4.5, 7.25),
            (5.5, 4.75),
            (8.0, 3.5),
            (10.5, 4.25),
            (11.75, 6.5),
            (13.75, 7.25),
            (14.75, 9.25),
            (14.0, 11.5),
            (12.0, 12.5),
        ])],
        Icon::Container => vec![
            shape(&[
                (8.0, 1.5),
                (14.5, 4.75),
                (14.5, 11.25),
                (8.0, 14.5),
                (1.5, 11.25),
                (1.5, 4.75),
            ]),
            line(&[(1.5, 4.75), (8.0, 8.0), (14.5, 4.75)]),
            line(&[(8.0, 8.0), (8.0, 14.5)]),
        ],
        Icon::Database => vec![
            ellipse(8.0, 3.75, 6.0, 2.25, 0.0, 360.0),
            line(&[(2.0, 3.75), (2.0, 12.25)]),
            line(&[(14.0, 3.75), (14.0, 12.25)]),
            ellipse(8.0, 12.25, 6.0, 2.25, 0.0, 180.0),
            ellipse(8.0, 8.0, 6.0, 2.25, 0.0, 180.0),
        ],
    }
}

/// The icon of a type, `size` points square, drawn in `color`.
pub fn device_icon(kind: DeviceKind, color: Hsla, size: f32) -> Div {
    paint_strokes(strokes(kind), color, size)
}

/// A colour of the fixed set (#103), for drawing.
pub fn colour_of(c: opnterm_core::about::Colour) -> Hsla {
    gpui::rgb(c.rgb()).into()
}

/// A host's or folder's icon (#103), `size` points square, in `color`.
pub fn host_icon(icon: Icon, color: Hsla, size: f32) -> Div {
    paint_strokes(host_strokes(icon), color, size)
}

/// What [`look_picker`] calls with the chosen look.
pub type OnLook = std::rc::Rc<dyn Fn(opnterm_core::about::Look, &mut gpui::App)>;

/// A colour and an icon to choose (#103): swatches (none first), then the
/// icons (none first). `on_pick` gets the new look.
pub fn look_picker(
    id: &'static str,
    look: &opnterm_core::about::Look,
    theme: &crate::theme::Theme,
    on_pick: OnLook,
) -> Div {
    use gpui::{InteractiveElement, StatefulInteractiveElement, prelude::FluentBuilder};
    use opnterm_core::about::{Colour, Look};
    let (colour, icon) = (look.colour(), look.icon());
    let mut swatches = div().flex().flex_row().flex_wrap().gap(px(6.0));
    for (i, c) in std::iter::once(None)
        .chain(Colour::ALL.map(Some))
        .enumerate()
    {
        let pick = on_pick.clone();
        let on = colour == c;
        swatches = swatches.child(
            div()
                .id((id, i))
                .size(px(20.0))
                .rounded_full()
                .cursor_pointer()
                .map(|d| match c {
                    Some(c) => d.bg(colour_of(c)),
                    None => d.border_1().border_color(theme.border),
                })
                .when(on, |d| d.border_2().border_color(theme.text))
                .tooltip(crate::widgets::tooltip(
                    c.map_or("No colour", Colour::title),
                ))
                .on_click(move |_, _, cx| pick(Look::new(c, icon), cx)),
        );
    }
    let tint = colour.map_or(theme.text_muted, colour_of);
    let mut icons = div().flex().flex_row().flex_wrap().gap(px(4.0));
    for (i, ic) in std::iter::once(None).chain(Icon::ALL.map(Some)).enumerate() {
        let pick = on_pick.clone();
        let on = icon == ic;
        icons = icons.child(
            div()
                .id((id, 100 + i))
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .border_1()
                .border_color(if on { theme.accent } else { theme.border })
                .when(on, |d| d.bg(theme.accent_soft))
                .cursor_pointer()
                .tooltip(crate::widgets::tooltip(ic.map_or("No icon", Icon::title)))
                .map(|d| match ic {
                    Some(ic) => d.child(host_icon(ic, tint, 14.0)),
                    None => d
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("\u{2205}"),
                })
                .on_click(move |_, _, cx| pick(Look::new(colour, ic), cx)),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(swatches)
        .child(icons)
}

fn paint_strokes(list: Vec<Stroke>, color: Hsla, size: f32) -> Div {
    let paint = move |b: Bounds<Pixels>, _: (), window: &mut gpui::Window, _: &mut gpui::App| {
        let scale = f32::from(b.size.width.min(b.size.height)) / 16.0;
        let at = |(x, y): (f32, f32)| point(b.origin.x + px(x * scale), b.origin.y + px(y * scale));
        let width = (1.25 * scale).max(1.0);
        for s in &list {
            let mut p = PathBuilder::stroke(px(width));
            for (i, q) in s.points.iter().enumerate() {
                if i == 0 {
                    p.move_to(at(*q));
                } else {
                    p.line_to(at(*q));
                }
            }
            if s.closed {
                p.close();
            }
            if let Ok(path) = p.build() {
                window.paint_path(path, color);
            }
        }
    };
    div()
        .flex_shrink_0()
        .size(px(size))
        .child(canvas(|_, _, _| {}, paint).size_full())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_has_an_icon_on_the_grid() {
        for k in DeviceKind::ALL {
            let s = strokes(k);
            assert!(!s.is_empty(), "{k:?}");
            for st in s {
                assert!(st.points.len() >= 2, "{k:?}");
                for (x, y) in st.points {
                    assert!(
                        (0.0..=16.0).contains(&x) && (0.0..=16.0).contains(&y),
                        "{k:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_host_icon_is_on_the_grid() {
        for i in Icon::ALL {
            for st in host_strokes(i) {
                assert!(st.points.len() >= 2, "{i:?}");
                for (x, y) in st.points {
                    assert!(
                        (0.0..=16.0).contains(&x) && (0.0..=16.0).contains(&y),
                        "{i:?}"
                    );
                }
            }
        }
    }
}
