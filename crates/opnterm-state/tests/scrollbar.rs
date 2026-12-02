// SPDX-License-Identifier: GPL-3.0-or-later
//! The terminal scroll bar's geometry, clicks, drags and visibility.

use opnterm_state::scrollbar::{
    MIN_THUMB, ScrollBarMode, ScrollPos, TrackHit, bar_available, bar_visible,
};
use opnterm_state::{Settings, SettingsFile, TerminalPrefs};

fn pos(history: usize, rows: usize, offset: usize) -> ScrollPos {
    ScrollPos {
        history,
        rows,
        offset,
    }
}

#[test]
fn no_thumb_without_scrollback() {
    assert_eq!(pos(0, 24, 0).thumb(400.0), None);
    assert_eq!(pos(100, 0, 0).thumb(400.0), None);
    assert_eq!(pos(100, 24, 0).thumb(0.0), None);
    assert_eq!(pos(0, 24, 0).hit(400.0, 10.0), None);
}

#[test]
fn thumb_size_is_the_visible_share() {
    // 76 history + 24 rows: the screen is a quarter of all lines.
    let t = pos(76, 24, 0).thumb(400.0).unwrap();
    assert!((t.height - 96.0).abs() < 0.01);
    // Following output: at the bottom.
    assert!((t.bottom() - 400.0).abs() < 0.01);
}

#[test]
fn thumb_has_a_minimum_size_and_fits_the_track() {
    let t = pos(100_000, 24, 0).thumb(400.0).unwrap();
    assert_eq!(t.height, MIN_THUMB);
    assert!((t.bottom() - 400.0).abs() < 0.01);
    // A track shorter than the minimum: the thumb fills it.
    let t = pos(100_000, 24, 0).thumb(10.0).unwrap();
    assert_eq!(t.height, 10.0);
    assert_eq!(t.top, 0.0);
}

#[test]
fn thumb_position_follows_the_offset() {
    let p = pos(300, 100, 300);
    let top = p.thumb(400.0).unwrap();
    assert_eq!(top.top, 0.0);
    let mid = pos(300, 100, 150).thumb(400.0).unwrap();
    assert!((mid.top - 150.0).abs() < 0.01, "{mid:?}");
    // An offset past the history is clamped to the top.
    assert_eq!(pos(300, 100, 900).thumb(400.0).unwrap().top, 0.0);
}

#[test]
fn track_clicks_page_and_clamp() {
    // Thumb at the bottom (300..400).
    let p = pos(300, 100, 0);
    assert_eq!(p.hit(400.0, 50.0), Some(TrackHit::Above));
    assert_eq!(p.hit(400.0, 350.0), Some(TrackHit::Thumb));
    assert_eq!(p.page(TrackHit::Above), 99);
    assert_eq!(p.page(TrackHit::Below), 0);
    assert_eq!(p.page(TrackHit::Thumb), 0);
    // Near the top: paging up stops at the oldest line.
    assert_eq!(pos(300, 100, 250).page(TrackHit::Above), 300);
    // Scrolled to the top: the thumb is at 0..100, below pages down.
    let p = pos(300, 100, 300);
    assert_eq!(p.hit(400.0, 200.0), Some(TrackHit::Below));
    assert_eq!(p.page(TrackHit::Below), 201);
    // A one-row screen still moves.
    assert_eq!(pos(10, 1, 0).page(TrackHit::Above), 1);
}

#[test]
fn dragging_maps_pixels_to_lines_and_clamps() {
    // Thumb 100 tall on a 400 track: 300 px of travel for 300 lines.
    let p = pos(300, 100, 0);
    assert_eq!(p.drag(400.0, 0, -150.0), 150);
    assert_eq!(p.drag(400.0, 150, 30.0), 120);
    assert_eq!(p.drag(400.0, 0, 10.0), 0);
    assert_eq!(p.drag(400.0, 0, -5000.0), 300);
    assert_eq!(p.drag(400.0, 300, 5000.0), 0);
    assert_eq!(p.drag(400.0, 0, 0.0), 0);
    // No travel (the thumb fills the track): nothing moves.
    assert_eq!(pos(300, 100, 7).drag(10.0, 7, -50.0), 7);
    // No scrollback.
    assert_eq!(pos(0, 24, 0).drag(400.0, 0, -50.0), 0);
}

#[test]
fn match_marks_are_on_the_track_and_deduplicated() {
    let p = pos(300, 100, 0);
    // Oldest line at the top, last screen line near the bottom.
    assert_eq!(p.line_y(400.0, -300), 0.0);
    assert_eq!(p.line_y(400.0, 0), 300.0);
    assert!(p.line_y(400.0, 99) < 400.0);
    assert_eq!(p.line_y(400.0, -9999), 0.0);
    // Lines in the same pixel row collapse into one mark, sorted.
    let marks = p.match_marks(400.0, [0, -300, 0, -299]);
    assert_eq!(marks, vec![0.0, 1.0, 300.0]);
}

#[test]
fn visibility_by_mode_screen_and_activity() {
    use ScrollBarMode::*;
    assert!(bar_available(Always, 10, false));
    assert!(!bar_available(Always, 0, false));
    assert!(!bar_available(Always, 10, true), "alternate screen");
    assert!(!bar_available(Never, 10, false));
    assert!(bar_visible(Always, 10, false, false));
    assert!(!bar_visible(WhenScrolling, 10, false, false));
    assert!(bar_visible(WhenScrolling, 10, false, true));
    assert!(!bar_visible(WhenScrolling, 10, true, true));
    assert!(!bar_visible(Never, 10, false, true));
}

#[test]
fn mode_keys_round_trip_and_default() {
    for m in ScrollBarMode::ALL {
        assert_eq!(ScrollBarMode::from_key(m.key()), m);
    }
    assert_eq!(
        ScrollBarMode::from_key("sideways"),
        ScrollBarMode::WhenScrolling
    );
    assert_eq!(ScrollBarMode::default(), ScrollBarMode::WhenScrolling);
    assert_eq!(
        TerminalPrefs::DEFAULT.scroll_bar,
        ScrollBarMode::WhenScrolling
    );
}

#[test]
fn scroll_bar_setting_is_saved() {
    let file = SettingsFile::parse("{}");
    assert_eq!(file.settings.scroll_bar, ScrollBarMode::WhenScrolling);
    let s = Settings {
        scroll_bar: ScrollBarMode::Never,
        ..Settings::default()
    };
    let back = SettingsFile::parse(&SettingsFile::new(s.clone()).to_json());
    assert_eq!(back.settings.scroll_bar, ScrollBarMode::Never);
    assert_eq!(s.terminal_prefs().scroll_bar, ScrollBarMode::Never);
    let bad = SettingsFile::parse(r#"{"scroll_bar": 3}"#);
    assert_eq!(bad.settings.scroll_bar, ScrollBarMode::WhenScrolling);
}
