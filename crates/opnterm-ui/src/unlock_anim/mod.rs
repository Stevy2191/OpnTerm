// SPDX-License-Identifier: GPL-3.0-or-later
//! The unlock animation (Settings > Appearance > Unlock animation): a
//! full-window overlay drawn with GPUI quads, paths and soft shadows that
//! plays over the change from the unlock dialog to the Dashboard.
//!
//! - The list, names and timings are shared with the web client
//!   ([`opnterm_skin::unlock`]); each animation is drawn by its own file here.
//! - It starts only after the vault is unlocked, so it never delays
//!   anything; the Dashboard is already built underneath.
//! - Any click or key (Escape too) ends it at once; it never takes input
//!   once it ends, and requests frames only while it is alive.
//! - It is skipped when the system asks for reduced motion
//!   ([`opnterm_sysevents::reduce_motion`], read off the UI thread).

mod live_wire;
mod molten_pour;
mod pressure_release;
mod real_blood;
mod torn_open;

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext, BorderStyle, Bounds, BoxShadow, Context, Corners, Entity, EventEmitter,
    FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels, Point,
    Render, Rgba, SharedString, Styled, Task, TextAlign, TextRun, Window, canvas, div, fill, font,
    point, px, quad, size,
};
use opnterm_core::model::WorkspaceKind;
use opnterm_skin::{UnlockAnimation, UnlockStyle};
use opnterm_state::AppData;

use crate::settings::AppSettings;
use crate::theme::Theme;

// ----- what plays (pure) -----

/// The animation to play after an unlock: none when the system asks for
/// reduced motion or the setting is Off.
pub fn choose(
    setting: UnlockAnimation,
    skin: Option<UnlockStyle>,
    reduce_motion: bool,
) -> Option<UnlockStyle> {
    if reduce_motion {
        return None;
    }
    setting.resolve(skin)
}

/// Where a playing animation stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playback {
    pub style: UnlockStyle,
    started: Instant,
    skipped: bool,
}

impl Playback {
    pub fn new(style: UnlockStyle, now: Instant) -> Self {
        Playback {
            style,
            started: now,
            skipped: false,
        }
    }

    pub fn duration(&self) -> Duration {
        Duration::from_millis(u64::from(self.style.duration_ms()))
    }

    /// Milliseconds since the start, capped at the duration.
    pub fn elapsed_ms(&self, now: Instant) -> f32 {
        let d = now
            .saturating_duration_since(self.started)
            .min(self.duration());
        d.as_secs_f32() * 1000.0
    }

    /// A click or a key: it ends at once.
    pub fn skip(&mut self) {
        self.skipped = true;
    }

    pub fn finished(&self, now: Instant) -> bool {
        self.skipped || now.saturating_duration_since(self.started) >= self.duration()
    }
}

/// Real steps shown by Torn open's boot lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BootInfo {
    /// Hosts in the unlocked workspaces.
    pub hosts: usize,
    /// The server of an unlocked server workspace ("term.example.com").
    pub server: Option<String>,
}

impl BootInfo {
    pub fn from_data(data: &AppData) -> Self {
        let mut info = BootInfo::default();
        for ws in data.workspaces() {
            let Some(snap) = data.snapshot(ws.id) else {
                continue;
            };
            info.hosts += snap.hosts.len();
            if info.server.is_none()
                && let WorkspaceKind::Server { url } = &ws.kind
            {
                info.server = Some(server_host(url));
            }
        }
        info
    }

    /// The boot lines: (text, status).
    pub fn lines(&self) -> Vec<(String, &'static str)> {
        let hosts = match self.hosts {
            1 => "Loading 1 host".to_string(),
            n => format!("Loading {n} hosts"),
        };
        let mut v = vec![("Unlocking vault".to_string(), "ok"), (hosts, "done")];
        if let Some(s) = &self.server {
            v.push((format!("Syncing with {s}"), "ok"));
        }
        v
    }
}

/// "https://term.example.com:8443/x" → "term.example.com".
fn server_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(v6),
        None => host.split(':').next().unwrap_or(host),
    };
    host.to_string()
}

// ----- reduced motion, read off the UI thread -----

/// 0: not read yet, 1: no, 2: reduce.
static REDUCE_MOTION: AtomicU8 = AtomicU8::new(0);
static READING: AtomicBool = AtomicBool::new(false);

/// Reads the system's reduced-motion setting in the background, so the
/// answer is ready when the vault unlocks (called when the unlock dialog
/// opens, and after each animation for the next time).
pub fn prefetch_reduce_motion() {
    if READING.swap(true, Ordering::AcqRel) {
        return;
    }
    let started = std::thread::Builder::new()
        .name("opnterm-reduce-motion".into())
        .spawn(|| {
            let v = env_override().or_else(opnterm_sysevents::reduce_motion);
            REDUCE_MOTION.store(
                match v {
                    Some(true) => 2,
                    _ => 1,
                },
                Ordering::Release,
            );
            READING.store(false, Ordering::Release);
        });
    if started.is_err() {
        READING.store(false, Ordering::Release);
    }
}

/// `OPNTERM_REDUCE_MOTION=1` (or `0`) overrides the system, for testing.
fn env_override() -> Option<bool> {
    match std::env::var("OPNTERM_REDUCE_MOTION").ok()?.trim() {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

/// Whether to skip for reduced motion: also while the setting has not been
/// read yet (that unlock plays nothing rather than risk the motion).
pub fn system_reduces_motion() -> bool {
    REDUCE_MOTION.load(Ordering::Acquire) != 1
}

// ----- the overlay -----

/// The animation has ended (played through or skipped): drop the overlay.
pub struct UnlockOverlayDone;

/// The full-window overlay. The app shows it above everything and drops
/// it on [`UnlockOverlayDone`].
pub struct UnlockOverlay {
    playback: Playback,
    info: Rc<BootInfo>,
    /// The skin when it started, cloned once (not on every frame).
    theme: Rc<Theme>,
    done: bool,
    _timer: Task<()>,
}

impl EventEmitter<UnlockOverlayDone> for UnlockOverlay {}

impl UnlockOverlay {
    /// The overlay for an unlock that just happened, or `None` when nothing
    /// should play (Off, or reduced motion).
    pub fn start(data: &Entity<AppData>, cx: &mut App) -> Option<Entity<UnlockOverlay>> {
        let setting = AppSettings::get(cx).unlock_animation;
        let skin = Theme::get(cx).variants.unlock;
        let reduce = system_reduces_motion();
        // Read it again for the next unlock (the setting may change).
        prefetch_reduce_motion();
        let style = choose(setting, skin, reduce)?;
        let info = BootInfo::from_data(data.read(cx));
        Some(cx.new(|cx| UnlockOverlay::new(style, info, cx)))
    }

    pub fn new(style: UnlockStyle, info: BootInfo, cx: &mut Context<Self>) -> Self {
        let playback = Playback::new(style, Instant::now());
        let duration = playback.duration();
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            let _ = this.update(cx, |this, cx| this.finish(cx));
        });
        UnlockOverlay {
            playback,
            info: Rc::new(info),
            theme: Rc::new(Theme::get(cx).clone()),
            done: false,
            _timer: timer,
        }
    }

    pub fn style(&self) -> UnlockStyle {
        self.playback.style
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// A click or a key ends it at once.
    pub fn skip(&mut self, cx: &mut Context<Self>) {
        self.playback.skip();
        self.finish(cx);
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        if !self.done {
            self.done = true;
            cx.emit(UnlockOverlayDone);
            cx.notify();
        }
    }
}

impl Render for UnlockOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.done || self.playback.finished(Instant::now()) {
            return div().into_any_element();
        }
        let theme = self.theme.clone();
        let playback = self.playback;
        let info = self.info.clone();
        div()
            .id("unlock-animation")
            .absolute()
            .inset_0()
            .occlude()
            .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.skip(cx);
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let t = playback.elapsed_ms(Instant::now());
                        let f = Frame {
                            t,
                            b: bounds,
                            theme: &theme,
                            info: &info,
                        };
                        match playback.style {
                            UnlockStyle::MoltenPour => molten_pour::paint(&f, window, cx),
                            UnlockStyle::TornOpen => torn_open::paint(&f, window, cx),
                            UnlockStyle::PressureRelease => pressure_release::paint(&f, window, cx),
                            UnlockStyle::RealBlood => real_blood::paint(&f, window, cx),
                            UnlockStyle::LiveWire => live_wire::paint(&f, window, cx),
                        }
                        // The next frame, only while the overlay is alive.
                        window.request_animation_frame();
                    },
                )
                .size_full(),
            )
            .when(playback.style == UnlockStyle::PressureRelease, |d| {
                let t = playback.elapsed_ms(Instant::now());
                let theme = self.theme.clone();
                let info = self.info.clone();
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(pressure_release::steam_opacity(t))
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, _, window, _| {
                                    let f = Frame {
                                        t: playback.elapsed_ms(Instant::now()),
                                        b: bounds,
                                        theme: &theme,
                                        info: &info,
                                    };
                                    pressure_release::paint_steam(&f, window);
                                },
                            )
                            .size_full(),
                        ),
                )
            })
            .into_any_element()
    }
}

// ----- drawing helpers shared by the animations -----

/// One frame: the time since the start (ms), the window's bounds and the
/// current skin.
pub(crate) struct Frame<'a> {
    pub t: f32,
    pub b: Bounds<Pixels>,
    pub theme: &'a Theme,
    pub info: &'a BootInfo,
}

impl Frame<'_> {
    pub fn w(&self) -> f32 {
        f32::from(self.b.size.width)
    }
    pub fn h(&self) -> f32 {
        f32::from(self.b.size.height)
    }
    /// A point relative to the window's top left.
    pub fn p(&self, x: f32, y: f32) -> Point<Pixels> {
        point(self.b.origin.x + px(x), self.b.origin.y + px(y))
    }
    pub fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(self.p(x, y), size(px(w.max(0.0)), px(h.max(0.0))))
    }
    /// Progress through `[start, start + len)` ms, 0..1.
    pub fn span(&self, start: f32, len: f32) -> f32 {
        ((self.t - start) / len.max(1.0)).clamp(0.0, 1.0)
    }
    /// Progress through a named phase of the shared list.
    pub fn phase(&self, style: UnlockStyle, name: &str) -> f32 {
        style.phase(name).map_or(0.0, |p| p.progress(self.t))
    }
    /// The unlock dialog's place (440 × 236, centred), where the cards are
    /// drawn so the first frame matches the dialog that just closed.
    pub fn card(&self) -> (f32, f32, f32, f32) {
        let w = 440.0_f32.min(self.w() - 32.0).max(120.0);
        let h = 236.0_f32.min(self.h() - 32.0).max(120.0);
        ((self.w() - w) / 2.0, (self.h() - h) / 2.0, w, h)
    }

    pub fn fill(
        &self,
        window: &mut Window,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        c: impl Into<gpui::Background>,
    ) {
        window.paint_quad(fill(self.rect(x, y, w, h), c));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rounded(
        &self,
        window: &mut Window,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        bg: impl Into<gpui::Background>,
        border: Option<(f32, Hsla)>,
    ) {
        let (bw, bc) = border.unwrap_or((0.0, gpui::transparent_black()));
        window.paint_quad(quad(
            self.rect(x, y, w, h),
            Corners::all(px(r.min(w / 2.0).min(h / 2.0).max(0.0))),
            bg,
            px(bw),
            bc,
            BorderStyle::Solid,
        ));
    }

    pub fn circle(&self, window: &mut Window, cx: f32, cy: f32, r: f32, c: Hsla) {
        if r > 0.0 {
            self.rounded(window, cx - r, cy - r, r * 2.0, r * 2.0, r, c, None);
        }
    }

    /// A blurred rounded rectangle (soft glow, steam, liquid edges).
    #[allow(clippy::too_many_arguments)]
    pub fn soft(
        &self,
        window: &mut Window,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        c: Hsla,
        blur: f32,
        spread: f32,
    ) {
        if c.a <= 0.0 {
            return;
        }
        window.paint_drop_shadows(
            self.rect(x, y, w, h),
            Corners::all(px(r.min(w / 2.0).min(h / 2.0).max(0.0))),
            &[BoxShadow {
                color: c,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(blur),
                spread_radius: px(spread),
                inset: false,
            }],
        );
    }

    /// A soft round blob centred on (cx, cy).
    pub fn blob(&self, window: &mut Window, cx: f32, cy: f32, r: f32, c: Hsla, blur: f32) {
        if r > 0.0 {
            self.soft(window, cx - r, cy - r, r * 2.0, r * 2.0, r, c, blur, 0.0);
        }
    }

    pub fn polygon(&self, window: &mut Window, pts: &[(f32, f32)], c: impl Into<gpui::Background>) {
        if pts.len() < 3 {
            return;
        }
        let mut pb = PathBuilder::fill();
        pb.move_to(self.p(pts[0].0, pts[0].1));
        for &(x, y) in &pts[1..] {
            pb.line_to(self.p(x, y));
        }
        pb.close();
        if let Ok(path) = pb.build() {
            window.paint_path(path, c);
        }
    }

    pub fn polyline(
        &self,
        window: &mut Window,
        pts: &[(f32, f32)],
        width: f32,
        c: impl Into<gpui::Background>,
    ) {
        if pts.len() < 2 || width <= 0.0 {
            return;
        }
        let mut pb = PathBuilder::stroke(px(width));
        pb.move_to(self.p(pts[0].0, pts[0].1));
        for &(x, y) in &pts[1..] {
            pb.line_to(self.p(x, y));
        }
        if let Ok(path) = pb.build() {
            window.paint_path(path, c);
        }
    }

    /// One line of text with its top left at (x, y).
    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &self,
        window: &mut Window,
        cx: &mut App,
        s: impl Into<SharedString>,
        x: f32,
        y: f32,
        size: f32,
        c: Hsla,
        family: &SharedString,
        weight: FontWeight,
    ) {
        let s: SharedString = s.into();
        if s.is_empty() || c.a <= 0.0 {
            return;
        }
        let mut f = font(family.clone());
        f.weight = weight;
        let run = TextRun {
            len: s.len(),
            font: f,
            color: c,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(s, px(size), &[run], None);
        let _ = line.paint(
            self.p(x, y),
            px(size * 1.4),
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }

    /// The width a line of text takes.
    pub fn text_width(
        &self,
        window: &mut Window,
        s: &str,
        size: f32,
        family: &SharedString,
    ) -> f32 {
        if s.is_empty() {
            return 0.0;
        }
        let run = TextRun {
            len: s.len(),
            font: font(family.clone()),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(
            SharedString::from(s.to_string()),
            px(size),
            &[run],
            None,
        );
        f32::from(line.width)
    }
}

/// Paints `f` with everything clipped to the rectangle (x, y, w, h).
pub(crate) fn clipped(
    frame: &Frame,
    window: &mut Window,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    f: impl FnOnce(&mut Window),
) {
    let mask = gpui::ContentMask {
        bounds: frame.rect(x, y, w, h),
    };
    window.with_content_mask(Some(mask), f);
}

/// `#rrggbb` with an alpha.
pub(crate) fn hex(rgb: u32, a: f32) -> Hsla {
    let mut c: Hsla = gpui::rgb(rgb).into();
    c.a = a.clamp(0.0, 1.0);
    c
}

/// A colour with its alpha multiplied by `a`.
pub(crate) fn alpha(c: Hsla, a: f32) -> Hsla {
    c.opacity(a.clamp(0.0, 1.0))
}

/// Mixes two colours in RGB.
pub(crate) fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let (x, y): (Rgba, Rgba) = (a.into(), b.into());
    Rgba {
        r: x.r + (y.r - x.r) * t,
        g: x.g + (y.g - x.g) * t,
        b: x.b + (y.b - x.b) * t,
        a: x.a + (y.a - x.a) * t,
    }
    .into()
}

pub(crate) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// A CSS `cubic-bezier(x1, y1, x2, y2)` timing curve at `t` (0..1).
pub(crate) fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let curve = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // Solve x(s) = t by bisection (monotonic in s for x1, x2 in 0..1).
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..22 {
        let mid = (lo + hi) / 2.0;
        if curve(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    curve(y1, y2, (lo + hi) / 2.0)
}

pub(crate) fn ease_in(t: f32) -> f32 {
    bezier(0.42, 0.0, 1.0, 1.0, t)
}

pub(crate) fn ease_out(t: f32) -> f32 {
    bezier(0.0, 0.0, 0.58, 1.0, t)
}

/// The mock-ups' repeatable "random" numbers: 0..m for index `i`.
pub(crate) fn rnd(i: f32, seed: f32, m: f32) -> f32 {
    let v = (i * seed).sin() * 43758.547;
    (v.rem_euclid(1.0)) * m
}

/// Rotates (x, y) by `deg` degrees around (cx, cy).
pub(crate) fn rotate(p: (f32, f32), c: (f32, f32), deg: f32) -> (f32, f32) {
    let (s, co) = deg.to_radians().sin_cos();
    let (dx, dy) = (p.0 - c.0, p.1 - c.1);
    (c.0 + dx * co - dy * s, c.1 + dx * s + dy * co)
}

/// The first `frac` (0..1) of a polyline, by length.
pub(crate) fn partial(pts: &[(f32, f32)], frac: f32) -> Vec<(f32, f32)> {
    let total = length(pts);
    let want = total * frac.clamp(0.0, 1.0);
    let mut out = Vec::with_capacity(pts.len());
    let Some(&first) = pts.first() else {
        return out;
    };
    out.push(first);
    let mut run = 0.0;
    for w in pts.windows(2) {
        let seg = dist(w[0], w[1]);
        if run + seg >= want {
            let k = if seg > 0.0 { (want - run) / seg } else { 0.0 };
            out.push((lerp(w[0].0, w[1].0, k), lerp(w[0].1, w[1].1, k)));
            return out;
        }
        run += seg;
        out.push(w[1]);
    }
    out
}

/// The part of a polyline between fractions `a` and `b` of its length.
pub(crate) fn segment(pts: &[(f32, f32)], a: f32, b: f32) -> Vec<(f32, f32)> {
    let a = a.clamp(0.0, 1.0);
    let b = b.clamp(a, 1.0);
    let head = partial(pts, b);
    let total = length(pts);
    let skip = total * a;
    let mut out = Vec::new();
    let mut run = 0.0;
    for w in head.windows(2) {
        let seg = dist(w[0], w[1]);
        if run + seg >= skip {
            if out.is_empty() {
                let k = if seg > 0.0 { (skip - run) / seg } else { 0.0 };
                out.push((lerp(w[0].0, w[1].0, k), lerp(w[0].1, w[1].1, k)));
            }
            out.push(w[1]);
        }
        run += seg;
    }
    out
}

pub(crate) fn length(pts: &[(f32, f32)]) -> f32 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
}

/// The generic card (Molten pour, Torn open): the unlock dialog as it was
/// when it closed, "Unlocking…" on its button.
pub(crate) struct CardLook {
    pub bg: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub input: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
}

impl CardLook {
    pub fn from_theme(t: &Theme) -> Self {
        CardLook {
            bg: t.bg_sidebar,
            border: t.border,
            text: t.text,
            muted: t.text_muted,
            input: t.bg_input,
            accent: t.accent,
            accent_text: t.accent_text,
        }
    }
}

/// The dialog's frame at (x, y, w, h), with nothing inside.
pub(crate) fn card_frame(
    f: &Frame,
    window: &mut Window,
    (x, y, w, h): (f32, f32, f32, f32),
    look: &CardLook,
) {
    f.soft(
        window,
        x,
        y + 10.0,
        w,
        h,
        14.0,
        hex(0x000000, 0.35),
        24.0,
        0.0,
    );
    f.rounded(window, x, y, w, h, 14.0, look.bg, Some((1.0, look.border)));
}

/// The dialog's contents: title, field, buttons. `a` fades them.
pub(crate) fn card_contents(
    f: &Frame,
    window: &mut Window,
    cx: &mut App,
    (x, y, w, _h): (f32, f32, f32, f32),
    look: &CardLook,
    a: f32,
    dy: f32,
) {
    if a <= 0.0 {
        return;
    }
    let ui = f.theme.ui_font.clone();
    let title = f.theme.strings.get("unlock", false).to_string();
    let y = y + dy;
    f.text(
        window,
        cx,
        title,
        x + 22.0,
        y + 20.0,
        17.0,
        alpha(look.text, a),
        &ui,
        FontWeight::SEMIBOLD,
    );
    f.text(
        window,
        cx,
        "Master password",
        x + 22.0,
        y + 56.0,
        12.0,
        alpha(look.muted, a),
        &ui,
        FontWeight::NORMAL,
    );
    f.rounded(
        window,
        x + 22.0,
        y + 78.0,
        w - 44.0,
        34.0,
        8.0,
        alpha(look.input, a),
        Some((1.0, alpha(look.border, a))),
    );
    for i in 0..10 {
        f.circle(
            window,
            x + 38.0 + i as f32 * 12.0,
            y + 95.0,
            3.0,
            alpha(look.muted, a),
        );
    }
    // Footer: a line, Cancel and the primary button.
    f.fill(
        window,
        x + 1.0,
        y + 150.0,
        w - 2.0,
        1.0,
        alpha(look.border, a),
    );
    let bw = 112.0;
    f.rounded(
        window,
        x + w - 22.0 - bw,
        y + 170.0,
        bw,
        32.0,
        8.0,
        alpha(look.accent, a),
        None,
    );
    f.text(
        window,
        cx,
        "Unlocking\u{2026}",
        x + w - 22.0 - bw + 18.0,
        y + 177.0,
        13.0,
        alpha(look.accent_text, a),
        &ui,
        FontWeight::SEMIBOLD,
    );
    f.rounded(
        window,
        x + w - 22.0 - bw - 92.0,
        y + 170.0,
        82.0,
        32.0,
        8.0,
        gpui::transparent_black(),
        Some((1.0, alpha(look.border, a))),
    );
    f.text(
        window,
        cx,
        f.theme.strings.get("cancel", false).to_string(),
        x + w - 22.0 - bw - 76.0,
        y + 177.0,
        13.0,
        alpha(look.muted, a),
        &ui,
        FontWeight::NORMAL,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choose_respects_reduced_motion_and_off() {
        use UnlockAnimation::*;
        use UnlockStyle::*;
        assert_eq!(choose(MatchSkin, None, false), Some(MoltenPour));
        assert_eq!(choose(MatchSkin, Some(RealBlood), false), Some(RealBlood));
        assert_eq!(
            choose(Specific(TornOpen), Some(RealBlood), false),
            Some(TornOpen)
        );
        assert_eq!(choose(Off, None, false), None);
        // Reduced motion skips every choice.
        for a in UnlockAnimation::ALL {
            assert_eq!(choose(a, Some(LiveWire), true), None, "{a:?}");
        }
    }

    #[test]
    fn playback_ends_on_time_or_when_skipped() {
        let t0 = Instant::now();
        let mut p = Playback::new(UnlockStyle::TornOpen, t0);
        assert_eq!(p.duration(), Duration::from_millis(2550));
        assert!(!p.finished(t0));
        assert!(!p.finished(t0 + Duration::from_millis(2549)));
        assert!(p.finished(t0 + Duration::from_millis(2550)));
        assert_eq!(p.elapsed_ms(t0 + Duration::from_secs(60)), 2550.0);
        assert!((p.elapsed_ms(t0 + Duration::from_millis(500)) - 500.0).abs() < 0.01);
        // A click or a key: finished at once, whatever the time.
        p.skip();
        assert!(p.finished(t0));
        // Every animation ends within the plan's limit.
        for s in UnlockStyle::ALL {
            let p = Playback::new(s, t0);
            assert!(p.finished(t0 + Duration::from_millis(3500)), "{s:?}");
        }
    }

    #[test]
    fn boot_lines_use_real_steps() {
        let info = BootInfo {
            hosts: 14,
            server: None,
        };
        let lines: Vec<_> = info.lines().into_iter().map(|(t, _)| t).collect();
        assert_eq!(lines, ["Unlocking vault", "Loading 14 hosts"]);
        let info = BootInfo {
            hosts: 1,
            server: Some("term.s6node.com".into()),
        };
        let lines: Vec<_> = info.lines().into_iter().map(|(t, _)| t).collect();
        assert_eq!(
            lines,
            [
                "Unlocking vault",
                "Loading 1 host",
                "Syncing with term.s6node.com"
            ]
        );
    }

    #[test]
    fn server_host_from_url() {
        assert_eq!(server_host("https://term.s6node.com"), "term.s6node.com");
        assert_eq!(
            server_host("https://term.example.com:8443/x?y"),
            "term.example.com"
        );
        assert_eq!(server_host("http://[::1]:8080/"), "::1");
        assert_eq!(server_host("term.local"), "term.local");
    }

    #[test]
    fn timing_curves() {
        assert_eq!(bezier(0.5, 0.0, 0.3, 1.0, 0.0), 0.0);
        assert_eq!(bezier(0.5, 0.0, 0.3, 1.0, 1.0), 1.0);
        // Linear when the control points sit on the diagonal.
        assert!((bezier(0.25, 0.25, 0.75, 0.75, 0.3) - 0.3).abs() < 1e-3);
        assert!(ease_in(0.5) < 0.5 && ease_out(0.5) > 0.5);
        let line = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        assert_eq!(partial(&line, 0.5), vec![(0.0, 0.0), (10.0, 0.0)]);
        assert_eq!(partial(&line, 0.25), vec![(0.0, 0.0), (5.0, 0.0)]);
        let s = segment(&line, 0.25, 0.75);
        assert_eq!(s.first(), Some(&(5.0, 0.0)));
        assert_eq!(s.last(), Some(&(10.0, 5.0)));
        for i in 0..50 {
            let r = rnd(i as f32, 12.9898, 10.0);
            assert!((0.0..10.0).contains(&r));
        }
    }
}
