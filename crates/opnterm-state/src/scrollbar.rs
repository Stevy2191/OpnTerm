// SPDX-License-Identifier: GPL-3.0-or-later
//! The terminal scroll bar's logic: when it shows, where its thumb sits and
//! how clicks and drags on it turn into a scrollback position.
//!
//! Positions are in pixels along the track (0 at its top) and in lines of
//! display offset (0 = following live output, `history` = the oldest line at
//! the top). The UI paints and hit-tests with these; nothing here knows about
//! GPUI.

/// Settings > Terminal > Scroll bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollBarMode {
    /// Shown whenever there is scrollback.
    Always,
    /// Shown while scrolling or while the pointer is over the right edge,
    /// hidden again shortly after.
    #[default]
    WhenScrolling,
    /// Never shown; the wheel still scrolls.
    Never,
}

impl ScrollBarMode {
    /// The choices, in the order Settings lists them.
    pub const ALL: [ScrollBarMode; 3] = [
        ScrollBarMode::Always,
        ScrollBarMode::WhenScrolling,
        ScrollBarMode::Never,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ScrollBarMode::Always => "always",
            ScrollBarMode::WhenScrolling => "when-scrolling",
            ScrollBarMode::Never => "never",
        }
    }

    /// The mode for a settings value; unknown values give the default.
    pub fn from_key(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|m| m.key() == s)
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            ScrollBarMode::Always => "Always",
            ScrollBarMode::WhenScrolling => "When scrolling",
            ScrollBarMode::Never => "Never",
        }
    }
}

/// How long "When scrolling" keeps the bar up after the last scroll.
pub const SCROLL_BAR_LINGER: std::time::Duration = std::time::Duration::from_millis(1500);

/// The smallest thumb, in pixels, so a long scrollback stays grabbable.
pub const MIN_THUMB: f32 = 24.0;

/// Whether the bar can show at all: there is scrollback, the screen is the
/// normal one (full-screen programs on the alternate screen have none) and
/// the setting is not Never.
pub fn bar_available(mode: ScrollBarMode, history: usize, alt_screen: bool) -> bool {
    mode != ScrollBarMode::Never && history > 0 && !alt_screen
}

/// Whether the bar is drawn now. `active`: the pointer is over it, it is
/// being dragged, or the view scrolled within [`SCROLL_BAR_LINGER`].
pub fn bar_visible(mode: ScrollBarMode, history: usize, alt_screen: bool, active: bool) -> bool {
    bar_available(mode, history, alt_screen) && (mode == ScrollBarMode::Always || active)
}

/// The scrollback as the bar sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollPos {
    /// Lines in history (above the screen).
    pub history: usize,
    /// Visible rows.
    pub rows: usize,
    /// Lines scrolled up into history (0 = live).
    pub offset: usize,
}

/// The thumb, in pixels from the top of the track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thumb {
    pub top: f32,
    pub height: f32,
}

impl Thumb {
    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }
}

/// Where a press on the track landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackHit {
    /// Above the thumb: page up.
    Above,
    /// On the thumb: start dragging it.
    Thumb,
    /// Below the thumb: page down.
    Below,
}

impl ScrollPos {
    /// The offset clamped to the history.
    fn clamped(&self) -> usize {
        self.offset.min(self.history)
    }

    /// The thumb on a track `track` pixels tall: its height is the visible
    /// share of all lines (at least [`MIN_THUMB`]), and it sits at the
    /// bottom while following output. `None` without scrollback or rows.
    pub fn thumb(&self, track: f32) -> Option<Thumb> {
        if self.history == 0 || self.rows == 0 || track <= 0.0 {
            return None;
        }
        let total = (self.history + self.rows) as f32;
        let height = (track * self.rows as f32 / total).max(MIN_THUMB).min(track);
        let travel = track - height;
        let from_top = (self.history - self.clamped()) as f32 / self.history as f32;
        Some(Thumb {
            top: travel * from_top,
            height,
        })
    }

    /// What a press at `y` (track pixels) on a track `track` tall hits.
    pub fn hit(&self, track: f32, y: f32) -> Option<TrackHit> {
        let t = self.thumb(track)?;
        Some(if y < t.top {
            TrackHit::Above
        } else if y > t.bottom() {
            TrackHit::Below
        } else {
            TrackHit::Thumb
        })
    }

    /// The offset after paging once toward `hit` (a screen less one line,
    /// so a line of context stays), clamped to the history.
    pub fn page(&self, hit: TrackHit) -> usize {
        let step = self.rows.saturating_sub(1).max(1);
        match hit {
            TrackHit::Above => (self.clamped() + step).min(self.history),
            TrackHit::Below => self.clamped().saturating_sub(step),
            TrackHit::Thumb => self.clamped(),
        }
    }

    /// The offset for a thumb dragged `dy` pixels (down is positive) from
    /// where it was when the drag started at `start_offset`, on a track
    /// `track` pixels tall. Clamped to the history.
    pub fn drag(&self, track: f32, start_offset: usize, dy: f32) -> usize {
        let start = start_offset.min(self.history);
        let Some(t) = self.thumb(track) else {
            return start;
        };
        let travel = track - t.height;
        if travel <= 0.0 {
            return start;
        }
        let lines = (dy / travel * self.history as f32).round();
        let next = start as f32 - lines;
        next.clamp(0.0, self.history as f32) as usize
    }

    /// Where line `line` (negative = history, 0 = top of the live screen)
    /// sits on a track `track` pixels tall, for marking Find matches.
    pub fn line_y(&self, track: f32, line: i32) -> f32 {
        let total = (self.history + self.rows).max(1) as f32;
        let index = (i64::from(line) + self.history as i64).max(0) as f32;
        (index / total * track).clamp(0.0, track)
    }

    /// Track positions for Find matches on `lines`: whole pixels, top
    /// first, at most one per pixel row so a large result set stays cheap
    /// to draw.
    pub fn match_marks(&self, track: f32, lines: impl IntoIterator<Item = i32>) -> Vec<f32> {
        let mut ys: Vec<f32> = lines
            .into_iter()
            .map(|l| self.line_y(track, l).floor())
            .collect();
        ys.sort_by(f32::total_cmp);
        ys.dedup();
        ys
    }
}
