// SPDX-License-Identifier: GPL-3.0-or-later
//! Split panes on the page: where each pane of a [`Workbench`] layout goes,
//! in percent of the sessions area. The layout itself (tabs per pane,
//! splitting, closing) is the apps' own (`opnterm_core::tabs`).
//!
//! On a narrow screen (`one`) the page draws only the focused pane, over the
//! whole area, and its strip lists every tab; the layout stays as it is, so
//! a wider window shows the splits again.
//!
//! With several panes each is a card ([`card_box`]): a gap around it, a
//! border and a header, and the tab's view below the header
//! ([`body_box`]). The sizes are the page's CSS variables, which match
//! `opnterm_core::main_layout`.

use opnterm_core::tabs::{Layout, PaneId, SplitDir, TabId, Workbench};

/// A pane's place, in percent of the area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const FULL: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 100.0,
        h: 100.0,
    };

    /// A key for the page (equal rects, equal keys).
    pub fn key(&self) -> [u32; 4] {
        [self.x, self.y, self.w, self.h].map(|v| (v * 100.0).round() as u32)
    }
}

/// Every pane with its place, first (top-left) first.
pub fn rects(layout: &Layout) -> Vec<(PaneId, Rect)> {
    let mut out = Vec::new();
    place(layout, Rect::FULL, &mut out);
    out
}

fn place(l: &Layout, r: Rect, out: &mut Vec<(PaneId, Rect)>) {
    match l {
        Layout::Pane { id, .. } => out.push((*id, r)),
        Layout::Split { dir, ratio, a, b } => {
            let ratio = ratio.clamp(0.1, 0.9);
            let (ra, rb) = match dir {
                SplitDir::Horizontal => {
                    let wa = r.w * ratio;
                    (
                        Rect { w: wa, ..r },
                        Rect {
                            x: r.x + wa,
                            w: r.w - wa,
                            ..r
                        },
                    )
                }
                SplitDir::Vertical => {
                    let ha = r.h * ratio;
                    (
                        Rect { h: ha, ..r },
                        Rect {
                            y: r.y + ha,
                            h: r.h - ha,
                            ..r
                        },
                    )
                }
            };
            place(a, ra, out);
            place(b, rb, out);
        }
    }
}

/// The panes the page draws, with their places.
pub fn shown_rects(wb: &Workbench, one: bool) -> Vec<(PaneId, Rect)> {
    if one {
        vec![(wb.focused(), Rect::FULL)]
    } else {
        rects(wb.layout())
    }
}

/// The tabs of `pane`'s strip and the one it shows: on a narrow screen,
/// every tab (pane by pane) and the focused pane's.
pub fn pane_tabs(wb: &Workbench, pane: PaneId, one: bool) -> (Vec<TabId>, Option<TabId>) {
    let own = |p: PaneId| wb.pane(p).map(|(t, a)| (t.to_vec(), a)).unwrap_or_default();
    if !one {
        return own(pane);
    }
    let all = rects(wb.layout())
        .into_iter()
        .flat_map(|(p, _)| own(p).0)
        .collect();
    (all, own(wb.focused()).1)
}

/// Drops the tab `moving[0]` (with its host's tools, the rest of `moving`)
/// on the tab `on`: it takes that one's place in the row, the others moving
/// over. From another pane it goes before `on` and is shown there.
pub fn drop_on(wb: &mut Workbench, moving: &[TabId], on: TabId) {
    let Some(lead) = moving.first().copied().filter(|_| !moving.contains(&on)) else {
        return;
    };
    let (Some(from), Some(to)) = (wb.pane_of(lead), wb.pane_of(on)) else {
        return;
    };
    let shown = wb.pane(to).and_then(|(_, active)| active);
    let place = |wb: &Workbench, t: TabId| {
        let (tabs, _) = wb.pane(to)?;
        tabs.iter().position(|x| *x == t)
    };
    let after = from == to && place(wb, lead) < place(wb, on);
    // To the end first, so taking them out moves nothing before `on`.
    for t in moving {
        wb.move_tab(*t, to, usize::MAX);
    }
    let at = place(wb, on).map_or(usize::MAX, |i| i + usize::from(after));
    for (i, t) in moving.iter().enumerate() {
        wb.move_tab(*t, to, at.saturating_add(i));
    }
    if from == to
        && let Some(t) = shown
    {
        wb.activate(t);
    } else {
        wb.activate(lead);
    }
}

/// Whether `tab` is drawn: it is the one its pane shows, and on a narrow
/// screen its pane is the focused one.
pub fn is_shown(wb: &Workbench, tab: TabId, one: bool) -> bool {
    wb.pane_of(tab).is_some_and(|p| {
        (!one || p == wb.focused()) && wb.pane(p).is_some_and(|(_, active)| active == Some(tab))
    })
}

/// Where `tab` is drawn: its pane's place.
pub fn rect_of(wb: &Workbench, tab: TabId, one: bool) -> Option<Rect> {
    let pane = wb.pane_of(tab)?;
    shown_rects(wb, one)
        .into_iter()
        .find(|(p, _)| *p == pane)
        .map(|(_, r)| r)
}

/// A box on the page: CSS `left`, `top`, `width` and `height`.
pub type CssBox = [String; 4];

/// Where a pane's card goes: its place, less half the gap all round (the
/// area itself is inset by the other half, so cards are a gap apart and a
/// gap from the edges).
pub fn card_box(r: Rect) -> CssBox {
    [
        format!("calc({}% + var(--pane-gap) / 2)", r.x),
        format!("calc({}% + var(--pane-gap) / 2)", r.y),
        format!("calc({}% - var(--pane-gap))", r.w),
        format!("calc({}% - var(--pane-gap))", r.h),
    ]
}

/// Where a tab's view goes: inside its card's border, under its header
/// (`cards`), or its whole place (one pane, a phone).
pub fn body_box(r: Rect, cards: bool) -> CssBox {
    if !cards {
        return [
            format!("{}%", r.x),
            format!("{}%", r.y),
            format!("{}%", r.w),
            format!("{}%", r.h),
        ];
    }
    [
        format!("calc({}% + var(--pane-gap) / 2 + 1px)", r.x),
        format!(
            "calc({}% + var(--pane-gap) / 2 + var(--pane-header-h) + 1px)",
            r.y
        ),
        format!("calc({}% - var(--pane-gap) - 2px)", r.w),
        format!(
            "calc({}% - var(--pane-gap) - var(--pane-header-h) - 2px)",
            r.h
        ),
    ]
}

/// Whether panes are drawn as cards: more than one pane, on a wide screen.
pub fn cards(wb: &Workbench, one: bool) -> bool {
    !one && wb.pane_count() > 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::HostId;
    use opnterm_core::tabs::TabKind;

    #[test]
    fn a_dropped_tab_takes_the_place_of_another() {
        let mut wb = Workbench::new();
        let first = wb.focused();
        let host = |wb: &mut Workbench, n: &str| wb.open(TabKind::Host(HostId::new()), n.into());
        let [a, b, tool, c] = ["a", "b", "b's Files", "c"].map(|n| host(&mut wb, n));
        let row = |wb: &Workbench, p| wb.pane(p).unwrap().0.to_vec();
        drop_on(&mut wb, &[a], c);
        assert_eq!(row(&wb, first), [b, tool, c, a]);
        assert_eq!(wb.active_tab(), Some(c), "the shown tab stays shown");
        drop_on(&mut wb, &[a], c);
        assert_eq!(row(&wb, first), [b, tool, a, c]);
        drop_on(&mut wb, &[b, tool], c);
        assert_eq!(row(&wb, first), [a, c, b, tool]);
        drop_on(&mut wb, &[b, tool], tool);
        assert_eq!(row(&wb, first), [a, c, b, tool]);
        let (second, d) = wb
            .split_with(
                first,
                opnterm_core::tabs::SplitDir::Horizontal,
                TabKind::Host(HostId::new()),
                "d".into(),
            )
            .unwrap();
        drop_on(&mut wb, &[b, tool], d);
        assert_eq!(row(&wb, second), [b, tool, d]);
        assert_eq!(wb.active_tab(), Some(b));
    }

    #[test]
    fn splits_share_the_area() {
        let mut wb = Workbench::new();
        let h = TabKind::Host(HostId(uuid::Uuid::from_u128(1)));
        let a = wb.open(h, "a".into());
        let p1 = wb.pane_of(a).unwrap();
        assert_eq!(rects(wb.layout()), vec![(p1, Rect::FULL)]);
        let (p2, b) = wb
            .split_with(p1, SplitDir::Horizontal, h, "b".into())
            .unwrap();
        let (p3, c) = wb
            .split_with(p2, SplitDir::Vertical, h, "c".into())
            .unwrap();
        let r = rects(wb.layout());
        assert_eq!(r.len(), 3);
        assert_eq!(
            r[0],
            (
                p1,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 50.0,
                    h: 100.0
                }
            )
        );
        assert_eq!(
            r[1],
            (
                p2,
                Rect {
                    x: 50.0,
                    y: 0.0,
                    w: 50.0,
                    h: 50.0
                }
            )
        );
        assert_eq!(
            r[2],
            (
                p3,
                Rect {
                    x: 50.0,
                    y: 50.0,
                    w: 50.0,
                    h: 50.0
                }
            )
        );
        assert_eq!(rect_of(&wb, c, false), Some(r[2].1));
        assert!(is_shown(&wb, a, false) && is_shown(&wb, b, false) && is_shown(&wb, c, false));
        // A narrow screen: only the focused pane (the last one opened), over
        // everything, with every tab in its strip.
        assert_eq!(shown_rects(&wb, true), vec![(p3, Rect::FULL)]);
        assert_eq!(rect_of(&wb, c, true), Some(Rect::FULL));
        assert_eq!(rect_of(&wb, a, true), None);
        assert!(is_shown(&wb, c, true) && !is_shown(&wb, a, true));
        assert_eq!(pane_tabs(&wb, p3, true), (vec![a, b, c], Some(c)));
        // Showing another tab there brings its pane forward.
        wb.activate(a);
        assert_eq!(shown_rects(&wb, true), vec![(p1, Rect::FULL)]);
        assert!(is_shown(&wb, a, true) && !is_shown(&wb, c, true));
        // A second tab in the first pane hides the first.
        wb.focus(p1);
        let d = wb.open(h, "d".into());
        assert!(!is_shown(&wb, a, false) && is_shown(&wb, d, false));
        assert_eq!(pane_tabs(&wb, p1, false), (vec![a, d], Some(d)));
        // Moving the last tab out of a pane removes it.
        wb.move_tab(c, p1, usize::MAX);
        assert_eq!(rects(wb.layout()).len(), 2);
        assert_eq!(Rect::FULL.key(), [0, 0, 10000, 10000]);
    }

    #[test]
    fn several_panes_are_cards_with_the_body_under_the_header() {
        let mut wb = Workbench::new();
        let h = TabKind::Host(HostId(uuid::Uuid::from_u128(1)));
        let a = wb.open(h, "a".into());
        assert!(!cards(&wb, false));
        let p1 = wb.pane_of(a).unwrap();
        wb.split_with(p1, SplitDir::Horizontal, h, "b".into())
            .unwrap();
        assert!(cards(&wb, false));
        // A phone draws one pane: no cards.
        assert!(!cards(&wb, true));
        let r = Rect {
            x: 50.0,
            y: 0.0,
            w: 50.0,
            h: 100.0,
        };
        assert_eq!(
            card_box(r),
            [
                "calc(50% + var(--pane-gap) / 2)",
                "calc(0% + var(--pane-gap) / 2)",
                "calc(50% - var(--pane-gap))",
                "calc(100% - var(--pane-gap))",
            ]
        );
        assert_eq!(
            body_box(r, true)[1],
            "calc(0% + var(--pane-gap) / 2 + var(--pane-header-h) + 1px)"
        );
        assert_eq!(
            body_box(r, true)[3],
            "calc(100% - var(--pane-gap) - var(--pane-header-h) - 2px)"
        );
        assert_eq!(body_box(Rect::FULL, false), ["0%", "0%", "100%", "100%"]);
    }
}
