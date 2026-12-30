// SPDX-License-Identifier: GPL-3.0-or-later
//! A terminal tab's view: owns the [`TerminalModel`], pumps session output
//! into it, and turns keys, mouse and clipboard actions into session input.
//! Painting is done by [`TerminalElement`]; the logic it relies on (layout,
//! selection, geometry, coalescing, key encoding) lives in `opnterm-term`.

use bytes::Bytes;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext, AsyncApp, Bounds, ClipboardItem, Context, CursorStyle, Entity,
    EntityInputHandler, EventEmitter, ExternalPaths, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render,
    ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Task,
    UTF16Selection, WeakEntity, Window, anchored, deferred, div, px,
};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use opnterm_core::model::DeviceProfile;
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_core::words::THIS_COMPUTER_TITLE;
use opnterm_highlight::{ColorRef, DETECT_LINES, Highlighter};
use opnterm_metrics::{BAR_COMMAND, BarSample, BarStats, parse_bar};
use opnterm_state::{
    ProfileChoice, SessionEnd, TerminalPrefs, ThroughputMeter, choose_profile, session_end,
    shell_folder,
};
use opnterm_term::grid::{
    CellMetrics, ScrollAccumulator, WheelAction, autoscroll_lines, cell_at, viewport_to_line,
    wheel_action, zoom,
};
use opnterm_term::layout::{StyleSpan, highlights_enabled, style_spans};
use opnterm_term::mouse::{
    MouseAction, MouseButton as TermButton, MouseMods, mouse_report, mouse_reporting,
};
use opnterm_term::pump::{BATCH_BUDGET, Batch, FRAME_INTERVAL, channel_ended, close_reason_text};
use opnterm_term::sudo::is_sudo_prompt;
use opnterm_term::{HighlightCache, Rgb, RowSnapshot};
use opnterm_term::{
    LogWriter, Modifiers, SearchState, SelRange, Selection, SelectionKind, TerminalModel,
    encode_keystroke, paste_bytes, paste_line_count, paste_needs_warning,
};
use tokio::sync::mpsc;

use crate::profiles::Profiles;
use crate::terminal_element::TerminalElement;
use crate::theme::Theme;
use crate::{Copy, Find, Paste, ZoomIn, ZoomOut, ZoomReset};
use opnterm_state::copied_note::{CopySource, copied_note};
use opnterm_state::scrollbar::{
    SCROLL_BAR_LINGER, ScrollBarMode, ScrollPos, TrackHit, bar_available, bar_visible,
};

/// What a tab brought back at start says until it is connected.
pub const NOT_CONNECTED: &str = "Not connected yet";

/// How the session ended, as the banner shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// It exited or was closed: Reconnect or Close. `error`: a non-zero
    /// exit code.
    Done { error: bool },
    /// The connection was lost and is tried again: automatic try `attempt`
    /// (0 is the first) is waiting or running.
    Retrying { attempt: u32 },
    /// Lost, or a reconnect failed, and nothing is tried by itself.
    Stopped,
    /// Brought back at start and not connected yet (#147); `others`: more
    /// tabs are waiting too, so "Connect all" is offered.
    Waiting { others: bool },
}

/// What a host's terminal does on its own, from its effective settings.
#[derive(Clone, Debug)]
pub struct TabBehaviour {
    pub on_drop: opnterm_core::model::OnDrop,
    pub on_exit: opnterm_core::model::OnExit,
    /// The startup snippet already rendered for the host.
    pub startup: Option<Vec<u8>>,
    pub fill_sudo: bool,
    pub fill_su: bool,
    /// "Command history": lines entered here are kept.
    pub history: bool,
    pub quick_actions: Vec<opnterm_core::model::QuickAction>,
}

/// Grid size used until the first layout measures the real one.
pub const INITIAL_SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    px_width: 0,
    px_height: 0,
};

/// How often a selection dragged past the edge scrolls.
const AUTOSCROLL_STEP: std::time::Duration = std::time::Duration::from_millis(50);

/// Notifications for the window that hosts the view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    /// A session was attached.
    Connected,
    /// The session ended; the text says why.
    Closed(String),
    /// Reconnect: the user pressed it (`auto` false), or the view tries
    /// again by itself after the connection was lost (`auto` true: nothing
    /// may be asked). The host spawns a new session and calls
    /// [`TerminalView::attach`], or reports a failed automatic try with
    /// [`TerminalView::retry_failed`].
    ReconnectRequested { auto: bool },
    /// Connect a tab brought back at start (#147); `all`: every one.
    ConnectRequested { all: bool },
    /// The user chose Close on the ended session's banner.
    CloseRequested,
    /// The limit banner's End (one session) or End all detached: end
    /// these on the server, then connect (#116).
    EndServerSessions(Vec<uuid::Uuid>),
    /// The limit banner's "Connect from this device".
    ConnectHere,
    /// "Open files here" from the terminal's menu (SSH tabs).
    OpenFilesHere,
    /// The highlighting profile changed (detected, or the setting changed).
    ProfileChanged,
    /// An alert the user asked for fired ("New output", "Quiet for 30 s").
    Attention(String),
    /// Images pasted or dropped (#94), as (extension, bytes): the host
    /// copies them to the server and types their paths
    /// ([`TerminalView::pasted`]).
    PasteImages(Vec<(&'static str, Vec<u8>)>),
    /// A capture started with [`TerminalView::start_capture`] ended
    /// (#17): its tag and the output.
    CaptureDone {
        tag: u64,
        outcome: opnterm_highlight::capture::Outcome,
    },
    /// A command line was run at the prompt (#105), for the host's
    /// command history.
    CommandKept(String),
    /// "History..." from the terminal's menu: show the History panel.
    ShowHistory,
    /// A key was typed into the session, for the shared keyboard: the
    /// host types it into the other panes of the group too
    /// ([`TerminalView::type_shared_key`]).
    Typed(gpui::Keystroke),
    /// The offer to fill the sudo password was answered with a key: filled
    /// with Enter, or put away. For the shared keyboard: the other panes
    /// that offer theirs do the same ([`TerminalView::answer_shared_sudo`]).
    AnsweredSudo { fill: bool },
    /// Text was pasted into the session, for the shared keyboard
    /// ([`TerminalView::paste_shared`]).
    Pasted(String),
}

/// How often a running capture is checked.
const CAPTURE_TICK: Duration = Duration::from_millis(100);

/// A command whose output is being saved (#17).
struct CaptureRun {
    tag: u64,
    capture: opnterm_highlight::capture::Capture,
    started: Instant,
    _ticker: Task<()>,
}

impl CaptureRun {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// How long a tab must be quiet before "Alert when quiet" fires.
pub const QUIET_AFTER: Duration = Duration::from_secs(30);

/// How long a short note ("Log saved to …") stays in the corner.
const NOTE_FOR: Duration = Duration::from_secs(5);
/// How long "Copied 42 characters" stays up.
const COPIED_NOTE_FOR: Duration = Duration::from_millis(1500);

/// Where the grid sits in the window, measured by the element each frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GridGeometry {
    pub origin: Point<Pixels>,
    pub cell: CellMetrics,
    /// The whole terminal element, padding included.
    pub bounds: Bounds<Pixels>,
}

pub struct TerminalView {
    pub(crate) model: TerminalModel,
    outbox: Option<async_channel::Sender<SessionInput>>,
    _pump: Task<()>,
    _forward: Task<()>,
    log: Option<LogWriter>,
    /// Size of the model's grid.
    pub(crate) size: TermSize,
    /// Size last sent to the session (`None` after attach).
    sent_size: Option<TermSize>,
    pub(crate) geometry: Option<GridGeometry>,
    /// Text still being composed (an accent, Chinese, Japanese), shown at
    /// the cursor until it is done.
    pub(crate) composing: String,
    focus: FocusHandle,
    zoom_steps: i32,
    /// Base font size for this tab (a host setting); `None` uses the skin's.
    base_font: Option<f32>,
    /// The host's own terminal theme (#112): its key and colours.
    own_term: Option<(String, crate::theme::TermPalette)>,
    pub(crate) selection: Option<Selection>,
    selecting: bool,
    pub(crate) search: Option<SearchState>,
    pending_paste: Option<String>,
    closed: Option<String>,
    /// Refused by the server at the session limit: the banner lists the
    /// sessions to end one (#116).
    limit: Option<crate::server_close::LimitPanel>,
    /// Why and when the last session ended, for the line a reconnect
    /// writes into the scrollback (#62); the first reason, not a failed
    /// retry's.
    closed_at: Option<(String, chrono::DateTime<chrono::Local>)>,
    /// A session has been attached (so a reconnect gets that line).
    had_session: bool,
    /// Its session was told to end so it can connect again.
    restarting: bool,
    /// How the session ended, for the banner (`None` while connected).
    ended: Option<Ended>,
    /// A lost connection is tried again by itself (host tabs set to
    /// "Reconnect on its own").
    auto_reconnect: bool,
    /// What a shell exit does; `None` (local tabs) keeps the plain banner.
    exit_setting: Option<opnterm_core::model::OnExit>,
    /// The tab kept after its shell exited (Enter reconnects).
    keep: opnterm_core::terminal_behaviour::KeepTab,
    /// The startup snippet's bytes, and whether it was already sent.
    startup: Option<Vec<u8>>,
    startup_once: opnterm_core::terminal_behaviour::StartupOnce,
    /// "Fill sudo" and "Fill su" are on for this host.
    fill_sudo_on: bool,
    fill_su_on: bool,
    /// Entered lines are reported for command history.
    history_on: bool,
    /// The last command line entered, for the `su` prompt.
    last_command: Option<String>,
    /// The host's quick actions, shown at the pane's top right.
    quick_actions: Vec<opnterm_core::model::QuickAction>,
    _retry_timer: Task<()>,
    prefs: TerminalPrefs,
    wheel: ScrollAccumulator,
    /// Set by a mouse-down on the search bar, banner or paste dialog.
    overlay_click: bool,
    /// The tab can open a Files tab here (an SSH host).
    files_here: bool,
    /// The tab is a serial port, which is closed, not exited.
    is_port: bool,
    /// Where the right-click menu is open.
    menu: Option<Point<Pixels>>,
    /// The pointer during a drag selection, for scrolling at the edges.
    drag_pos: Option<Point<Pixels>>,
    /// Scrolls while a selection is dragged above or below the terminal.
    autoscroll: Option<Task<()>>,
    /// Output highlighting.
    hl: HighlightState,
    /// The session runs inside tmux, which draws on the alternate screen,
    /// so highlighting stays on there.
    in_tmux: bool,
    /// The host's SSH password, for "Fill sudo password". `None` when the
    /// setting is off or the host signs in another way.
    sudo_password: Option<Secret>,
    /// A sudo prompt is on the cursor line and the fill offer is showing.
    sudo_offer: bool,
    /// The user filled or waved off the current prompt; no offer until the
    /// cursor line changes.
    sudo_quiet: bool,
    /// A button whose press went to the program (mouse reporting), and the
    /// last cell reported while dragging it.
    mouse_held: Option<(TermButton, (u16, u16))>,
    /// Names log files ("core-sw01", "This Mac").
    log_name: String,
    /// The user stopped logging, so a reconnect does not start it again.
    log_stopped: bool,
    /// A short note in the top-right corner, and when it was shown.
    note: Option<(String, Instant)>,
    _note_timer: Task<()>,
    /// "Alert on new output" and "Alert when quiet".
    alert_activity: bool,
    alert_quiet: bool,
    last_output: Instant,
    /// The alert already fired; reset by typing or clicking in the tab.
    alerted: bool,
    _quiet_timer: Task<()>,
    /// Bytes in and out per second, for the gauge and heartbeat status bars.
    meter: RefCell<ThroughputMeter>,
    /// Watches what is typed and echoed for command history (#105).
    recorder: RefCell<opnterm_core::cmd_history::Recorder>,
    /// Lines the recorder kept, reported as [`TerminalEvent::CommandKept`].
    kept: RefCell<Vec<String>>,
    /// The pointer is over the scroll bar's strip.
    bar_hover: bool,
    /// The scroll bar's thumb is being dragged: where the press was (y) and
    /// the offset then.
    bar_drag: Option<(Pixels, usize)>,
    /// "When scrolling": the bar stays up until then.
    bar_until: Option<Instant>,
    /// Repaints once when `bar_until` passes, so the bar hides.
    _bar_timer: Task<()>,
    /// The host's CPU, memory and `/` for the status bar.
    host_stats: HostStatsPoll,
    /// A command whose output is being saved (#17).
    capture: Option<CaptureRun>,
}

/// How often the active tab asks its host for the status bar's figures.
const HOST_STATS_EVERY: Duration = Duration::from_secs(3);
/// Failed runs in a row before a tab stops asking (until it reconnects).
const HOST_STATS_TRIES: u8 = 3;

/// Runs a command on the host next to the tab's shell, over the tab's own
/// SSH connection (implemented by the app).
pub trait RemoteExec {
    fn run(&self, command: &'static str, cx: &mut App, done: crate::tmux_view::RunDone);
}

/// The status bar's host figures for one tab: asked for every
/// [`HOST_STATS_EVERY`] while the tab is the active one.
#[derive(Default)]
struct HostStatsPoll {
    exec: Option<Rc<dyn RemoteExec>>,
    /// The previous run, and when it came: the CPU share is worked out
    /// against it.
    last: Option<(BarSample, Instant)>,
    shown: Option<BarStats>,
    next_at: Option<Instant>,
    running: bool,
    failures: u8,
    /// The host has nothing to show (no Unix shell) or kept failing.
    gave_up: bool,
    /// Bumped for each connection: a result from an earlier one is dropped.
    generation: u64,
}

/// What the status bars' traffic displays show for a tab.
#[derive(Debug, Clone, Default)]
pub struct Throughput {
    /// Bytes per second over the last few seconds.
    pub rate_in: f64,
    pub rate_out: f64,
    /// Bytes per second for each of the last 60 seconds, oldest first.
    pub history: Vec<f64>,
    /// The same seconds split by direction: `(in, out)`.
    pub history_split: Vec<(f64, f64)>,
}

/// Which profile a tab highlights with, and the compiled form of it.
struct HighlightState {
    /// The host's device-type setting.
    device: DeviceProfile,
    choice: ProfileChoice,
    highlighter: Option<Rc<Highlighter>>,
    cache: HighlightCache,
    /// `Profiles::generation` the choice was made with.
    generation: Option<u64>,
    /// Auto-detection has seen enough lines and stopped.
    detect_done: bool,
    /// The profile to use while auto-detect finds nothing (a local tab on
    /// a Mac: macOS).
    fallback: Option<String>,
    /// The choice is `fallback`, so auto-detect keeps looking.
    on_fallback: bool,
    /// The highlight colours the cache was filled with.
    colors: [opnterm_skin::Rgba; 10],
}

impl HighlightState {
    fn new() -> Self {
        HighlightState {
            device: DeviceProfile::Auto,
            choice: ProfileChoice::None,
            highlighter: None,
            cache: HighlightCache::new(512),
            generation: None,
            detect_done: false,
            fallback: None,
            on_fallback: false,
            colors: [opnterm_skin::Rgba::default(); 10],
        }
    }
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    /// A view for `session`, keeping `scrollback` lines and writing output
    /// to `log` when given.
    pub fn new(
        session: SessionHandle,
        scrollback: u32,
        log: Option<LogWriter>,
        prefs: TerminalPrefs,
        cx: &mut App,
    ) -> Entity<TerminalView> {
        cx.new(|cx| {
            let mut view = TerminalView::empty(scrollback, log, prefs, cx);
            view.attach(session, cx);
            view
        })
    }

    /// A view with no session yet, showing the disconnected banner with
    /// `reason` (e.g. a connection that failed). Reconnect works as usual.
    pub fn disconnected(
        reason: String,
        scrollback: u32,
        log: Option<LogWriter>,
        prefs: TerminalPrefs,
        cx: &mut App,
    ) -> Entity<TerminalView> {
        cx.new(|cx| {
            let mut view = TerminalView::empty(scrollback, log, prefs, cx);
            view.closed = Some(reason);
            view.ended = Some(Ended::Stopped);
            view
        })
    }

    /// A view with no session yet: it finds its size while the session
    /// starts, so a shell can start at the size it will have (#138).
    pub fn waiting(scrollback: u32, prefs: TerminalPrefs, cx: &mut App) -> Entity<TerminalView> {
        cx.new(|cx| TerminalView::empty(scrollback, None, prefs, cx))
    }

    /// A tab brought back at start (#147): nothing connects until the user
    /// says so.
    pub fn set_waiting(&mut self, others: bool, cx: &mut Context<Self>) {
        self.closed = Some(NOT_CONNECTED.into());
        self.ended = Some(Ended::Waiting { others });
        cx.notify();
    }

    /// Whether it had a session, still running or not.
    pub fn had_session(&self) -> bool {
        self.had_session
    }

    /// Whether it was drawn, so [`Self::size`] is its real size.
    pub fn is_laid_out(&self) -> bool {
        self.geometry.is_some()
    }

    fn empty(
        scrollback: u32,
        log: Option<LogWriter>,
        prefs: TerminalPrefs,
        cx: &mut Context<Self>,
    ) -> TerminalView {
        TerminalView {
            model: TerminalModel::new(INITIAL_SIZE, scrollback),
            outbox: None,
            _pump: Task::ready(()),
            _forward: Task::ready(()),
            log,
            size: INITIAL_SIZE,
            sent_size: None,
            geometry: None,
            composing: String::new(),
            focus: cx.focus_handle(),
            zoom_steps: 0,
            base_font: None,
            own_term: None,
            selection: None,
            selecting: false,
            search: None,
            pending_paste: None,
            closed: None,
            limit: None,
            closed_at: None,
            had_session: false,
            restarting: false,
            ended: None,
            auto_reconnect: false,
            exit_setting: None,
            keep: Default::default(),
            startup: None,
            startup_once: Default::default(),
            fill_sudo_on: true,
            fill_su_on: false,
            history_on: true,
            last_command: None,
            quick_actions: Vec::new(),
            _retry_timer: Task::ready(()),
            prefs,
            wheel: ScrollAccumulator::default(),
            overlay_click: false,
            files_here: false,
            is_port: false,
            menu: None,
            drag_pos: None,
            autoscroll: None,
            hl: HighlightState::new(),
            in_tmux: false,
            sudo_password: None,
            sudo_offer: false,
            capture: None,
            sudo_quiet: false,
            mouse_held: None,
            log_name: THIS_COMPUTER_TITLE.into(),
            log_stopped: false,
            note: None,
            _note_timer: Task::ready(()),
            alert_activity: false,
            alert_quiet: false,
            last_output: Instant::now(),
            alerted: false,
            _quiet_timer: Task::ready(()),
            meter: RefCell::new(ThroughputMeter::new(Duration::from_secs(5))),
            recorder: RefCell::new(opnterm_core::cmd_history::Recorder::new()),
            kept: RefCell::new(Vec::new()),
            bar_hover: false,
            bar_drag: None,
            bar_until: None,
            _bar_timer: Task::ready(()),
            host_stats: HostStatsPoll::default(),
        }
    }

    /// Sets the host's device type; the tab picks its highlighting profile
    /// again (auto-detect starts over).
    pub fn set_device(&mut self, device: DeviceProfile, cx: &mut Context<Self>) {
        if self.hl.device != device {
            self.hl.device = device;
            self.hl.generation = None;
            self.hl.detect_done = false;
            if self.refresh_profile(cx) {
                cx.emit(TerminalEvent::ProfileChanged);
            }
            cx.notify();
        }
    }

    /// The profile to use while auto-detect finds nothing.
    pub fn set_fallback_profile(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.hl.fallback != id {
            self.hl.fallback = id;
            self.hl.generation = None;
            if self.refresh_profile(cx) {
                cx.emit(TerminalEvent::ProfileChanged);
            }
            cx.notify();
        }
    }

    /// The session runs inside tmux ("Start in tmux").
    pub fn set_in_tmux(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.in_tmux != on {
            self.in_tmux = on;
            self.hl.cache.invalidate();
            cx.notify();
        }
    }

    /// The status-bar device label ("Cisco IOS · auto-detected").
    pub fn device_label(&self, cx: &App) -> Option<String> {
        self.hl.choice.label(&Profiles::lib(cx))
    }

    /// The profile the tab highlights with.
    pub fn profile_choice(&self) -> &ProfileChoice {
        &self.hl.choice
    }

    /// The lines output so far, for auto-detection (up to the cursor).
    fn detect_lines(&self) -> Vec<String> {
        let (crow, _) = self.model.cursor();
        let rows = self.model.rows();
        rows.iter()
            .take(usize::from(crow) + 1)
            .map(|r| r.text())
            .collect()
    }

    /// Picks the profile again when the library or setting changed, and
    /// runs auto-detection while the session is young. True when the
    /// choice changed.
    fn refresh_profile(&mut self, cx: &App) -> bool {
        let generation = Profiles::generation(cx);
        let stale = self.hl.generation != Some(generation);
        let detecting = matches!(self.hl.device, DeviceProfile::Auto)
            && !self.hl.detect_done
            && (self.hl.choice.id().is_none() || self.hl.on_fallback);
        if !stale && !detecting {
            return false;
        }
        let lib = Profiles::lib(cx);
        let lines = self.detect_lines();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut choice = choose_profile(&self.hl.device, &lib, &refs);
        let seen = self.model.scrolled_total() + u64::from(self.model.cursor().0);
        if choice.id().is_some() || seen >= DETECT_LINES as u64 {
            self.hl.detect_done = true;
        }
        self.hl.on_fallback = false;
        if choice == ProfileChoice::None
            && let Some(id) = self.hl.fallback.as_ref().filter(|id| lib.get(id).is_some())
        {
            choice = ProfileChoice::Detected(id.clone());
            self.hl.on_fallback = true;
        }
        let changed = choice != self.hl.choice;
        if stale || changed {
            self.hl.highlighter = choice
                .id()
                .and_then(|id| lib.get(id))
                .map(|p| Rc::new(Highlighter::lenient(p)));
            self.hl.choice = choice;
            self.hl.cache.invalidate();
        }
        self.hl.generation = Some(generation);
        changed
    }

    /// Highlight styles for each row on screen (empty on the alternate
    /// screen or without a profile).
    pub(crate) fn highlight_rows(
        &mut self,
        rows: &[RowSnapshot],
        theme: &Theme,
        cx: &App,
    ) -> Vec<Vec<StyleSpan>> {
        let _ = self.refresh_profile(cx);
        let Some(hl) = self.hl.highlighter.clone() else {
            return Vec::new();
        };
        if !self.in_tmux && !highlights_enabled(self.model.mode()) {
            return Vec::new();
        }
        if self.hl.colors != theme.highlight {
            self.hl.colors = theme.highlight;
            self.hl.cache.invalidate();
        }
        let resolve = |c: &ColorRef| match c {
            ColorRef::Hex([r, g, b]) => Rgb::new(*r, *g, *b),
            ColorRef::Slot(s) => theme.highlight_rgb(*s),
        };
        rows.iter()
            .map(|row| {
                let text = row.text();
                if text.is_empty() {
                    return Vec::new();
                }
                self.hl
                    .cache
                    .get_or_compute(&text, || style_spans(row, &hl, &resolve))
            })
            .collect()
    }

    /// The password to offer at sudo prompts (`None` turns the offer off).
    pub fn set_sudo_password(&mut self, password: Option<Secret>, cx: &mut Context<Self>) {
        self.sudo_password = password;
        self.check_sudo_prompt();
        cx.notify();
    }

    /// Shows or hides the sudo fill offer for the current cursor line.
    fn check_sudo_prompt(&mut self) {
        if self.sudo_password.is_none() || self.closed.is_some() {
            self.sudo_offer = false;
            return;
        }
        let line = self.model.cursor_line();
        let prompt = (self.fill_sudo_on && is_sudo_prompt(&line))
            || (self.fill_su_on
                && opnterm_term::sudo::is_su_prompt(&line, self.last_command.as_deref()));
        if !prompt {
            self.sudo_quiet = false;
        }
        self.sudo_offer = prompt && !self.sudo_quiet;
    }

    /// Types the startup snippet the first time a prompt shows in this tab
    /// (never again on a reconnect).
    fn send_startup(&mut self) {
        if self.closed.is_some() || self.outbox.is_none() {
            return;
        }
        let line = self.model.cursor_line();
        let has = self.startup.is_some();
        if self.startup_once.due(has, &line)
            && let Some(bytes) = self.startup.take()
        {
            self.send_typed(bytes);
        }
    }

    /// Types the saved password and Enter into the prompt.
    fn fill_sudo(&mut self, cx: &mut Context<Self>) {
        let Some(pw) = &self.sudo_password else {
            return;
        };
        let mut bytes = pw.expose().as_bytes().to_vec();
        bytes.push(b'\r');
        self.sudo_offer = false;
        self.sudo_quiet = true;
        self.model.scroll_to_bottom();
        self.send_bytes(bytes);
        cx.notify();
    }

    /// Offers "Open files here" in the menu (the tab is an SSH host).
    pub fn set_files_here(&mut self, on: bool) {
        self.files_here = on;
    }

    /// The tab is a serial console.
    pub fn set_is_port(&mut self, on: bool) {
        self.is_port = on;
    }

    /// The folder the shell is in, for "Open files here": from the working
    /// directory it reported, the window title, or the prompt on the
    /// cursor's line. May start with `~`.
    pub fn shell_folder(&self) -> Option<String> {
        let reported = self.model.cwd().map(|p| p.to_string_lossy().into_owned());
        let title = self.model.title();
        let line = (self.model.display_offset() == 0)
            .then(|| {
                let (row, _) = self.model.cursor();
                self.model.rows().get(row as usize).map(|r| r.text())
            })
            .flatten();
        shell_folder(reported.as_deref(), title.as_deref(), line.as_deref())
    }

    /// Shows the disconnected banner with `reason` (a failed reconnect).
    /// Nothing is tried again by itself.
    pub fn show_error(&mut self, reason: String, cx: &mut Context<Self>) {
        self.outbox = None;
        self._pump = Task::ready(());
        self._forward = Task::ready(());
        self._retry_timer = Task::ready(());
        self.closed = Some(reason.clone());
        self.ended = Some(Ended::Stopped);
        cx.emit(TerminalEvent::Closed(reason));
        cx.notify();
    }

    /// A lost connection is tried again by itself (for host tabs).
    pub fn set_auto_reconnect(&mut self, on: bool) {
        self.auto_reconnect = on;
    }

    /// The host's terminal behaviours (page 3), from its effective
    /// settings: what a drop and an exit do, the startup snippet (typed
    /// once per tab), the fill offers and the quick actions.
    pub fn set_behaviour(&mut self, b: TabBehaviour, cx: &mut Context<Self>) {
        self.auto_reconnect = b.on_drop == opnterm_core::model::OnDrop::Reconnect;
        self.exit_setting = Some(b.on_exit);
        self.startup = b.startup;
        self.fill_sudo_on = b.fill_sudo;
        self.fill_su_on = b.fill_su;
        self.history_on = b.history;
        self.quick_actions = b.quick_actions;
        cx.notify();
    }

    /// Types a quick action's command and Enter.
    pub fn run_quick_action(&mut self, command: &str) {
        self.send_typed(opnterm_core::terminal_behaviour::quick_action_bytes(
            command,
        ));
    }

    /// An automatic reconnect failed with `reason`: try again later when
    /// `keep_trying` (the network), else stop and say why.
    pub fn retry_failed(&mut self, reason: String, keep_trying: bool, cx: &mut Context<Self>) {
        let attempt = match self.ended {
            Some(Ended::Retrying { attempt }) => attempt.saturating_add(1),
            _ => 0,
        };
        self.closed = Some(reason.clone());
        if keep_trying {
            self.schedule_retry(attempt, cx);
        } else {
            self._retry_timer = Task::ready(());
            self.ended = Some(Ended::Stopped);
        }
        cx.emit(TerminalEvent::Closed(reason));
        cx.notify();
    }

    /// Waits before automatic try `attempt`, then asks for it.
    fn schedule_retry(&mut self, attempt: u32, cx: &mut Context<Self>) {
        // Ten tries, then the Reconnect button is all that is left.
        let Some(delay) = opnterm_core::terminal_behaviour::reconnect_delay(attempt) else {
            self._retry_timer = Task::ready(());
            self.ended = Some(Ended::Stopped);
            cx.notify();
            return;
        };
        self.ended = Some(Ended::Retrying { attempt });
        self._retry_timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |v, cx| v.retry_now(cx));
        });
    }

    /// Runs the waiting automatic try at once.
    fn retry_now(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.ended, Some(Ended::Retrying { .. })) {
            return;
        }
        self._retry_timer = Task::ready(());
        cx.emit(TerminalEvent::ReconnectRequested { auto: true });
        cx.notify();
    }

    /// "Stop trying": no more automatic tries.
    fn stop_retrying(&mut self, cx: &mut Context<Self>) {
        self._retry_timer = Task::ready(());
        if matches!(self.ended, Some(Ended::Retrying { .. })) {
            self.ended = Some(Ended::Stopped);
        }
        cx.notify();
    }

    /// The user's Reconnect: stops automatic tries and asks the host.
    fn reconnect(&mut self, cx: &mut Context<Self>) {
        if matches!(self.ended, Some(Ended::Waiting { .. })) {
            cx.emit(TerminalEvent::ConnectRequested { all: false });
            return;
        }
        self.keep.enter();
        self._retry_timer = Task::ready(());
        if matches!(self.ended, Some(Ended::Retrying { .. })) {
            self.ended = Some(Ended::Stopped);
        }
        cx.emit(TerminalEvent::ReconnectRequested { auto: false });
    }

    /// Reconnect from the tab's menu: a session still running ends first.
    /// A host that no longer answers takes seconds to close, so that is
    /// waited for only when asked (`wait`: its port forwards must let go
    /// of their ports).
    pub fn restart(&mut self, wait: bool, cx: &mut Context<Self>) {
        if self.outbox.is_some() && self.closed.is_none() {
            self.restarting = true;
            self.send(SessionInput::Close);
            if wait {
                self.show_note_for("Reconnecting\u{2026}".into(), COPIED_NOTE_FOR, cx);
            } else {
                self._pump = Task::ready(());
                let closed = opnterm_core::session::CloseReason::RemoteClosed;
                self.apply(
                    Batch {
                        data: Vec::new(),
                        closed: Some(closed),
                    },
                    cx,
                );
            }
        } else {
            self.reconnect(cx);
        }
    }

    /// Ends the session and keeps the tab ("Close port").
    pub fn end_session(&self) {
        self.send(SessionInput::Close);
    }

    /// Whether output is being logged.
    pub fn has_log(&self) -> bool {
        self.log.is_some()
    }

    /// Starts (or stops, with `None`) logging output from now on.
    pub fn set_log(&mut self, log: Option<LogWriter>) {
        self.log = log;
    }

    /// The name log files of this tab start with (the host's name).
    pub fn set_log_name(&mut self, name: &str) {
        self.log_name = name.to_string();
    }

    /// The user stopped logging in this tab; reconnecting keeps it off.
    pub fn log_stopped_by_user(&self) -> bool {
        self.log_stopped
    }

    /// Shows a short note in the corner.
    fn show_note(&mut self, text: String, cx: &mut Context<Self>) {
        self.show_note_for(text, NOTE_FOR, cx);
    }

    /// Shows a short note for `how_long`; a new note replaces the old one.
    fn show_note_for(&mut self, text: String, how_long: Duration, cx: &mut Context<Self>) {
        self.note = Some((text, Instant::now()));
        self._note_timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(how_long).await;
            let _ = this.update(cx, |v, cx| {
                v.note = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Starts logging into `~/OpnTerm Logs` (moved where the user says when
    /// it stops).
    fn start_logging(&mut self, cx: &mut Context<Self>) {
        if self.log.is_some() {
            return;
        }
        let made = opnterm_term::SessionLog::create(
            &opnterm_state::log_dir(),
            &self.log_name,
            chrono::Local::now(),
        )
        .map(|l| l.with_timestamps(self.prefs.log_timestamps))
        .and_then(LogWriter::spawn);
        match made {
            Ok(w) => {
                self.log = Some(w);
                self.log_stopped = false;
                self.show_note("Logging started".into(), cx);
            }
            Err(e) => self.show_note(format!("Could not start logging: {e}"), cx),
        }
    }

    /// Stops logging and asks where to save the log.
    fn stop_logging(&mut self, cx: &mut Context<Self>) {
        let Some(log) = self.log.take() else {
            return;
        };
        self.log_stopped = true;
        let from = log.path().to_path_buf();
        // Waits for queued output to reach the file.
        log.close();
        let name = from
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "session.log".into());
        self.save_file_as(from, name, false, cx);
    }

    /// Asks where to save `file` and moves it there. Cancelled: it stays
    /// where it is (`keep_on_cancel`) or is removed (a temporary file).
    fn save_file_as(
        &mut self,
        file: std::path::PathBuf,
        suggested: String,
        temporary: bool,
        cx: &mut Context<Self>,
    ) {
        let dir = cx
            .try_global::<LastLogFolder>()
            .and_then(|f| f.0.clone())
            .unwrap_or_else(opnterm_state::log_dir);
        let rx = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |v, cx| {
                let note = match chosen {
                    Ok(Ok(Some(dest))) => match move_file(&file, &dest) {
                        Ok(()) => {
                            if let Some(parent) = dest.parent() {
                                cx.set_global(LastLogFolder(Some(parent.to_path_buf())));
                            }
                            format!("Saved to {}", dest.display())
                        }
                        Err(e) => format!("Could not save: {e}"),
                    },
                    Ok(Ok(None)) | Err(_) if temporary => {
                        let _ = std::fs::remove_file(&file);
                        "Not saved".to_string()
                    }
                    Ok(Ok(None)) | Err(_) => format!("Log kept in {}", file.display()),
                    Ok(Err(_)) => format!("No save panel here; kept in {}", file.display()),
                };
                v.show_note(note, cx);
            });
        })
        .detach();
    }

    /// Writes everything in the scrollback and on screen to a file the user
    /// picks.
    fn save_scrollback(&mut self, cx: &mut Context<Self>) {
        let text = self.model.all_text();
        let name = opnterm_term::log::log_file_name(&self.log_name, chrono::Local::now())
            .replace(".log", "-scrollback.txt");
        let tmp = std::env::temp_dir().join(format!("opnterm-{}-{name}", std::process::id()));
        match std::fs::write(&tmp, text) {
            Ok(()) => self.save_file_as(tmp, name, true, cx),
            Err(e) => self.show_note(format!("Could not save: {e}"), cx),
        }
    }

    fn copy_all(&mut self, cx: &mut Context<Self>) {
        let text = self.model.all_text();
        let lines = text.lines().count();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_note(format!("Copied {lines} lines"), cx);
    }

    fn clear_scrollback(&mut self, cx: &mut Context<Self>) {
        self.model.clear_history();
        self.selection = None;
        self.search = None;
        self.show_note("Scrollback cleared".into(), cx);
    }

    /// Toggles "Alert when quiet": checks once a second while on.
    fn toggle_quiet_alert(&mut self, cx: &mut Context<Self>) {
        self.alert_quiet = !self.alert_quiet;
        self.alerted = false;
        self.last_output = Instant::now();
        self._quiet_timer = if self.alert_quiet {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let go = this.update(cx, |v, cx| {
                        if !v.alert_quiet {
                            return false;
                        }
                        if !v.alerted && v.last_output.elapsed() >= QUIET_AFTER {
                            v.alerted = true;
                            cx.emit(TerminalEvent::Attention(format!(
                                "Quiet for {} s",
                                QUIET_AFTER.as_secs()
                            )));
                        }
                        true
                    });
                    if !go.unwrap_or(false) {
                        break;
                    }
                }
            })
        } else {
            Task::ready(())
        };
        cx.notify();
    }

    /// The user is looking at the tab: alerts may fire again.
    fn user_active(&mut self) {
        self.alerted = false;
    }

    /// Changes the scrollback limit (a host setting changed on reconnect).
    pub fn set_scrollback(&mut self, lines: u32) {
        self.model.set_scrollback(lines);
    }

    /// Applies changed terminal settings (Option as Meta, font).
    pub fn set_prefs(&mut self, prefs: TerminalPrefs, cx: &mut Context<Self>) {
        if self.prefs != prefs {
            self.prefs = prefs;
            cx.notify();
        }
    }

    /// Where the status bar's host figures come from: the tab's SSH
    /// connection, after each (re)connect; `None` for other tabs. Forgets
    /// the figures of the previous connection.
    pub fn set_remote_exec(&mut self, exec: Option<Rc<dyn RemoteExec>>) {
        let generation = self.host_stats.generation.wrapping_add(1);
        self.host_stats = HostStatsPoll {
            exec,
            generation,
            ..HostStatsPoll::default()
        };
    }

    /// Runs commands next to the shell, on a tab that has a connection for
    /// it.
    pub fn remote_exec(&self) -> Option<Rc<dyn RemoteExec>> {
        self.host_stats.exec.clone()
    }

    /// The host's CPU, memory and `/` for the status bar; `None` when the
    /// setting is off, the session ended, or the host gives none.
    pub fn host_stats(&self) -> Option<BarStats> {
        if !self.prefs.host_stats || self.closed.is_some() {
            return None;
        }
        self.host_stats.shown
    }

    /// Asks the host for its figures when they are due. The window calls
    /// this for the active tab only, so tabs in the background ask nothing.
    pub fn poll_host_stats(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let st = &mut self.host_stats;
        if !self.prefs.host_stats
            || self.closed.is_some()
            || st.running
            || st.gave_up
            || st.next_at.is_some_and(|t| now < t)
        {
            return;
        }
        let Some(exec) = st.exec.clone() else {
            return;
        };
        st.running = true;
        let generation = st.generation;
        let this = cx.weak_entity();
        exec.run(
            BAR_COMMAND,
            cx,
            Box::new(move |result, cx| {
                let _ = this.update(cx, |v, cx| v.host_stats_done(generation, result, cx));
            }),
        );
    }

    fn host_stats_done(
        &mut self,
        generation: u64,
        result: Result<(String, Option<u32>), String>,
        cx: &mut Context<Self>,
    ) {
        let st = &mut self.host_stats;
        if st.generation != generation {
            return;
        }
        let now = Instant::now();
        st.running = false;
        st.next_at = Some(now + HOST_STATS_EVERY);
        match result {
            Ok((out, _)) => {
                let sample = parse_bar(&out);
                if !sample.found_anything() {
                    // A switch or router command line: nothing to show.
                    st.gave_up = true;
                    st.shown = None;
                } else {
                    st.failures = 0;
                    // After a while in the background the share would be
                    // an average over all that time: start over instead.
                    let earlier = st
                        .last
                        .as_ref()
                        .filter(|(_, at)| now.duration_since(*at) <= HOST_STATS_EVERY * 3)
                        .map(|(s, _)| s);
                    let mut stats = BarStats::new(earlier, &sample);
                    if stats.cpu_percent.is_none() && earlier.is_none() {
                        // Keep the last share rather than flicker to "–".
                        stats.cpu_percent = st.shown.and_then(|s| s.cpu_percent);
                    }
                    st.shown = Some(stats);
                    st.last = Some((sample, now));
                }
            }
            Err(_) => {
                st.failures = st.failures.saturating_add(1);
                if st.failures >= HOST_STATS_TRIES {
                    st.gave_up = true;
                    st.shown = None;
                }
            }
        }
        cx.notify();
    }

    /// Sets the host's own terminal theme (`None`: the app's).
    pub fn set_terminal_theme(&mut self, key: Option<String>, cx: &mut Context<Self>) {
        if self.own_term.as_ref().map(|(k, _)| k) == key.as_ref() {
            return;
        }
        self.own_term = key.and_then(|k| {
            let p = crate::settings::terminal_palette(&k, cx)?;
            Some((k, p))
        });
        cx.notify();
    }

    /// The theme this terminal paints with: the app's, with the host's own
    /// terminal colours if it has some.
    pub(crate) fn theme(&self, cx: &App) -> Theme {
        let t = Theme::get(cx);
        match &self.own_term {
            Some((_, p)) => t.with_terminal(p),
            None => t.clone(),
        }
    }

    /// Sets the tab's base font size (`None`: the settings' or skin's).
    pub fn set_base_font(&mut self, size: Option<f32>, cx: &mut Context<Self>) {
        self.base_font = size;
        cx.notify();
    }

    /// Shows the session-limit banner (after [`Self::show_error`]), or
    /// takes it away.
    pub fn set_limit(
        &mut self,
        panel: Option<crate::server_close::LimitPanel>,
        cx: &mut Context<Self>,
    ) {
        self.limit = panel;
        cx.notify();
    }

    /// The session-limit banner: heading, line, the sessions with End,
    /// End all detached, Connect from this device and Close.
    fn limit_banner(
        &self,
        limit: crate::server_close::LimitPanel,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use gpui::prelude::FluentBuilder;
        use opnterm_sync::server_tabs::{CONNECT_HERE, end_all_detached_label};
        let detached = limit.detached();
        let busy = limit.busy;
        let rows = limit.rows.iter().enumerate().map(|(i, r)| {
            let id = r.id;
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .py(px(4.0))
                .child(
                    div()
                        .w(px(180.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(r.host.clone()),
                )
                .child(
                    div()
                        .w(px(140.0))
                        .text_color(if r.detached {
                            theme.text_muted
                        } else {
                            theme.success
                        })
                        .child(r.state.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .text_color(theme.text_muted)
                        .child(r.started.clone()),
                )
                .when(!busy, |d| {
                    d.child(
                        button(("limit-end", i), "End".into(), false, theme).on_click(
                            cx.listener(move |this, _, _, cx| this.end_on_server(vec![id], cx)),
                        ),
                    )
                })
        });
        let n = detached.len();
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(12.0))
            .bg(theme.bg_panel)
            .border_t_1()
            .border_color(theme.warning)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .text_color(theme.text)
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _: &MouseDownEvent, _, _| v.overlay_click = true),
            )
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(limit.title.clone()),
            )
            .child(div().text_color(theme.text_muted).child(limit.body.clone()))
            .child(
                div()
                    .id("limit-rows")
                    .flex()
                    .flex_col()
                    .max_h(px(180.0))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .when(busy, |d| {
                        d.child(div().text_color(theme.text_muted).child("Ending\u{2026}"))
                    })
                    .when(!busy && n > 0, |d| {
                        d.child(
                            button(
                                "limit-end-all",
                                end_all_detached_label(n).into(),
                                true,
                                theme,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.end_on_server(detached.clone(), cx),
                            )),
                        )
                    })
                    .child(div().flex_1())
                    .when(!busy, |d| {
                        d.child(
                            button("limit-here", CONNECT_HERE.into(), false, theme).on_click(
                                cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::ConnectHere)),
                            ),
                        )
                    })
                    .child(
                        button("limit-close", "Close".into(), false, theme).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::CloseRequested)),
                        ),
                    ),
            )
    }

    fn end_on_server(&mut self, ids: Vec<uuid::Uuid>, cx: &mut Context<Self>) {
        if let Some(l) = &mut self.limit {
            l.busy = true;
        }
        cx.emit(TerminalEvent::EndServerSessions(ids));
        cx.notify();
    }

    /// Connects a (new) session, e.g. after Reconnect. Output so far stays.
    pub fn attach(&mut self, session: SessionHandle, cx: &mut Context<Self>) {
        self.limit = None;
        let SessionHandle { events, input } = session;
        // A new session: a half-typed line before it doesn't count.
        *self.recorder.get_mut() = opnterm_core::cmd_history::Recorder::new();
        let (tx, rx) = async_channel::unbounded::<SessionInput>();
        // Writes go through an unbounded queue so the UI never waits on a
        // slow session; one task forwards them in order.
        self._forward = cx.background_spawn(async move {
            while let Ok(msg) = rx.recv().await {
                if input.send(msg).await.is_err() {
                    break;
                }
            }
        });
        self._pump = cx.spawn(async move |this, cx| pump(this, events, cx).await);
        self.outbox = Some(tx);
        self.sent_size = None;
        self.ended = None;
        self._retry_timer = Task::ready(());
        // A tab whose first connection this is has nothing to set apart.
        if self.closed.take().is_some() && self.had_session {
            // The old session's modes undone, and where it ended marked in
            // the scrollback (#62); the new output starts on a fresh line.
            let line = self.closed_at.take().map(|(why, at)| {
                opnterm_term::reconnect::separator(
                    &why,
                    &at.format("%H:%M:%S").to_string(),
                    &chrono::Local::now().format("%H:%M:%S").to_string(),
                    self.size.cols,
                )
            });
            self.model
                .feed(&opnterm_term::reconnect::reconnect_bytes(line.as_deref()));
        }
        self.had_session = true;
        self.send_size();
        cx.emit(TerminalEvent::Connected);
        cx.notify();
    }

    /// Whether the session has ended (the banner is showing).
    pub fn is_closed(&self) -> bool {
        self.closed.is_some()
    }

    /// The grid size the view currently has.
    pub fn size(&self) -> TermSize {
        self.size
    }

    /// Host font size, else the settings', else the skin's; then zoom.
    pub(crate) fn font_size(&self, theme: &Theme) -> f32 {
        zoom(
            self.base_font
                .or(self.prefs.font_size)
                .unwrap_or(f32::from(theme.mono_size)),
            self.zoom_steps,
        )
    }

    /// The settings' terminal font, else the skin's.
    pub(crate) fn font_family(&self, theme: &Theme) -> gpui::SharedString {
        match &self.prefs.font_family {
            Some(f) => f.clone().into(),
            None => theme.mono_font.clone(),
        }
    }

    pub(crate) fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn send(&self, msg: SessionInput) {
        if let Some(tx) = &self.outbox {
            // Unbounded: fails only once the forwarder is gone (closed).
            let _ = tx.try_send(msg);
        }
    }

    /// Types `bytes` into the session (a snippet). Ignored once it ended.
    pub fn send_text(&self, bytes: Vec<u8>) {
        self.send_typed(bytes);
    }

    /// Sends `command` (one or more lines) and saves what it prints (#17):
    /// the line the cursor is on is taken for the prompt, the tab's
    /// highlighting profile gives the paging. [`TerminalEvent::CaptureDone`]
    /// comes with `tag` when it ends. False when the tab has ended or is
    /// capturing already.
    pub fn start_capture(&mut self, tag: u64, command: &str, cx: &mut Context<Self>) -> bool {
        if self.closed.is_some() || self.outbox.is_none() || self.capture.is_some() {
            return false;
        }
        let prompt = self.model.cursor_line();
        let lib = Profiles::lib(cx);
        let profile = self.hl.choice.id().and_then(|id| lib.get(id)).cloned();
        let mut capture =
            opnterm_highlight::capture::Capture::new(&prompt, command, profile.as_ref(), 0);
        let Some(first) = capture.start(0) else {
            return false;
        };
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CAPTURE_TICK).await;
                let going = this.update(cx, |v, cx| v.tick_capture(cx)).unwrap_or(false);
                if !going {
                    break;
                }
            }
        });
        self.capture = Some(CaptureRun {
            tag,
            capture,
            started: Instant::now(),
            _ticker: ticker,
        });
        self.send_typed(first);
        true
    }

    /// Whether a capture is running.
    pub fn capturing(&self) -> bool {
        self.capture.is_some()
    }

    /// Checks the running capture; false once there is none.
    fn tick_capture(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(run) = self.capture.as_mut() else {
            return false;
        };
        let now = run.now_ms();
        let step = run.capture.tick(now);
        self.capture_step(step, cx);
        self.capture.is_some()
    }

    fn capture_step(
        &mut self,
        step: Option<opnterm_highlight::capture::Step>,
        cx: &mut Context<Self>,
    ) {
        use opnterm_highlight::capture::Step;
        match step {
            Some(Step::Send(b)) => self.send_bytes(b),
            Some(Step::Done(outcome)) => {
                if let Some(run) = self.capture.take() {
                    cx.emit(TerminalEvent::CaptureDone {
                        tag: run.tag,
                        outcome,
                    });
                }
            }
            None => {}
        }
    }

    /// Traffic over the last minute.
    pub fn throughput(&self) -> Throughput {
        let now = Instant::now();
        let m = self.meter.borrow();
        let (rate_in, rate_out) = m.rates(now);
        Throughput {
            rate_in,
            rate_out,
            history: m.history(now, 60),
            history_split: m.history_split(now, 60),
        }
    }

    /// Sends what the user typed, pasted or ran (a snippet), watched for
    /// command history (#105). Other bytes (mouse reports, the emulator's
    /// replies, a filled-in sudo password) go straight to
    /// [`Self::send_bytes`].
    fn send_typed(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() && self.closed.is_none() {
            let alt = self
                .model
                .mode()
                .contains(opnterm_term::TermMode::ALT_SCREEN);
            let model = &self.model;
            if let Some(line) =
                self.recorder
                    .borrow_mut()
                    .input(&bytes, || model.cursor_logical_line(), alt)
            {
                self.kept.borrow_mut().push(line);
            }
        }
        self.send_bytes(bytes);
    }

    fn send_bytes(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() && self.closed.is_none() {
            self.meter
                .borrow_mut()
                .record(Instant::now(), 0, bytes.len());
            self.send(SessionInput::Data(Bytes::from(bytes)));
        }
    }

    fn send_size(&mut self) {
        if self.geometry.is_some() && self.sent_size != Some(self.size) && self.outbox.is_some() {
            self.send(SessionInput::Resize(self.size));
            self.sent_size = Some(self.size);
        }
    }

    /// Called by the element during prepaint with the measured grid.
    pub(crate) fn set_layout(&mut self, geometry: GridGeometry, size: TermSize) {
        self.geometry = Some(geometry);
        if (size.cols, size.rows) != (self.size.cols, self.size.rows) {
            self.model.resize(size);
            self.selection = None;
            // Reflow moves text between lines: recompute the hits.
            self.research();
        }
        self.size = size;
        self.send_size();
    }

    /// Feeds one coalesced batch of output (called at most once per frame).
    fn apply(&mut self, batch: Batch, cx: &mut Context<Self>) {
        if !batch.data.is_empty() {
            self.last_output = Instant::now();
            // Output re-arms "Alert when quiet". "New output" is reported
            // every time; the window marks the tab only when it is not in
            // front.
            self.alerted = false;
            if self.alert_activity {
                cx.emit(TerminalEvent::Attention("New output".into()));
            }
            let before = self.model.scrolled_total();
            self.meter
                .borrow_mut()
                .record(Instant::now(), batch.data.len(), 0);
            self.model.feed(&batch.data);
            if let Some(line) = self.recorder.get_mut().output(&batch.data) {
                self.kept.get_mut().push(line);
            }
            let lines = std::mem::take(self.kept.get_mut());
            if let Some(last) = lines.last() {
                self.last_command = Some(last.clone());
            }
            for line in opnterm_core::terminal_behaviour::history_lines(self.history_on, &lines) {
                cx.emit(TerminalEvent::CommandKept(line.to_string()));
            }
            self.send_startup();
            if let Some(run) = self.capture.as_mut() {
                let now = run.now_ms();
                let step = run.capture.feed(&batch.data, now);
                self.capture_step(step, cx);
            }
            // Written on the log's own thread; never blocks the UI.
            if let Some(log) = &self.log {
                log.write(&batch.data);
            }
            // Lines pushed into history, including ones evicted at the
            // scrollback cap, so selection and hits stay on their text.
            let grew = i32::try_from(self.model.scrolled_total() - before).unwrap_or(i32::MAX);
            if grew > 0 {
                if let Some(s) = &mut self.selection {
                    s.shift_up(grew);
                }
                if let Some(s) = &mut self.search {
                    s.shift_up(grew);
                }
            }
            if self.refresh_profile(cx) {
                cx.emit(TerminalEvent::ProfileChanged);
            }
            // Replies the emulator owes the application (cursor reports etc.).
            let replies = self.model.take_pty_writes();
            self.send_bytes(replies);
            // No audible bell yet; drain the flag so it does not pile up.
            self.model.take_bell();
            // A program copied text (OSC 52), e.g. a tmux selection.
            if let Some(text) = self.model.take_clipboard() {
                let note = copied_note(&text, CopySource::Program);
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                if let Some(note) = note {
                    self.show_note_for(note, COPIED_NOTE_FOR, cx);
                }
            }
            self.check_sudo_prompt();
        }
        if let Some(reason) = batch.closed {
            if let Some(mut run) = self.capture.take() {
                let outcome = run.capture.stop();
                cx.emit(TerminalEvent::CaptureDone {
                    tag: run.tag,
                    outcome,
                });
            }
            let text = if self.is_port && reason == opnterm_core::session::CloseReason::Exited(None)
            {
                "Port closed".to_string()
            } else {
                close_reason_text(&reason)
            };
            self.closed_at = Some((text.clone(), chrono::Local::now()));
            self.closed = Some(text.clone());
            self.outbox = None;
            self.selecting = false;
            self.sudo_offer = false;
            // Ended to connect again (the tab's menu): whatever the host's
            // settings say about a session that ends.
            if std::mem::take(&mut self.restarting) {
                self.ended = Some(Ended::Stopped);
                cx.emit(TerminalEvent::Closed(text));
                self.reconnect(cx);
                cx.notify();
                return;
            }
            match session_end(&reason) {
                SessionEnd::Ended { error } => {
                    self.ended = Some(Ended::Done { error });
                    // "When the shell exits": a clean exit closes the tab
                    // unless it is set to be kept.
                    if let Some(setting) = self.exit_setting
                        && self.keep.on_exit(setting, &reason)
                            == opnterm_core::terminal_behaviour::ExitOutcome::Close
                    {
                        cx.emit(TerminalEvent::Closed(text.clone()));
                        cx.emit(TerminalEvent::CloseRequested);
                        cx.notify();
                        return;
                    }
                }
                SessionEnd::Lost if self.auto_reconnect => self.schedule_retry(0, cx),
                SessionEnd::Lost => self.ended = Some(Ended::Stopped),
            }
            cx.emit(TerminalEvent::Closed(text));
        }
        cx.notify();
    }

    fn cell_under(&self, position: Point<Pixels>) -> Option<(i32, u16)> {
        let g = self.geometry?;
        let x = f32::from(position.x - g.origin.x);
        let y = f32::from(position.y - g.origin.y);
        let (row, col) = cell_at(x, y, g.cell, self.size);
        Some((viewport_to_line(row, self.model.display_offset()), col))
    }

    pub(crate) fn selection_range(&self) -> Option<SelRange> {
        self.selection
            .as_ref()
            .and_then(|s| self.model.selection_range(s))
    }

    // ----- mouse -----

    /// The viewport cell under `position`, clamped to the grid.
    fn viewport_cell(&self, position: Point<Pixels>) -> Option<(u16, u16)> {
        let g = self.geometry?;
        let x = f32::from(position.x - g.origin.x);
        let y = f32::from(position.y - g.origin.y);
        let (row, col) = cell_at(x, y, g.cell, self.size);
        Some((col, row))
    }

    /// Sends a mouse event to the program when it asked for mouse events
    /// and Shift is not held (Shift keeps OpnTerm's own selection, as in
    /// other terminals). Returns whether it was sent.
    fn report_mouse(
        &mut self,
        button: TermButton,
        action: MouseAction,
        position: Point<Pixels>,
        m: &gpui::Modifiers,
    ) -> bool {
        if m.shift || self.closed.is_some() || !mouse_reporting(self.model.mode()) {
            return false;
        }
        let Some((col, row)) = self.viewport_cell(position) else {
            return false;
        };
        let mods = MouseMods {
            shift: false,
            alt: m.alt,
            ctrl: m.control,
        };
        if let Some(bytes) = mouse_report(self.model.mode(), button, action, col, row, mods) {
            self.send_bytes(bytes);
        }
        true
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.user_active();
        if std::mem::take(&mut self.overlay_click) {
            return;
        }
        if !e.modifiers.platform
            && self.report_mouse(
                TermButton::Left,
                MouseAction::Press,
                e.position,
                &e.modifiers,
            )
        {
            self.mouse_held = self
                .viewport_cell(e.position)
                .map(|c| (TermButton::Left, c));
            self.selection = None;
            cx.notify();
            return;
        }
        let Some(pos) = self.cell_under(e.position) else {
            return;
        };
        if e.modifiers.secondary(cx) {
            if let Some(url) = self.model.url_at(pos.0, pos.1) {
                crate::settings::open_link(&url, cx);
            }
            return;
        }
        let kind = SelectionKind::from_clicks(e.click_count);
        if e.modifiers.shift
            && let Some(sel) = &mut self.selection
        {
            sel.extend(pos);
        } else {
            self.selection = Some(Selection::new(kind, pos));
        }
        self.selecting = true;
        cx.notify();
    }

    /// Mouse moved anywhere in the window (registered by the element).
    pub(crate) fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some((y0, start)) = self.bar_drag {
            if let Some(track) = self.bar_track() {
                let dy = f32::from(position.y - y0);
                let target = self
                    .scroll_pos()
                    .drag(f32::from(track.size.height), start, dy);
                self.scroll_to_offset(target, cx);
            }
            return;
        }
        if let Some((button, last)) = self.mouse_held {
            if let Some(cell) = self.viewport_cell(position)
                && cell != last
            {
                self.mouse_held = Some((button, cell));
                let m = gpui::Modifiers::default();
                self.report_mouse(button, MouseAction::Drag, position, &m);
            }
            return;
        }
        if !self.selecting {
            return;
        }
        self.drag_pos = Some(position);
        self.extend_to(position, cx);
        // Past the top or bottom edge: keep scrolling (and extending) while
        // the button is held, even if the mouse stops moving.
        if self.autoscroll.is_none() && self.edge_scroll(position) != 0 {
            self.autoscroll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(AUTOSCROLL_STEP).await;
                    let go = this.update(cx, |v, cx| v.autoscroll_step(cx));
                    if !go.unwrap_or(false) {
                        break;
                    }
                }
            }));
        }
    }

    /// Extends the selection to the cell under `position` (clamped to the
    /// visible grid).
    fn extend_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(pos) = self.cell_under(position)
            && let Some(sel) = &mut self.selection
            && sel.head != pos
        {
            sel.extend(pos);
            cx.notify();
        }
    }

    /// Lines to scroll for a drag at `position` (0 inside the grid).
    fn edge_scroll(&self, position: Point<Pixels>) -> i32 {
        let Some(g) = self.geometry else {
            return 0;
        };
        let top = f32::from(g.origin.y);
        let bottom = top + g.cell.cell_height * f32::from(self.size.rows);
        autoscroll_lines(f32::from(position.y), top, bottom, g.cell.cell_height)
    }

    /// One step of edge scrolling; returns whether to keep going.
    fn autoscroll_step(&mut self, cx: &mut Context<Self>) -> bool {
        let pos = match (self.selecting, self.drag_pos) {
            (true, Some(p)) => p,
            _ => {
                self.autoscroll = None;
                return false;
            }
        };
        let lines = self.edge_scroll(pos);
        if lines == 0 {
            self.autoscroll = None;
            return false;
        }
        self.model.scroll(lines);
        self.extend_to(pos, cx);
        self.note_scroll(cx);
        cx.notify();
        true
    }

    /// The mouse button went up. With "Copy on select", a finished
    /// selection goes to the clipboard.
    /// A mouse button went up anywhere in the window.
    pub(crate) fn mouse_up(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.bar_drag.take().is_some() {
            self.note_scroll(cx);
            cx.notify();
            return;
        }
        if let Some((button, _)) = self.mouse_held.take() {
            let m = gpui::Modifiers::default();
            self.report_mouse(button, MouseAction::Release, position, &m);
            return;
        }
        self.end_drag(cx);
    }

    pub(crate) fn end_drag(&mut self, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.selecting, false);
        self.drag_pos = None;
        self.autoscroll = None;
        if was && self.prefs.copy_on_select {
            self.copy_selection(cx);
        }
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self
            .selection
            .as_ref()
            .and_then(|s| self.model.selected_text(s))
            .filter(|t| !t.is_empty())
        {
            let note = copied_note(&text, CopySource::Selection);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            if let Some(note) = note {
                self.show_note_for(note, COPIED_NOTE_FOR, cx);
            }
        }
    }

    /// Right-click: pastes ("Right-click pastes") or opens the menu.
    fn right_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        // Programs that read the mouse (tmux's menus) get the right button.
        if self.report_mouse(
            TermButton::Right,
            MouseAction::Press,
            e.position,
            &e.modifiers,
        ) {
            self.mouse_held = self
                .viewport_cell(e.position)
                .map(|c| (TermButton::Right, c));
            cx.stop_propagation();
            return;
        }
        if self.prefs.right_click_paste {
            self.paste_clipboard(cx);
        } else {
            self.menu = Some(e.position);
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn scroll_wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let cell_h = self.geometry.map_or(16.0, |g| g.cell.cell_height);
        let delta = match e.delta {
            ScrollDelta::Lines(p) => p.y,
            ScrollDelta::Pixels(p) => f32::from(p.y) / cell_h,
        };
        let lines = self.wheel.lines(delta);
        if lines != 0 && mouse_reporting(self.model.mode()) && !e.modifiers.shift {
            let button = if lines > 0 {
                TermButton::WheelUp
            } else {
                TermButton::WheelDown
            };
            for _ in 0..lines.unsigned_abs().min(20) {
                self.report_mouse(button, MouseAction::Press, e.position, &e.modifiers);
            }
            return;
        }
        match wheel_action(lines, self.model.mode()) {
            WheelAction::Scrollback(n) => {
                self.model.scroll(n);
                self.note_scroll(cx);
                cx.notify();
            }
            WheelAction::Send(bytes) => self.send_bytes(bytes),
            WheelAction::Nothing => {}
        }
    }

    // ----- scroll bar -----

    /// The scrollback as the scroll bar sees it.
    pub(crate) fn scroll_pos(&self) -> ScrollPos {
        ScrollPos {
            history: self.model.history_size(),
            rows: usize::from(self.size.rows),
            offset: self.model.display_offset(),
        }
    }

    /// Whether the bar can show at all (setting, scrollback, not on the
    /// alternate screen).
    fn bar_available(&self) -> bool {
        bar_available(
            self.prefs.scroll_bar,
            self.model.history_size(),
            self.model
                .mode()
                .contains(opnterm_term::TermMode::ALT_SCREEN),
        )
    }

    /// Whether the bar is drawn now.
    pub(crate) fn bar_shown(&self) -> bool {
        let recent = self.bar_until.is_some_and(|t| Instant::now() < t);
        bar_visible(
            self.prefs.scroll_bar,
            self.model.history_size(),
            self.model
                .mode()
                .contains(opnterm_term::TermMode::ALT_SCREEN),
            self.bar_wide() || recent,
        )
    }

    /// Hovered or dragged: drawn wider, with its track.
    pub(crate) fn bar_wide(&self) -> bool {
        self.bar_hover || self.bar_drag.is_some()
    }

    /// The scroll bar's track in window coordinates (at its hover width).
    pub(crate) fn bar_track(&self) -> Option<Bounds<Pixels>> {
        use crate::theme::metrics as m;
        let b = self.geometry?.bounds;
        let inset = px(m::SCROLL_BAR_INSET);
        let w = px(m::SCROLL_BAR_WIDTH_HOVER);
        let h = (b.size.height - inset * 2.0).max(px(0.0));
        Some(Bounds::new(
            gpui::point(b.origin.x + b.size.width - inset - w, b.origin.y + inset),
            gpui::size(w, h),
        ))
    }

    /// The view was scrolled: "When scrolling" shows the bar for a moment.
    /// One delayed repaint hides it again; no timer runs per frame.
    fn note_scroll(&mut self, cx: &mut Context<Self>) {
        if self.prefs.scroll_bar != ScrollBarMode::WhenScrolling {
            return;
        }
        self.bar_until = Some(Instant::now() + SCROLL_BAR_LINGER);
        self._bar_timer = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(SCROLL_BAR_LINGER + Duration::from_millis(20))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        });
    }

    /// Scrolls so the display offset is `target` lines up into history.
    fn scroll_to_offset(&mut self, target: usize, cx: &mut Context<Self>) {
        let now = self.model.display_offset();
        if target != now {
            let delta =
                i64::try_from(target).unwrap_or(i64::MAX) - i64::try_from(now).unwrap_or(i64::MAX);
            self.model
                .scroll(i32::try_from(delta).unwrap_or(if delta > 0 {
                    i32::MAX
                } else {
                    i32::MIN
                }));
        }
        self.note_scroll(cx);
        cx.notify();
    }

    /// A press on the scroll bar's strip: grabs the thumb, or pages toward
    /// the press. It never reaches the program or starts a selection.
    fn bar_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // The terminal's own handler (which runs next) only takes focus.
        self.overlay_click = true;
        if !self.bar_available() {
            return;
        }
        let Some(track) = self.bar_track() else {
            return;
        };
        let pos = self.scroll_pos();
        let y = f32::from(e.position.y - track.origin.y);
        match pos.hit(f32::from(track.size.height), y) {
            Some(TrackHit::Thumb) => {
                self.bar_drag = Some((e.position.y, pos.offset));
                cx.notify();
            }
            Some(hit) => self.scroll_to_offset(pos.page(hit), cx),
            None => {}
        }
    }

    fn bar_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.bar_hover != *hovered {
            self.bar_hover = *hovered;
            if !hovered {
                // Linger a moment after the pointer leaves.
                self.note_scroll(cx);
            }
            cx.notify();
        }
    }

    // ----- keyboard -----

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if crate::typed_key::waits(k, &self.composing) {
            return;
        }
        // ⌥ as Meta sends the key itself, not the character it would type.
        if k.modifiers.alt && self.prefs.option_as_meta {
            self.press(k, cx);
        } else if let Some(k) = crate::typed_key::meant(k) {
            self.press(&k, cx);
        }
    }

    /// A key press, or text that came without one
    /// ([`crate::typed_key::text_key`]).
    fn press(&mut self, k: &gpui::Keystroke, cx: &mut Context<Self>) {
        self.user_active();
        self.composing.clear();
        let m = &k.modifiers;
        if self.pending_paste.is_some() {
            match k.key.as_str() {
                "enter" => self.confirm_paste(cx),
                "escape" => self.cancel_paste(cx),
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if self.search.is_some() && !m.platform && !m.control {
            self.search_key(k.key.as_str(), k.key_char.as_deref(), m.shift, cx);
            cx.stop_propagation();
            return;
        }
        if self.closed.is_some() {
            if k.key == "enter" && !m.modified() {
                self.reconnect(cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.sudo_offer {
            match k.key.as_str() {
                "enter" if !m.modified() => {
                    self.fill_sudo(cx);
                    cx.emit(TerminalEvent::AnsweredSudo { fill: true });
                    cx.stop_propagation();
                    return;
                }
                "escape" => {
                    self.put_offer_away(cx);
                    cx.emit(TerminalEvent::AnsweredSudo { fill: false });
                    cx.stop_propagation();
                    return;
                }
                // Typing the password by hand: step aside.
                _ => {
                    self.put_offer_away(cx);
                    cx.emit(TerminalEvent::AnsweredSudo { fill: false });
                }
            }
        }
        let Some(bytes) = self.encode_key(k) else {
            return;
        };
        cx.stop_propagation();
        self.selection = None;
        self.model.scroll_to_bottom();
        self.send_typed(bytes);
        cx.emit(TerminalEvent::Typed(k.clone()));
        cx.notify();
    }

    /// The bytes `k` sends in this terminal's current mode.
    fn encode_key(&self, k: &gpui::Keystroke) -> Option<Vec<u8>> {
        let m = &k.modifiers;
        let mods = Modifiers {
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
            cmd: m.platform,
        };
        encode_keystroke(
            &k.key,
            k.key_char.as_deref(),
            mods,
            self.model.mode(),
            self.prefs.option_as_meta,
        )
    }

    /// Whether keys typed in another pane of the shared keyboard group
    /// reach this one: not once the session ended, nor while this pane
    /// has its own search bar, paste confirmation or sudo offer showing
    /// (those keys are for this pane alone).
    fn takes_shared_input(&self) -> bool {
        self.closed.is_none()
            && self.search.is_none()
            && self.pending_paste.is_none()
            && !self.sudo_offer
    }

    /// Takes the offer down until the prompt is gone.
    fn put_offer_away(&mut self, cx: &mut Context<Self>) {
        self.sudo_offer = false;
        self.sudo_quiet = true;
        cx.notify();
    }

    /// Another pane of the shared keyboard group answered its offer to fill
    /// the sudo password: if this one offers its own too, it is filled (or
    /// put away) here as well. No password goes from one pane to another.
    pub fn answer_shared_sudo(&mut self, fill: bool, cx: &mut Context<Self>) {
        if !self.sudo_offer
            || self.closed.is_some()
            || self.search.is_some()
            || self.pending_paste.is_some()
        {
            return;
        }
        if fill {
            self.user_active();
            self.fill_sudo(cx);
        } else {
            self.put_offer_away(cx);
        }
    }

    /// Types a key from another pane of the shared keyboard group, encoded
    /// for this terminal's own mode (see [`Self::takes_shared_input`]). At a
    /// sudo prompt with the offer showing, only Enter and Esc count: they
    /// answer it, as they would in this pane.
    pub fn type_shared_key(&mut self, k: &gpui::Keystroke, cx: &mut Context<Self>) {
        if self.sudo_offer {
            match k.key.as_str() {
                "enter" if !k.modifiers.modified() => self.answer_shared_sudo(true, cx),
                "escape" => self.answer_shared_sudo(false, cx),
                _ => {}
            }
            return;
        }
        if !self.takes_shared_input() {
            return;
        }
        let Some(bytes) = self.encode_key(k) else {
            return;
        };
        self.user_active();
        self.selection = None;
        self.model.scroll_to_bottom();
        self.send_typed(bytes);
        cx.notify();
    }

    /// Pastes text from another pane of the shared keyboard group (no
    /// warning: it was confirmed where it was pasted).
    pub fn paste_shared(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.takes_shared_input() {
            return;
        }
        self.user_active();
        self.selection = None;
        self.model.scroll_to_bottom();
        self.send_typed(paste_bytes(text, self.model.mode()));
        cx.notify();
    }

    fn search_key(&mut self, key: &str, ch: Option<&str>, shift: bool, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        match key {
            "escape" => {
                self.search = None;
                cx.notify();
                return;
            }
            "enter" if shift => search.newer(),
            "enter" | "up" => search.older(),
            "down" => search.newer(),
            "backspace" => {
                search.query.pop();
                self.research();
            }
            _ => match ch {
                Some(t) if !t.is_empty() && !t.chars().any(char::is_control) => {
                    search.query.push_str(t);
                    self.research();
                }
                _ => return,
            },
        }
        self.reveal_match();
        cx.notify();
    }

    fn research(&mut self) {
        let Some(search) = &mut self.search else {
            return;
        };
        // Case-insensitive unless the query has capitals ("smart case").
        let case = search.query.chars().any(char::is_uppercase);
        let found = self.model.search(&search.query, case);
        search.set_matches(found);
    }

    fn reveal_match(&mut self) {
        if let Some(line) = self
            .search
            .as_ref()
            .and_then(|s| s.active_match())
            .map(|m| m.line)
        {
            self.model.scroll_to_line(line);
        }
    }

    // ----- actions -----

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(cx);
    }

    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if self.closed.is_some() {
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        // An image (a screenshot, a copied image file) with no text: copied
        // to the host and its path typed (#94). Text pastes as text.
        let text = item.text().filter(|t| !t.is_empty());
        if text.is_none() {
            let images = clipboard_images(&item);
            if !images.is_empty() {
                cx.emit(TerminalEvent::PasteImages(images));
                return;
            }
        }
        let Some(text) = text else {
            return;
        };
        if self.prefs.warn_multiline_paste && paste_needs_warning(&text) {
            self.pending_paste = Some(text);
            cx.notify();
        } else {
            self.do_paste(&text, cx);
        }
    }

    /// Images were copied to the host: types their paths (`typed`) and
    /// says so (`note`); or says why not (`typed` empty).
    pub fn pasted(&mut self, typed: String, note: String, cx: &mut Context<Self>) {
        if !typed.is_empty() && self.closed.is_none() {
            self.selection = None;
            self.model.scroll_to_bottom();
            self.send_typed(typed.into_bytes());
        }
        self.show_note(note, cx);
    }

    /// Image files dropped on the terminal (#94).
    fn dropped(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        if self.closed.is_some() {
            return;
        }
        let images = image_files(paths.paths());
        if images.is_empty() {
            self.show_note(
                "Only images can be dropped on a terminal (PNG, JPEG, GIF or WebP).".into(),
                cx,
            );
            return;
        }
        cx.emit(TerminalEvent::PasteImages(images));
    }

    fn do_paste(&mut self, text: &str, cx: &mut Context<Self>) {
        self.selection = None;
        self.model.scroll_to_bottom();
        self.send_typed(paste_bytes(text, self.model.mode()));
        cx.emit(TerminalEvent::Pasted(text.to_string()));
        cx.notify();
    }

    fn confirm_paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.pending_paste.take() {
            self.do_paste(&text, cx);
        }
    }

    fn cancel_paste(&mut self, cx: &mut Context<Self>) {
        self.pending_paste = None;
        cx.notify();
    }

    fn find(&mut self, _: &Find, _: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            self.search = Some(SearchState::default());
        }
        cx.notify();
    }

    fn set_zoom(&mut self, steps: i32, cx: &mut Context<Self>) {
        self.zoom_steps = steps;
        cx.notify();
    }
}

/// Drains session events into the view: everything queued is fed as one
/// batch, then the pump waits a frame, so the view is notified at most once
/// per frame however fast output arrives.
async fn pump(
    this: WeakEntity<TerminalView>,
    mut events: mpsc::Receiver<SessionEvent>,
    cx: &mut AsyncApp,
) {
    loop {
        let batch = match events.recv().await {
            Some(first) => opnterm_term::pump::drain_batch(first, &mut events, BATCH_BUDGET),
            None => Batch {
                data: Vec::new(),
                closed: Some(channel_ended()),
            },
        };
        let done = batch.closed.is_some();
        if this.update(cx, |v, cx| v.apply(batch, cx)).is_err() || done {
            return;
        }
        cx.background_executor().timer(FRAME_INTERVAL).await;
    }
}

fn button(
    id: impl Into<gpui::ElementId>,
    label: SharedString,
    primary: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let b = div()
        .id(id)
        .px(px(10.0))
        .py(px(4.0))
        .rounded(theme.radius)
        .cursor(CursorStyle::PointingHand);
    if primary {
        b.bg(theme.accent).text_color(theme.accent_text)
    } else {
        b.border_1()
            .border_color(theme.border)
            .text_color(theme.text)
    }
    .child(label)
}

/// Text the system hands over apart from key presses (#146).
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        if let Some(t) = crate::typed_key::handed_over(text)
            && self.accepts_text_input(window, cx)
        {
            // A line break is Enter to the program, as when it is pasted.
            let t = t.replace("\r\n", "\r").replace('\n', "\r");
            self.press(&crate::typed_key::text_key(&t), cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        if self.accepts_text_input(window, cx) {
            self.composing.push_str(text);
        }
        cx.notify();
    }

    /// Where the system puts its list of characters: at the cursor.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let Some(g) = self.geometry else {
            return Some(element);
        };
        let (row, col) = self.model.cursor();
        let (w, h) = (g.cell.cell_width, g.cell.cell_height);
        Some(Bounds::new(
            g.origin + gpui::point(px(w * f32::from(col)), px(h * f32::from(row))),
            gpui::size(px(w), px(h)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.closed.is_none() && self.pending_paste.is_none()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(cx);
        let focused = self.is_focused(window);
        let view = cx.entity();

        let mut root = div()
            .id("terminal")
            .track_focus(&self.focus)
            .key_context("Terminal")
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.dropped(paths, cx)))
            .on_action(cx.listener(Self::find))
            .on_action(
                cx.listener(|this, _: &ZoomIn, _, cx| this.set_zoom(this.zoom_steps + 1, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ZoomOut, _, cx| this.set_zoom(this.zoom_steps - 1, cx)),
            )
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.set_zoom(0, cx)))
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_down))
            .on_scroll(cx.listener(Self::scroll_wheel))
            .cursor(CursorStyle::IBeam)
            .relative()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.term.bg)
            .child(TerminalElement::new(view, focused));

        // The scroll bar's strip along the right edge (inside the padding):
        // hovering it shows and widens the bar, presses on it scroll and
        // never reach the program or the selection. Painted by the element.
        if self.bar_available() {
            root = root.child(
                div()
                    .id("scroll-bar")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(crate::theme::metrics::SCROLL_BAR_ZONE))
                    .cursor(CursorStyle::Arrow)
                    .on_hover(cx.listener(Self::bar_hovered))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::bar_down))
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()),
            );
        } else if self.bar_hover {
            // The strip went away under the pointer (e.g. vim started).
            self.bar_hover = false;
        }

        // Overlay clicks must not start a selection, but still bubble up so
        // the pane gets focus. Child listeners run before the root's.
        let weak = cx.entity().downgrade();
        let stop = move || {
            let weak = weak.clone();
            move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |v, _| v.overlay_click = true);
            }
        };

        if let Some(search) = &self.search {
            let query: SharedString = if search.query.is_empty() {
                "Find".into()
            } else {
                search.query.clone().into()
            };
            root = root.child(
                div()
                    .absolute()
                    .top(px(8.0))
                    .right(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .min_w(px(220.0))
                    .rounded(theme.radius)
                    .bg(theme.bg_input)
                    .border_1()
                    .border_color(theme.accent)
                    .font_family(theme.ui_font.clone())
                    .text_size(theme.ui_size)
                    .cursor(CursorStyle::Arrow)
                    .on_mouse_down(MouseButton::Left, stop())
                    .child(
                        div()
                            .flex_1()
                            .text_color(if search.query.is_empty() {
                                theme.text_muted
                            } else {
                                theme.text
                            })
                            .child(query),
                    )
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child(SharedString::from(search.counter())),
                    ),
            );
        }

        if let (Some(_), Some(limit)) = (&self.closed, self.limit.clone()) {
            root = root.child(self.limit_banner(limit, &theme, cx));
        } else if let Some(reason) = &self.closed {
            let reconnect = theme.strings.get("reconnect", false).to_string();
            let retrying = match self.ended {
                Some(Ended::Retrying { attempt }) => Some(attempt),
                _ => None,
            };
            let headline = match (self.ended, retrying) {
                (_, Some(attempt)) => format!(
                    "Connection lost: {reason}. Reconnecting by itself (try {})",
                    attempt + 1
                ),
                (Some(Ended::Done { error: false }), _) if self.keep.message().is_some() => {
                    opnterm_core::terminal_behaviour::SESSION_ENDED_KEEP.to_string()
                }
                (Some(Ended::Done { .. } | Ended::Waiting { .. }), _) => reason.clone(),
                _ => format!("Disconnected: {reason}"),
            };
            // An exit with code 0 is not an error.
            let calm = matches!(
                self.ended,
                Some(Ended::Done { error: false } | Ended::Waiting { .. })
            );
            let (reconnect, others) = match self.ended {
                Some(Ended::Waiting { others }) => ("Connect".to_string(), others),
                _ => (reconnect, false),
            };
            let buttons = match retrying {
                Some(_) => div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        button("retry-now", "Reconnect now".into(), true, &theme)
                            .on_click(cx.listener(|this, _, _, cx| this.retry_now(cx))),
                    )
                    .child(
                        button("stop-retry", "Stop trying".into(), false, &theme)
                            .on_click(cx.listener(|this, _, _, cx| this.stop_retrying(cx))),
                    ),
                None => div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        button("reconnect", reconnect.into(), true, &theme)
                            .on_click(cx.listener(|this, _, _, cx| this.reconnect(cx))),
                    )
                    .when(others, |d| {
                        d.child(
                            button("connect-all", "Connect all".into(), false, &theme).on_click(
                                cx.listener(|_, _, _, cx| {
                                    cx.emit(TerminalEvent::ConnectRequested { all: true })
                                }),
                            ),
                        )
                    })
                    .child(button("close-tab", "Close".into(), false, &theme).on_click(
                        cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::CloseRequested)),
                    )),
            };
            root = root.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .bg(if calm {
                        theme.bg_panel
                    } else {
                        theme.danger_bg
                    })
                    .border_t_1()
                    .border_color(if calm { theme.border } else { theme.danger })
                    .font_family(theme.ui_font.clone())
                    .text_size(theme.ui_size)
                    .text_color(theme.text)
                    .cursor(CursorStyle::Arrow)
                    .on_mouse_down(MouseButton::Left, stop())
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(headline),
                    )
                    .child(div().flex_1())
                    .child(buttons),
            );
        }

        if let Some(text) = &self.pending_paste {
            let lines = paste_line_count(text);
            let cancel = theme.strings.get("cancel", false).to_string();
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::black().opacity(0.35))
                    .cursor(CursorStyle::Arrow)
                    .on_mouse_down(MouseButton::Left, stop())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .p(px(16.0))
                            .w(px(320.0))
                            .rounded(theme.radius)
                            .bg(theme.bg_panel)
                            .border_1()
                            .border_color(theme.border)
                            .font_family(theme.ui_font.clone())
                            .text_size(theme.ui_size)
                            .text_color(theme.text)
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(format!("Paste {lines} lines?")),
                            )
                            .child(
                                div()
                                    .text_color(theme.text_muted)
                                    .child("Each line may run as a command."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .justify_end()
                                    .gap(px(8.0))
                                    .child(
                                        button("paste-cancel", cancel.into(), false, &theme)
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.cancel_paste(cx)),
                                            ),
                                    )
                                    .child(
                                        button("paste-ok", "Paste".into(), true, &theme).on_click(
                                            cx.listener(|this, _, _, cx| this.confirm_paste(cx)),
                                        ),
                                    ),
                            ),
                    ),
            );
        }
        if let Some(at) = self.menu {
            root = root.child(self.render_menu(at, &theme, cx));
        }
        // The sudo fill offer leads the corner stack (tmux keeps its status
        // line at the bottom).
        let offer = self.sudo_offer.then(|| {
            div()
                .id("sudo-offer")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(theme.bg_panel)
                .border_1()
                .border_color(theme.accent)
                .text_size(px(12.0))
                .text_color(theme.text)
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, stop())
                .on_click(cx.listener(|this, _, _, cx| this.fill_sudo(cx)))
                .child(
                    div()
                        .text_color(theme.accent)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Enter"),
                )
                .child("fills the sudo password")
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .child("\u{00b7} Esc to type it"),
                )
        });
        // Status in the corner: logging, alerts, the last note.
        let mut badges = Vec::new();
        if self.log.is_some() {
            badges.push("\u{25cf} Logging".to_string());
        }
        if self.alert_activity {
            badges.push("Alert on output".to_string());
        }
        if self.alert_quiet {
            badges.push("Alert when quiet".to_string());
        }
        if let Some((n, _)) = &self.note {
            badges.push(n.clone());
        }
        if !badges.is_empty() || offer.is_some() || !self.quick_actions.is_empty() {
            let mut stack = div()
                .absolute()
                .top(px(8.0))
                .right(px(14.0))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(4.0))
                .font_family(theme.ui_font.clone())
                .text_size(px(11.5));
            // Quick actions: small chips in the page 1 pane-header style.
            if !self.quick_actions.is_empty() && self.closed.is_none() {
                let mut strip = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(4.0));
                for (i, q) in self.quick_actions.iter().enumerate() {
                    let command = q.command.clone();
                    strip = strip.child(
                        div()
                            .id(("quick-action", i))
                            .max_w(px(160.0))
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(theme.bg_panel)
                            .border_1()
                            .border_color(theme.border)
                            .text_color(theme.text_muted)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.text_color(theme.text).border_color(theme.accent))
                            .tooltip(crate::widgets::tooltip(q.command.clone()))
                            .on_mouse_down(MouseButton::Left, stop())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_quick_action(&command);
                                cx.notify();
                            }))
                            .child(q.label.clone()),
                    );
                }
                stack = stack.child(strip);
            }
            if let Some(o) = offer {
                stack = stack.child(o);
            }
            for (i, b) in badges.into_iter().enumerate() {
                let logging = i == 0 && self.log.is_some();
                stack = stack.child(
                    div()
                        .max_w(px(420.0))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(theme.bg_panel)
                        .border_1()
                        .border_color(if logging { theme.danger } else { theme.border })
                        .text_color(if logging {
                            theme.danger
                        } else {
                            theme.text_muted
                        })
                        .child(b),
                );
            }
            root = root.child(stack);
        }
        root
    }
}

impl TerminalView {
    /// The right-click menu: Copy, Paste, and (SSH tabs) Open files here.
    fn render_menu(
        &self,
        at: Point<Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let has_selection = self.selection_range().is_some();
        let item = |id: &'static str, label: &'static str, enabled: bool| {
            let d = div()
                .id(id)
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .child(label);
            if enabled {
                d.cursor_pointer().hover(|s| s.bg(theme.accent_soft))
            } else {
                d.text_color(theme.text_muted)
            }
        };
        let mut list = div()
            .id("terminal-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(180.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .child({
                let copy = item("menu-copy", "Copy", has_selection);
                if has_selection {
                    copy.on_click(cx.listener(|this, _, _, cx| {
                        this.copy_selection(cx);
                        this.menu = None;
                        cx.notify();
                    }))
                } else {
                    copy
                }
            })
            .child(
                item("menu-paste", "Paste", self.closed.is_none()).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.menu = None;
                        this.paste_clipboard(cx);
                        cx.notify();
                    },
                )),
            );
        let sep = || div().my(px(4.0)).h(px(1.0)).bg(theme.border);
        // The snippets panel (also the tab bar's Snippets button, ⌥⌘S).
        let snippets_open = crate::CommandsShown::get(cx);
        list = list.child(sep()).child(
            item(
                "menu-snippets",
                if snippets_open {
                    "Hide snippets"
                } else {
                    "Snippets\u{2026}"
                },
                true,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.menu = None;
                window.dispatch_action(Box::new(crate::ToggleSnippets), cx);
                cx.notify();
            })),
        );
        // The command history of this tab's host (#105).
        list = list.child(
            item("menu-history", "History\u{2026}", true).on_click(cx.listener(
                |this, _, _, cx| {
                    this.menu = None;
                    cx.emit(TerminalEvent::ShowHistory);
                    cx.notify();
                },
            )),
        );
        let act = |id: &'static str, label: &'static str, f: fn(&mut Self, &mut Context<Self>)| {
            item(id, label, true).on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                f(this, cx);
                cx.notify();
            }))
        };
        let logging = self.log.is_some();
        list = list
            .child(sep())
            .child(if logging {
                act(
                    "menu-log",
                    "Stop logging and save\u{2026}",
                    Self::stop_logging,
                )
            } else {
                act("menu-log", "Start logging", Self::start_logging)
            })
            .child(act(
                "menu-save-sb",
                "Save scrollback\u{2026}",
                Self::save_scrollback,
            ))
            .child(act("menu-copy-all", "Copy all", Self::copy_all))
            .child(act(
                "menu-clear-sb",
                "Clear scrollback",
                Self::clear_scrollback,
            ))
            .child(act("menu-logs-folder", "Show logs folder", |_, cx| {
                let dir = opnterm_state::log_dir();
                let _ = std::fs::create_dir_all(&dir);
                cx.open_with_system(&dir);
            }))
            .child(sep())
            .child(act(
                "menu-alert-output",
                if self.alert_activity {
                    "\u{2713} Alert on new output"
                } else {
                    "Alert on new output"
                },
                |this, _| {
                    this.alert_activity = !this.alert_activity;
                    this.alerted = false;
                },
            ))
            .child(act(
                "menu-alert-quiet",
                if self.alert_quiet {
                    "\u{2713} Alert when quiet for 30 s"
                } else {
                    "Alert when quiet for 30 s"
                },
                Self::toggle_quiet_alert,
            ));
        if self.files_here {
            list = list
                .child(sep())
                .child(
                    item("menu-files", "Open files here", true).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.menu = None;
                            cx.emit(TerminalEvent::OpenFilesHere);
                            cx.notify();
                        },
                    )),
                );
        }
        deferred(anchored().position(at).snap_to_window().child(list))
            .with_priority(1)
            .into_any_element()
    }
}

/// The folder the user last saved a log or scrollback to (the next Save
/// panel opens there).
#[derive(Clone, Default)]
pub struct LastLogFolder(pub Option<std::path::PathBuf>);

impl gpui::Global for LastLogFolder {}

/// Moves `from` to `to`, copying when they are on different disks.
fn move_file(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)?;
    std::fs::remove_file(from)
}

/// The images in a clipboard item, as (extension, bytes): image data
/// (a screenshot), or copied image files.
fn clipboard_images(item: &gpui::ClipboardItem) -> Vec<(&'static str, Vec<u8>)> {
    let mut out = Vec::new();
    for e in item.entries() {
        match e {
            gpui::ClipboardEntry::Image(img) => {
                let ext = match img.format {
                    gpui::ImageFormat::Png => Some("png"),
                    gpui::ImageFormat::Jpeg => Some("jpg"),
                    gpui::ImageFormat::Gif => Some("gif"),
                    gpui::ImageFormat::Webp => Some("webp"),
                    _ => None,
                };
                if let Some(ext) = ext {
                    out.push((ext, img.bytes.clone()));
                }
            }
            gpui::ClipboardEntry::ExternalPaths(p) => out.extend(image_files(p.paths())),
            gpui::ClipboardEntry::String(_) => {}
        }
    }
    out
}

/// The image files among `paths`, read, as (extension, bytes). Files too
/// big to paste are left out.
fn image_files(paths: &[std::path::PathBuf]) -> Vec<(&'static str, Vec<u8>)> {
    paths
        .iter()
        .filter_map(|p| {
            let ext = opnterm_core::paste::extension("", p.file_name()?.to_str())?;
            let len = std::fs::metadata(p).ok()?.len();
            if len as usize > opnterm_core::paste::MAX_BYTES {
                return None;
            }
            Some((ext, std::fs::read(p).ok()?))
        })
        .collect()
}
