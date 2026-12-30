// SPDX-License-Identifier: GPL-3.0-or-later
//! Application start-up and the main window's root view.

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use gpui::{
    App, AppContext, AsyncApp, Bounds, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Task,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowOptions, div, prelude::FluentBuilder,
    px, size,
};
use opnterm_connect::{ConnectError, ForwardWatch, Opened};
use opnterm_core::forward::ForwardStatus;
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::main_layout::{CardHas, DRAWER, Drawer, RailItem, ToolKind, tools_for};
use opnterm_core::model::Protocol;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::save_login::TypedLogin;
use opnterm_core::session::{SessionHandle, TermSize};
use opnterm_core::settings_nav::SettingsPage;
use opnterm_state::before_update::{self, Kept, undo_confirm_text};
use opnterm_state::login_unlock::{self, ComputerEvent, LoginAction};
use opnterm_state::networks::{UpNetwork, networks_line};
use opnterm_state::server_route::RouteError;
use opnterm_state::{
    AppData, CheckStatus, ConnectPlan, DB_FILE, ForwardRow, LOCAL_TAB_TITLE, LockDecision,
    SendTarget, SettingsFile, Side, SplitDir, StartScreen, Startup, StatusLine, StatusSource,
    TabId, TabKind, TabStatus, TerminalPrefs, UpdateInfo, UpdatePhase, Workbench, banner_text,
    close_confirm_text, connect_plan, data_dir, ensure_private_dir, forward_mark, forward_row,
    forwards_elsewhere_line, forwards_in_tunnel_line, forwards_line, forwards_to_start,
    lock_allowed, lock_decision, mismatch_replacement, plan_send, send_summary, settings_path,
    should_check, startup, startup_error_text, status_line, to_wire, update_confirm_text,
};
use opnterm_sysevents::SystemEvent;
use opnterm_term::{LogWriter, SessionLog, resolve_shell, spawn_local};
use opnterm_ui::terminal_view::INITIAL_SIZE;
#[cfg(target_os = "macos")]
use opnterm_ui::theme::metrics as m;
use opnterm_ui::{
    AddWorkspaceDialog, AppSettings, CheckForUpdates, CloseTab, ConfirmDialog, Connector,
    ConnectorHandle, DashboardView, FilesEvent, FilesView, FocusHostSearch, ForwardsDialog,
    HandOverDialog, HostKeyChangedDialog, ImportHosts, InstallUpdate, InvitationDialog, KeyboardAt,
    LockVault, ModalLayer, ModalsClosed, NetworkScanner, NewLocalTab, NextTab, Offload,
    OpenDashboard, OpenFilesHere, OpenSettings, PaneContent, PaneView, PreviousTab, PromptDialog,
    PromptRequest, Quit, ScanEvents, ScanHandle, ScanNetwork, ScannerHandle, SettingsView,
    SetupDialog, ShowForwards, ShowNetworks, ShowTunnels, SidebarEvent, SidebarView, SnippetsEvent,
    SnippetsPanel, SplitDown, SplitRight, TerminalEvent, TerminalView, TestDone, Theme, TitleBar,
    ToggleSnippets, UnlockDialog, UpdateCheck, WentBackDialog, apply_appearance, moves_to_page,
    skinned_status_bar,
};
use opnterm_ui::{Rail, RailEvent};
use opnterm_vault::{AutoLock, KdfParams, SleepDetector};

use crate::connect::{
    LogAction, ServerRoute, auto_retry_text, error_text, from_here, log_action, log_dir,
    mismatch_of, target, with_forwards, with_note,
};
use crate::install;
use crate::menus;

mod commands;
mod editor;
mod last_tabs;
mod nmap;
mod run_again;
mod serial;
mod server_tabs;
mod tab_menu;
mod tunnels;
use crate::prompter::GpuiPrompter;
use crate::runtime::Runtime;
use crate::update;
use tunnels::Tunnels;

/// How often the auto-lock timer looks at the last input.
const LOCK_POLL: Duration = Duration::from_secs(5);
const SYNC_TICK: Duration = Duration::from_secs(1);

/// A start-up failure, shown in a small window; closing it quits.
struct StartupError {
    message: String,
}

impl Render for StartupError {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(24.0))
            .bg(theme.bg_sidebar)
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("OpnTerm cannot start"),
            )
            .child(div().child(self.message.clone()))
            .child(div().flex_1())
            .child(
                div().flex().flex_row().child(div().flex_1()).child(
                    opnterm_ui::widgets::button(
                        "quit",
                        "Quit",
                        opnterm_ui::widgets::ButtonKind::Primary,
                        &theme,
                    )
                    .on_click(|_, _, cx| cx.quit()),
                ),
            )
    }
}

/// What the host's terminal does on its own, from its effective settings.
fn behaviour(plan: &ConnectPlan) -> opnterm_ui::TabBehaviour {
    opnterm_ui::TabBehaviour {
        on_drop: plan.settings.on_drop.value,
        on_exit: plan.settings.on_exit.value,
        startup: plan.startup.clone(),
        fill_sudo: plan.sudo_autofill,
        fill_su: plan.settings.su_autofill.value,
        history: plan.settings.command_history.value,
        quick_actions: plan.host.settings.quick_actions.clone(),
    }
}

/// Shows `message` in a window instead of vanishing (a Finder-launched app
/// has no visible stderr); closing the window quits.
fn show_startup_error(message: String, cx: &mut App) {
    eprintln!("OpnTerm: {message}");
    let bounds = Bounds::centered(None, size(px(480.0), px(200.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("OpnTerm".into()),
            ..Default::default()
        }),
        app_id: Some("opnterm".into()),
        ..Default::default()
    };
    if cx
        .open_window(options, |_, cx| cx.new(|_| StartupError { message }))
        .is_err()
    {
        cx.quit();
    }
}

/// Opens the data directory, the settings and the database. An error is
/// the text to show the user.
fn open_data(cx: &mut App) -> Result<AppData, String> {
    let dir = data_dir().ok_or("OpnTerm could not find a folder for its data.")?;
    ensure_private_dir(&dir)
        .map_err(|e| format!("OpnTerm could not create {}: {e}", dir.display()))?;
    let settings = settings_path(&dir);
    // Before anything is opened: another version keeps a copy first.
    let version = env!("CARGO_PKG_VERSION");
    let started = before_update::at_start(&dir, version);
    // The removed network watch's file (best effort).
    let _ = std::fs::remove_file(dir.join("network-watch.json"));
    crate::prompter::init_approvals(&dir);
    cx.set_global(AppSettings::new(
        SettingsFile::load(&settings),
        Some(settings),
    ));
    let note = started.went_back_from.map(|from| {
        // Else it would update again by itself.
        AppSettings::update(cx, |s| s.auto_update = false);
        format!(
            "Went back from {from} to {version}. The data from {from} is kept in {}.",
            dir.join(before_update::ASIDE).display()
        )
    });
    cx.set_global(opnterm_ui::GoingBack {
        to: before_update::going_back_to(&dir, version),
        note: note.or(started.problem),
    });
    cx.set_global(opnterm_ui::UserSkins::load(dir.join("skins")));
    opnterm_ui::load_user_fonts(cx);
    apply_appearance(cx);
    opnterm_ui::Profiles::install(
        opnterm_state::ProfileLibrary::load(&opnterm_state::data_highlight_dir(&dir)),
        cx,
    );
    AppData::open(&dir.join(DB_FILE)).map_err(|e| startup_error_text(&e))
}

/// Where the recent connections are kept: next to the database, on this
/// computer only.
fn recents_path() -> Option<std::path::PathBuf> {
    data_dir().map(|d| d.join(opnterm_core::quick::Recents::FILE))
}

/// The fonts the built-in skins use, built into the app so text looks the
/// same on every Mac (JetBrains Mono for terminals, Inter for the
/// interface, and the Cursed faces). Licenses: `assets/fonts/*-LICENSE.txt`.
const BUNDLED_FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-BoldItalic.ttf"),
    include_bytes!("../assets/fonts/Inter-Regular.otf"),
    include_bytes!("../assets/fonts/Inter-Medium.otf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.otf"),
    include_bytes!("../assets/fonts/Inter-Bold.otf"),
    // Cursed.
    include_bytes!("../assets/fonts/GrenzeGotisch-Regular.ttf"),
    include_bytes!("../assets/fonts/GrenzeGotisch-Bold.ttf"),
    include_bytes!("../assets/fonts/CormorantGaramond-Medium.ttf"),
    include_bytes!("../assets/fonts/CormorantGaramond-SemiBold.ttf"),
    include_bytes!("../assets/fonts/CormorantGaramond-Bold.ttf"),
];

/// Registers [`BUNDLED_FONTS`] with the text system. Without them, a Mac
/// that lacks JetBrains Mono draws the terminal in a proportional fallback
/// font on a fixed-width grid, which spaces letters unevenly.
fn load_bundled_fonts(cx: &mut App) {
    let fonts = BUNDLED_FONTS
        .iter()
        .map(|f| std::borrow::Cow::Borrowed(*f))
        .collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("OpnTerm: could not load the built-in fonts: {e}");
    }
}

pub fn run() {
    gpui_platform::application().run(|cx: &mut App| {
        load_bundled_fonts(cx);
        let runtime = match Runtime::new() {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("OpnTerm: cannot start the async runtime: {e}");
                std::process::exit(1);
            }
        };
        cx.set_global(Offload(runtime.blocking_spawner()));
        cx.set_global(opnterm_ui::AsyncRuntime(runtime.async_spawner()));
        cx.set_global(runtime);
        smoke_test_runtime(cx);
        // The scripts run from this computer (#19).
        opnterm_ui::runs::init(cx);

        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let data = match open_data(cx) {
            Ok(d) => d,
            Err(message) => {
                if !cx.has_global::<Theme>() {
                    apply_appearance(cx);
                }
                show_startup_error(message, cx);
                cx.activate(true);
                return;
            }
        };

        cx.bind_keys(menus::key_bindings());
        cx.set_menus(menus::app_menus());

        if let Err(e) = open_main_window(data, cx) {
            eprintln!("OpnTerm: cannot open the main window: {e}");
            cx.quit();
            return;
        }
        cx.activate(true);
    });
}

/// Round-trips one future through tokio and back to the main thread, so a
/// broken bridge shows up at start-up (debug builds only report it).
fn smoke_test_runtime(cx: &mut App) {
    let task = cx.global::<Runtime>().spawn_bridged(
        cx,
        async { std::thread::current().name().map(str::to_owned) },
        |thread, _cx| {
            if cfg!(debug_assertions) {
                eprintln!("OpnTerm: async runtime ready ({thread:?})");
            }
        },
    );
    task.detach();
}

#[cfg(target_os = "macos")]
fn titlebar_options() -> TitlebarOptions {
    // Transparent title bar: our 40 px title bar is drawn underneath, with the
    // traffic lights inset 12 px and vertically centred (16 px button frame).
    TitlebarOptions {
        title: Some("OpnTerm".into()),
        appears_transparent: true,
        traffic_light_position: Some(gpui::point(
            px(m::TRAFFIC_LIGHT_INSET_X),
            px((m::TITLEBAR_HEIGHT - 16.0) / 2.0),
        )),
    }
}

#[cfg(not(target_os = "macos"))]
fn titlebar_options() -> TitlebarOptions {
    TitlebarOptions {
        title: Some("OpnTerm".into()),
        ..Default::default()
    }
}

fn open_main_window(data: AppData, cx: &mut App) -> Result<(), String> {
    let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(titlebar_options()),
        window_min_size: Some(size(px(720.0), px(420.0))),
        app_id: Some("opnterm".into()),
        ..Default::default()
    };
    let handle = cx
        .open_window(options, |window, cx| {
            let data = cx.new(|_| data);
            let shell = cx.new(|cx| Shell::new(data, window, cx));
            shell.read(cx).focus.clone().focus(window, cx);
            // Closing the window quits: ask first while forwards run.
            let weak = shell.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |s, cx| s.window_closing(cx))
                    .unwrap_or(true)
            });
            shell
        })
        .map_err(|e| e.to_string())?;
    // Once the window exists: the setup or unlock dialog, and the update check.
    handle
        .update(cx, |shell, _, cx| {
            shell.show_startup(cx);
            shell.restore_tabs(cx);
            shell.check_for_updates(cx);
        })
        .map_err(|e| e.to_string())
}

/// Opens `~/OpnTerm Logs/<host>-<time>.log`, written on its own thread.
fn start_log(plan: &ConnectPlan, timestamps: bool) -> Option<LogWriter> {
    SessionLog::create(&log_dir(), &plan.host.name, chrono::Local::now())
        .map(|l| l.with_timestamps(timestamps))
        .and_then(LogWriter::spawn)
        .map_err(|e| eprintln!("OpnTerm: cannot start the session log: {e}"))
        .ok()
}

/// Spawns the user's login shell (`$SHELL -l`, falling back to zsh) in
/// their home directory, off the main thread.
fn spawn_login_shell(size: TermSize) -> Result<SessionHandle, String> {
    let shell = resolve_shell(std::env::var("SHELL").ok().as_deref());
    let home = opnterm_core::home_os().map(PathBuf::from);
    spawn_local(
        &shell,
        opnterm_term::login_args(&shell),
        home.as_deref(),
        size,
    )
    .map_err(|e| e.to_string())
}

/// Saves a host key the user trusted while connecting (see
/// `GpuiPrompter::trusted_key`). Called whether or not signing in worked, so
/// a mistyped password does not mean being asked about the key again.
fn save_trusted_key(
    data: &Entity<AppData>,
    workspace: WorkspaceId,
    keys: impl IntoIterator<Item = KnownHostEntry>,
    cx: &mut App,
) {
    for k in keys {
        let saved = data.update(cx, |d, cx| {
            let r = d.save_known_host(workspace, &k);
            cx.notify();
            r
        });
        if let Err(e) = saved {
            eprintln!("OpnTerm: could not save the host key: {e}");
        }
    }
}

/// What the app says when a login typed by hand could not be saved.
const LOGIN_NOT_SAVED: &str = "Signed in, but the login was not saved";

/// Runs connection tests for the host editor on the tokio runtime.
struct AppConnector {
    prompts: async_channel::Sender<PromptRequest>,
    data: Entity<AppData>,
}

impl Connector for AppConnector {
    fn exec(&self, plan: ConnectPlan, command: String, cx: &mut App, done: opnterm_ui::ExecDone) {
        self.run(plan, command, cx, done);
    }

    fn test(&self, plan: ConnectPlan, cx: &mut App, done: TestDone) {
        let prompter = Arc::new(
            GpuiPrompter::new(
                self.prompts.clone(),
                plan.host.name.clone(),
                plan.username_hint.clone(),
            )
            .without_saving(),
        );
        let target = target(
            &plan,
            None,
            opnterm_ui::networks::dialer(self.data.read(cx), &plan),
        );
        let data = self.data.clone();
        let workspace = plan.host.workspace;
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let r = opnterm_connect::test_connection(&target, prompter.clone()).await;
                    // A key trusted during the test is kept, even if signing
                    // in failed, so the next connect does not ask again.
                    let key = prompter.take_trusted_keys();
                    (r.map_err(|e| error_text(&e)), key)
                },
                move |(result, key), cx| {
                    save_trusted_key(&data, workspace, key, cx);
                    done(result, cx)
                },
            )
            .detach();
    }
}

impl AppConnector {
    fn run(&self, plan: ConnectPlan, command: String, cx: &mut App, done: opnterm_ui::ExecDone) {
        let prompter = Arc::new(
            GpuiPrompter::new(
                self.prompts.clone(),
                plan.host.name.clone(),
                plan.username_hint.clone(),
            )
            .without_saving(),
        );
        let target = target(
            &plan,
            None,
            opnterm_ui::networks::dialer(self.data.read(cx), &plan),
        );
        let data = self.data.clone();
        let workspace = plan.host.workspace;
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let r = async {
                        let (client, _) = opnterm_connect::open_client(&target, prompter.clone())
                            .await
                            .map_err(|e| error_text(&e))?;
                        let out =
                            tokio::time::timeout(INSTALL_WAIT, client.exec_output(&command)).await;
                        client.close().await;
                        match out {
                            Ok(Ok(o)) => Ok((o.status, o.stdout, o.stderr)),
                            Ok(Err(e)) => Err(e.to_string()),
                            Err(_) => Err("the host did not answer in time".to_string()),
                        }
                    }
                    .await;
                    (r, prompter.take_trusted_keys())
                },
                move |(result, key), cx| {
                    save_trusted_key(&data, workspace, key, cx);
                    done(result, cx)
                },
            )
            .detach();
    }
}

/// How long a command run for the Credentials page may take once signed in.
const INSTALL_WAIT: Duration = Duration::from_secs(30);

/// Runs network scans on the tokio runtime and hands their events to the
/// Discovery tab on the main thread.
struct AppScanner;

impl AppScanner {
    /// Runs `job` (which reports to the channel) and forwards what it
    /// sends to `on_event` on the main thread.
    fn run<F>(
        cx: &mut App,
        job: impl FnOnce(tokio::sync::mpsc::Sender<opnterm_scan::ScanEvent>) -> F,
        mut on_event: ScanEvents,
    ) -> ScanHandle
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let (fwd, events) = async_channel::unbounded();
        let rt = cx.global::<Runtime>();
        let job = rt.spawn(job(tx));
        // tokio channel -> main thread. Both loops end once the scan task
        // ends (finished or aborted), which closes the channels.
        rt.spawn(async move {
            while let Some(ev) = rx.recv().await {
                if fwd.send(ev).await.is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Ok(ev) = events.recv().await {
                cx.update(|cx| on_event(ev, cx));
            }
        })
        .detach();
        let abort = job.abort_handle();
        ScanHandle::new(move || abort.abort())
    }
}

impl NetworkScanner for AppScanner {
    fn start(
        &self,
        targets: Vec<Ipv4Addr>,
        opts: opnterm_scan::ScanOptions,
        cx: &mut App,
        on_event: ScanEvents,
    ) -> ScanHandle {
        Self::run(cx, |tx| opnterm_scan::scan(targets, opts, tx), on_event)
    }

    fn ask_snmp(
        &self,
        devices: Vec<opnterm_scan::Device>,
        community: opnterm_scan::Community,
        cx: &mut App,
        on_event: ScanEvents,
    ) -> ScanHandle {
        Self::run(
            cx,
            |tx| opnterm_scan::ask_snmp(devices, community, tx),
            on_event,
        )
    }
}

/// The host a Files tab is signed in to.
#[derive(Clone, Copy)]
struct FilesTab {
    workspace: WorkspaceId,
    host: HostId,
}

/// A host tool tab that runs commands over SSH: tmux sessions or
/// Services (#107). They connect the same way.
#[derive(Clone)]
enum ToolView {
    Tmux(Entity<opnterm_ui::TmuxView>),
    Services(Entity<opnterm_ui::services_view::ServicesView>),
    Docker(Entity<opnterm_ui::docker_view::DockerView>),
}

impl ToolView {
    fn connected(&self, remote: Rc<dyn opnterm_ui::RemoteTmux>, cx: &mut App) {
        match self {
            ToolView::Tmux(v) => v.update(cx, |v, cx| v.connected(remote, cx)),
            ToolView::Services(v) => v.update(cx, |v, cx| v.connected(remote, cx)),
            ToolView::Docker(v) => v.update(cx, |v, cx| v.connected(remote, cx)),
        }
    }

    fn failed(&self, text: String, cx: &mut App) {
        match self {
            ToolView::Tmux(v) => v.update(cx, |v, cx| v.failed(text, cx)),
            ToolView::Services(v) => v.update(cx, |v, cx| v.failed(text, cx)),
            ToolView::Docker(v) => v.update(cx, |v, cx| v.failed(text, cx)),
        }
    }
}

/// One tab's part of "Send and save output" (#17).
/// `{file}` for saved command output (#21).
const OUTPUT_FILE: &str = "output.txt";

struct CaptureJob {
    batch: u64,
    folder: std::path::PathBuf,
    pattern: String,
    vars: opnterm_core::output_name::NameVars,
    /// A backup destination (#21) instead of the folder.
    destination: Option<opnterm_core::destinations::Destination>,
    /// The run history entry (#108) and this tab's host in it.
    run: Option<(uuid::Uuid, usize)>,
}

/// One "Send and save output": what is left and what came of it.
#[derive(Default)]
struct CaptureBatch {
    left: usize,
    /// The folder, or the destination's name.
    place: String,
    saved: Vec<String>,
    /// Not saved again: the same as the newest copy (#21).
    unchanged: usize,
    /// Ended without the prompt coming back (saved anyway).
    no_prompt: usize,
    failed: Vec<String>,
}

/// The toast when a "Send and save output" is done.
fn save_output_summary(b: &CaptureBatch) -> String {
    let mut note = match b.saved.as_slice() {
        [] => String::new(),
        [one] => format!("Saved {one}."),
        many => format!("Saved {} files in {}.", many.len(), b.place),
    };
    match b.unchanged {
        0 => {}
        1 => note.push_str(" 1 unchanged, not saved again."),
        n => note.push_str(&format!(" {n} unchanged, not saved again.")),
    }
    if b.no_prompt > 0 {
        note.push_str(&format!(
            " {} did not show the prompt again, so may be cut short.",
            b.no_prompt
        ));
    }
    if !b.failed.is_empty() {
        note.push_str(&format!(" Could not save: {}.", b.failed.join("; ")));
    }
    note.trim().to_string()
}

/// The host a tab connects to.
#[derive(Clone)]
struct HostTab {
    workspace: WorkspaceId,
    host: HostId,
    /// Status bar text ("SSH · password"), set when connecting. Kept as
    /// text so no credential stays around after the vault locks.
    connection: Option<String>,
    /// The tmux session this tab attaches to ("Start in tmux"), chosen at
    /// the first connect and kept for reconnects.
    tmux: Option<String>,
    /// A command it runs instead of the login shell: a container's shell
    /// from the Docker tool (#106). Not with tmux.
    run: Option<String>,
    /// A bare login shell (a scan's tab): no tmux and no startup snippet,
    /// whatever the host's settings say.
    plain: bool,
    /// The session on the server this tab is attached to (server
    /// sessions), attached to again on reconnect. Closing the tab leaves
    /// it running there.
    server: Option<uuid::Uuid>,
    /// Where the host stats run for a tab on the server (#115).
    server_exec: Option<(
        std::sync::Arc<opnterm_sync::ServerClient<opnterm_sync::HttpTransport>>,
        opnterm_sync::SharedSession,
    )>,
    /// The approved requests this tab was opened with (#110): handed to
    /// the server when it starts the session, and reported done once the
    /// tab connects.
    approval: Vec<uuid::Uuid>,
}

/// How [`Shell::open_host_now`] opens a host's tab; see [`HostTab`].
#[derive(Default)]
struct Opening {
    tmux: Option<String>,
    server: Option<uuid::Uuid>,
    /// The command it runs instead of the login shell, and its title.
    run: Option<(String, String)>,
    plain: bool,
    approval: Vec<uuid::Uuid>,
    /// The picker of a new pane it takes the place of (#133).
    into: Option<TabId>,
    /// The name and color of the closed tab it opens again.
    look: Option<opnterm_state::Tab>,
}

/// The port forwards running on a terminal tab's connection.
struct ForwardRun {
    host: HostId,
    statuses: Vec<ForwardStatus>,
    /// Follows the forwards; ends when they stop.
    _watch: Task<()>,
    /// Its run history entry (#108), until it stops.
    entry: Option<opnterm_core::run_history::RunEntry>,
}

/// Why a tab's forwards count as failed when they stop: every one failed.
fn forwards_failed(statuses: &[ForwardStatus]) -> Option<String> {
    let mut why = None;
    for s in statuses {
        match &s.state {
            opnterm_core::forward::ForwardState::Failed(w) => why = why.or(Some(w.clone())),
            _ => return None,
        }
    }
    why
}

/// How often the gauge and heartbeat status bars redraw.
const GAUGE_REFRESH: Duration = Duration::from_millis(250);

/// The main window's root view: title bar, icon rail, host drawer, tab
/// row, panes, status bar, modals.
struct Shell {
    workbench: Entity<Workbench>,
    data: Entity<AppData>,
    /// The host list, drawn in the drawer.
    sidebar: Entity<SidebarView>,
    rail: Entity<Rail>,
    /// The host drawer: over the panes while open.
    drawer: Drawer,
    /// The unlock dialog while it is open, and its workspace: asking again
    /// for the same workspace does not open a second one.
    unlocking: Option<(WorkspaceId, WeakEntity<UnlockDialog>)>,
    modals: Entity<ModalLayer>,
    prompts: async_channel::Sender<PromptRequest>,
    host_tabs: HashMap<TabId, HostTab>,
    /// Quick actions waiting for their new tab to connect.
    pending_quick: HashMap<TabId, String>,
    /// Scans waiting for their new tab to connect.
    pending_nmap: HashMap<TabId, String>,
    /// "Send and save output" (#17): running captures by tag, and their
    /// batches.
    capture_jobs: HashMap<u64, CaptureJob>,
    capture_batches: HashMap<u64, CaptureBatch>,
    next_capture: u64,
    /// Snippet runs waiting for their tabs' output (#108).
    snippet_runs: HashMap<uuid::Uuid, opnterm_core::run_history::RunEntry>,
    /// Hosts opened with quick connect (not saved), by id: their tabs plan
    /// their connections from here.
    quick_hosts: HashMap<HostId, opnterm_core::model::Host>,
    /// The tabs to bring back at the next start, and those still waiting
    /// from the last one (#147).
    last_tabs: last_tabs::LastTabs,
    /// Terminals closed, the latest last, to open again.
    closed_tabs: Vec<tab_menu::ClosedTab>,
    /// Recent quick-connect targets (this computer only).
    recents: opnterm_core::quick::Recents,
    /// Quick-connect tabs that were already offered "Save as host".
    save_offered: std::collections::HashSet<TabId>,
    /// The quick-connect tab whose "Save as host" offer is showing.
    save_offer: Option<TabId>,
    files_tabs: HashMap<TabId, FilesTab>,
    /// Editor tabs (#157), by tab.
    editor_tabs: HashMap<TabId, FilesTab>,
    /// tmux session browser tabs (same shape as Files tabs).
    tmux_tabs: HashMap<TabId, FilesTab>,
    /// Services tabs (#107), by tab.
    services_tabs: HashMap<TabId, FilesTab>,
    /// Docker tabs (#106), by tab.
    docker_tabs: HashMap<TabId, FilesTab>,
    _prompt_loop: gpui::Task<()>,
    _subs: Vec<Subscription>,
    focus: FocusHandle,
    _observe: Subscription,
    /// Terminal views (and start-up errors) by tab.
    content: Rc<PaneContent>,
    /// Local tabs whose shell is being spawned.
    starting: HashSet<TabId>,
    /// Host tabs whose current connection attempt is an automatic
    /// reconnect (it asks nothing; a failure goes back to the tab).
    auto_attempts: HashSet<TabId>,
    subscriptions: HashMap<TabId, Subscription>,
    /// The tab whose terminal was last given keyboard focus.
    focused_tab: Option<TabId>,
    /// The keyboard goes back to the active tab's page when next drawn:
    /// what had it went away (the host drawer).
    refocus: bool,
    prefs: TerminalPrefs,
    auto_lock: AutoLock,
    /// Since when a lock waits for server work to finish (see `lock`).
    lock_pending: Option<Instant>,
    /// Whether the screen is locked, for "Unlock with my computer login".
    login_tracker: opnterm_state::login_unlock::LoginTracker,
    _lock_timer: Task<()>,
    /// Starts sync rounds when they are due (about every second).
    _sync_timer: Task<()>,
    /// Sleep and screen-lock notifications from the system (none when the
    /// system offers none; the lock timer still notices a sleep on wake).
    _system_events: Option<opnterm_sysevents::Watcher>,
    _system_event_loop: Task<()>,
    /// A newer release, shown as a banner.
    update: Option<UpdateInfo>,
    /// How far "Update now" has got.
    update_phase: UpdatePhase,
    /// How this copy of OpnTerm was installed (found by the update check),
    /// or why it cannot update itself.
    install_target: Option<Result<install::Target, String>>,
    /// An update downloaded and verified in the background, waiting for
    /// "Restart now" / "Install now" (or, on macOS, for OpnTerm to quit).
    prepared: Option<install::Prepared>,
    /// The banner was closed ("later"); Settings still shows the update.
    banner_closed: bool,
    /// Installs a prepared macOS update when OpnTerm quits.
    _install_on_quit: Subscription,
    /// The first-run setup dialog while it is open; locking waits for it.
    setup: Option<WeakEntity<SetupDialog>>,
    /// The Add workspace dialog while it is open; locking waits while it
    /// shows a recovery key or recovery codes.
    add_workspace: Option<WeakEntity<AddWorkspaceDialog>>,
    /// The Commands panel.
    commands: commands::Commands,
    snippets: Entity<SnippetsPanel>,
    /// Redraws the gauge or heartbeat status bar 4 times a second.
    _gauges: Task<()>,
    /// Port forwards by the tab whose connection runs them.
    forward_runs: HashMap<TabId, ForwardRun>,
    /// Tabs to a host whose forwards run in another tab: that tab.
    forwards_elsewhere: HashMap<TabId, TabId>,
    /// The open forwards list and the tab it shows.
    forwards_dialog: Option<(TabId, WeakEntity<ForwardsDialog>)>,
    /// Hosts' forwards running without a terminal tab.
    tunnels: Tunnels,
    /// The status bar's item for the WireGuard networks that are up.
    networks_line: Option<String>,
    /// Host and Files tabs that are connected (closing one logs
    /// "disconnected" for the Dashboard).
    connected_tabs: HashSet<TabId>,
    /// Snippets to type into terminal tabs once they connect (Run again,
    /// #108).
    type_later: HashMap<TabId, run_again::TypeLater>,
    /// The unlock animation while it plays (above everything).
    unlock_overlay: Option<Entity<opnterm_ui::UnlockOverlay>>,
    /// A short note at the bottom of the window ("… keeps running on the
    /// server: it runs tmux. End it").
    toast: Entity<opnterm_ui::server_close::Toast>,
    /// Serial consoles and the watch for console cables.
    serial: serial::Serial,
    /// The approvals' revision last shown (#110): the Server button's count.
    approvals_rev: u64,
    /// Closing tabs that run on the server (#116).
    server_tabs: server_tabs::ServerTabs,
}

impl Shell {
    fn new(data: Entity<AppData>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Settings > General > "On start, open".
        let start = AppSettings::get(cx).start_screen;
        let workbench = cx.new(|_| {
            let mut w = Workbench::new();
            match start {
                // "Where I left off" waits for an unlocked workspace.
                StartScreen::Dashboard | StartScreen::LastTabs => {
                    w.open_dashboard();
                }
                StartScreen::LocalShell => {
                    w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
                }
                StartScreen::Nothing => {}
            }
            w
        });
        let dashboard = cx.new(|cx| DashboardView::new(data.clone(), workbench.clone(), cx));
        let observe = cx.observe(&workbench, |this: &mut Shell, wb, cx| {
            // With fewer than two live terminals left in the group, sharing
            // turns off (and the reminder strip goes).
            wb.update(cx, |w, cx| {
                if w.end_sharing_if_alone() {
                    cx.notify();
                }
            });
            this.sync_terminals(cx);
            this.confirm_close(cx);
            this.save_tabs_soon(cx);
            this.commands_split(cx);
            cx.notify();
        });
        let modals = cx.new(|_| ModalLayer::new());
        let sidebar =
            cx.new(|cx| SidebarView::new(data.clone(), modals.clone(), workbench.clone(), cx));
        let rail = cx.new(|_| Rail::new());
        let (prompts, prompt_rx) = async_channel::unbounded::<PromptRequest>();
        cx.set_global(ScannerHandle(Rc::new(AppScanner)));
        cx.set_global(ConnectorHandle(Rc::new(AppConnector {
            prompts: prompts.clone(),
            data: data.clone(),
        })));
        // Connection prompts arrive from tokio and are shown as dialogs.
        let prompt_loop = cx.spawn(async move |this, cx| {
            while let Ok(req) = prompt_rx.recv().await {
                let shown = this.update(cx, |shell: &mut Shell, cx| {
                    let req = match req {
                        PromptRequest::SaveLogin(login) => {
                            shell.save_typed_login(&login, cx);
                            return;
                        }
                        r => r,
                    };
                    let offer = match &req {
                        PromptRequest::Credentials { save_on, .. } => {
                            save_on.and_then(|h| shell.data.read(cx).offer_to_save_login(h))
                        }
                        _ => None,
                    };
                    let view = cx.new(|cx| PromptDialog::new(req, offer, cx));
                    shell.modals.update(cx, |m, cx| m.show(view, cx));
                });
                if shown.is_err() {
                    break;
                }
            }
        });
        let snippets = cx.new(|cx| SnippetsPanel::new(data.clone(), modals.clone(), cx));
        // Any key skips the unlock animation and goes no further: this runs
        // before key bindings, so no shortcut acts under the overlay. With
        // no overlay it does nothing.
        let skip_shell = cx.entity().downgrade();
        let skip_on_key = cx.intercept_keystrokes(move |_, _, cx| {
            let Some(shell) = skip_shell.upgrade() else {
                return;
            };
            let Some(overlay) = shell.read(cx).unlock_overlay.clone() else {
                return;
            };
            shell.update(cx, |s, cx| {
                s.unlock_overlay = None;
                cx.notify();
            });
            overlay.update(cx, |o, cx| o.skip(cx));
            cx.stop_propagation();
        });
        let subs = vec![
            cx.subscribe(&snippets, |this: &mut Shell, _, ev: &SnippetsEvent, cx| {
                this.snippets_event(ev, cx)
            }),
            cx.subscribe(&sidebar, |this: &mut Shell, _, ev: &SidebarEvent, cx| {
                this.sidebar_event(ev, cx)
            }),
            // The title bar draws the host list's workspace picker.
            cx.observe(&sidebar, |_, _, cx| cx.notify()),
            cx.subscribe(&rail, |this: &mut Shell, _, ev: &RailEvent, cx| {
                let RailEvent::Picked(item) = *ev;
                this.rail_picked(item, cx)
            }),
            // The Dashboard's rows open terminals and Files tabs.
            cx.subscribe(&dashboard, |this: &mut Shell, _, ev: &SidebarEvent, cx| {
                this.sidebar_event(ev, cx)
            }),
            // The locked Dashboard's "Use Touch ID".
            cx.subscribe(
                &dashboard,
                |this: &mut Shell, _, ev: &opnterm_ui::DashboardEvent, cx| {
                    let opnterm_ui::DashboardEvent::UseTouchId(ws) = *ev;
                    this.use_touch_id(ws, cx)
                },
            ),
            cx.subscribe(&modals, |this: &mut Shell, _, _: &ModalsClosed, cx| {
                // Give the keyboard back to the active terminal.
                this.focused_tab = None;
                cx.notify();
            }),
            // What had the keyboard is gone (a closed panel's search field):
            // it goes back to the active tab.
            cx.on_focus_lost(_window, |this: &mut Shell, _, cx| {
                this.focused_tab = None;
                cx.notify();
            }),
            // Settings changed: terminals and the auto-lock follow.
            cx.observe_global::<AppSettings>(|this: &mut Shell, cx| this.settings_changed(cx)),
            // "Match macOS" follows the system appearance.
            cx.observe_window_appearance(_window, |_, _, cx| apply_appearance(cx)),
            // Minimized or hidden: Metrics pages stop polling until shown.
            cx.observe_window_visibility(_window, |this: &mut Shell, v, _, cx| {
                let views: Vec<_> = this.content.metrics.values().cloned().collect();
                for view in views {
                    view.update(cx, |m, cx| m.set_window_visible(v.is_visible(), cx));
                }
            }),
            // An unlock starts tunnels and wakes waiting ones, and resumes
            // the session of a server workspace.
            cx.observe(&data, |this: &mut Shell, data, cx| {
                opnterm_ui::resume_sessions(&data, cx);
                this.data_changed(cx);
                this.restore_tabs(cx);
                cx.notify();
            }),
            skip_on_key,
        ];
        let tunnels = Tunnels::new(cx);
        opnterm_ui::collector_runner::CollectorRunner::set_approvals(
            crate::prompter::approvals(),
            cx,
        );
        opnterm_ui::collector_runner::CollectorRunner::set_limits(
            AppSettings::get(cx).dashboard.limits,
            cx,
        );
        let settings = AppSettings::get(cx);
        // Locks the vaults once the auto-lock delay passes without input,
        // and right after a sleep (if Settings say so) in case the system's
        // own sleep notification did not arrive.
        let lock_timer = cx.spawn(async move |this, cx| {
            let mut sleep = SleepDetector::new(Instant::now(), SystemTime::now());
            loop {
                cx.background_executor().timer(LOCK_POLL).await;
                let slept = sleep.observe(Instant::now(), SystemTime::now());
                let alive = this.update(cx, |shell: &mut Shell, cx| {
                    let settings = AppSettings::get(cx);
                    let woke = slept && (settings.lock_on_sleep || settings.login_unlock);
                    if woke {
                        shell.lock(true, cx);
                        // Back from sleep: "Unlock with my computer login"
                        // opens it again (unless the lock screen is up).
                        shell.computer_event(ComputerEvent::Woke, cx);
                    } else if shell.lock_pending.is_some()
                        || shell.auto_lock.should_lock(Instant::now())
                    {
                        shell.lock(false, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        // Syncs the signed-in accounts: on unlock, ~2 s after a change,
        // every 60 s (the driver decides; this only asks it).
        let sync_timer = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SYNC_TICK).await;
                let alive = this.update(cx, |shell: &mut Shell, cx| {
                    opnterm_ui::sync_runner::sync_tick(&shell.data.clone(), cx);
                    // Run history of server accounts (#108).
                    opnterm_ui::run_books::tick(&shell.data.clone(), cx);
                    // Server notices as system notifications (#111).
                    opnterm_ui::server_notices::tick(&shell.data.clone(), cx);
                    let fresh = opnterm_ui::server_notices::take_fresh(cx);
                    if AppSettings::get(cx).server_notices {
                        crate::notifications::show_texts(fresh);
                    }
                    // Approvals (#110): rules, requests, held actions.
                    opnterm_ui::approvals::tick(&shell.data.clone(), cx);
                    let rev = opnterm_ui::approvals::rev(cx);
                    if shell.approvals_rev != rev {
                        shell.approvals_rev = rev;
                        shell.workbench.update(cx, |_, cx| cx.notify());
                    }
                    let fresh = opnterm_ui::approvals::take_fresh(cx);
                    if AppSettings::get(cx).server_notices {
                        crate::notifications::show_texts(fresh);
                    }
                    // Dashboard checks: start what is due, follow (un)locks.
                    opnterm_ui::collector_runner::collector_tick(&shell.data.clone(), cx);
                    shell.refresh_networks_line(cx);
                    shell.ask_hand_over(cx);
                    for r in opnterm_ui::sync_runner::SyncRunner::take_removed(cx) {
                        let notice = opnterm_state::shared::removed_text(&r);
                        shell.workspace_removed(&r.hosts, Some(notice), cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        // Locks the vaults when the computer goes to sleep or its screen
        // locks (Settings > Security, on by default).
        let (event_tx, event_rx) = async_channel::bounded(8);
        let system_events = opnterm_sysevents::watch(event_tx);
        let system_event_loop = cx.spawn(async move |this, cx| {
            while let Ok(event) = event_rx.recv().await {
                let alive = this.update(cx, |shell: &mut Shell, cx| {
                    shell.computer_event(
                        match event {
                            SystemEvent::WillSleep => ComputerEvent::WillSleep,
                            SystemEvent::ScreenLocked => ComputerEvent::ScreenLocked,
                            SystemEvent::ScreenUnlocked => ComputerEvent::ScreenUnlocked,
                            SystemEvent::Woke => ComputerEvent::Woke,
                        },
                        cx,
                    );
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut shell = Shell {
            workbench,
            data,
            sidebar,
            rail,
            drawer: {
                let s = AppSettings::get(cx);
                Drawer {
                    open: s.hosts_pinned && !s.sidebar_collapsed,
                    pinned: s.hosts_pinned,
                }
            },
            unlocking: None,
            modals,
            prompts,
            host_tabs: HashMap::new(),
            pending_quick: HashMap::new(),
            pending_nmap: HashMap::new(),
            capture_jobs: HashMap::new(),
            capture_batches: HashMap::new(),
            next_capture: 0,
            snippet_runs: HashMap::new(),
            quick_hosts: HashMap::new(),
            closed_tabs: Vec::new(),
            last_tabs: last_tabs::LastTabs::at_start(start),
            recents: recents_path()
                .map(|p| opnterm_core::quick::Recents::load(&p))
                .unwrap_or_default(),
            save_offered: std::collections::HashSet::new(),
            save_offer: None,
            files_tabs: HashMap::new(),
            editor_tabs: HashMap::new(),
            tmux_tabs: HashMap::new(),
            services_tabs: HashMap::new(),
            docker_tabs: HashMap::new(),
            _prompt_loop: prompt_loop,
            _subs: subs,
            focus: cx.focus_handle(),
            _observe: observe,
            content: Rc::new(PaneContent {
                dashboard: Some(dashboard),
                on_tool: Some({
                    let this = cx.weak_entity();
                    Rc::new(move |tab, tool, cx: &mut App| {
                        let _ = this.update(cx, |shell, cx| shell.pick_tool(tab, tool, cx));
                    })
                }),
                on_host_drop: Some({
                    let this = cx.weak_entity();
                    Rc::new(move |ws, host, pane, at, cx: &mut App| {
                        let _ = this.update(cx, |shell, cx| {
                            shell.host_dropped(ws, host, pane, at, cx);
                        });
                    })
                }),
                ..PaneContent::default()
            }),
            starting: HashSet::new(),
            auto_attempts: HashSet::new(),
            subscriptions: HashMap::new(),
            focused_tab: None,
            refocus: false,
            prefs: settings.terminal_prefs(),
            auto_lock: AutoLock::new(settings.auto_lock()),
            lock_pending: None,
            login_tracker: Default::default(),
            _lock_timer: lock_timer,
            _sync_timer: sync_timer,
            _system_events: system_events,
            _system_event_loop: system_event_loop,
            update: None,
            update_phase: UpdatePhase::Available,
            install_target: None,
            prepared: None,
            banner_closed: false,
            _install_on_quit: cx.on_app_quit(|shell: &mut Shell, cx| {
                shell.save_tabs(cx);
                opnterm_ui::cmd_history::flush(&shell.data, true, cx);
                if let Some(p) = shell.prepared.take().filter(|p| p.applies_on_quit())
                    && let Err(e) = install::apply(p, false)
                {
                    update::log_failure(&e);
                }
                async {}
            }),
            setup: None,
            add_workspace: None,
            commands: commands::Commands::default(),
            forward_runs: HashMap::new(),
            forwards_elsewhere: HashMap::new(),
            forwards_dialog: None,
            tunnels,
            networks_line: None,
            connected_tabs: HashSet::new(),
            type_later: HashMap::new(),
            unlock_overlay: None,
            approvals_rev: 0,
            toast: {
                let t = cx.new(|_| opnterm_ui::server_close::Toast::default());
                cx.set_global(opnterm_ui::server_close::ToastSlot(t.clone()));
                t
            },
            server_tabs: Default::default(),
            serial: Default::default(),
            snippets,
            _gauges: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(GAUGE_REFRESH).await;
                    // Every status bar style shows the tab's traffic, and
                    // the active tab's host figures.
                    let alive = this.update(cx, |shell, cx| {
                        shell.poll_host_stats(cx);
                        cx.notify()
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            }),
        };
        shell.sync_terminals(cx);
        shell.watch_serial(cx);
        shell
    }

    /// First run: set up the vault. Otherwise: ask for the master password.
    fn show_startup(&mut self, cx: &mut Context<Self>) {
        match startup(self.data.read(cx).workspaces()) {
            Startup::FirstRun => {
                let name = Theme::get(cx)
                    .strings
                    .get("local_workspace", false)
                    .to_string();
                let data = self.data.clone();
                let view = cx.new(|cx| SetupDialog::new(data, name, KdfParams::default(), cx));
                cx.subscribe(
                    &view,
                    |this: &mut Shell, _, _: &opnterm_ui::ConnectInstead, cx| {
                        this.show_add_workspace(true, cx)
                    },
                )
                .detach();
                cx.subscribe(
                    &view,
                    |this: &mut Shell, _, _: &opnterm_ui::RestoreInstead, cx| this.show_restore(cx),
                )
                .detach();
                self.setup = Some(view.downgrade());
                self.modals.update(cx, |m, cx| m.show(view, cx));
            }
            Startup::Unlock(ws) => self.unlock_at_start(ws, cx),
            // Several workspaces: the Dashboard lists them, and the user
            // picks the one to unlock there (or in the sidebar).
            Startup::Choose => {
                // Only "On start, open: Dashboard" brings it up (#130);
                // otherwise the sidebar unlocks the workspaces.
                if opnterm_state::start_opens_dashboard(AppSettings::get(cx).start_screen) {
                    self.update(cx, |w| {
                        w.open_dashboard();
                    });
                }
                // "Unlock with my computer login" opens what it can; the
                // rest wait for the user.
                if AppSettings::get(cx).login_unlock {
                    self.login_unlock(cx);
                }
            }
        }
    }

    /// The system reported `event`: lock or unlock as
    /// `opnterm_state::login_unlock` decides.
    fn computer_event(&mut self, event: ComputerEvent, cx: &mut Context<Self>) {
        let s = AppSettings::get(cx);
        let login = s.login_unlock && opnterm_vault::login_unlock::supported();
        match self.login_tracker.on_event(event, login, s.lock_on_sleep) {
            // Sleep or screen lock: never waits.
            LoginAction::Lock => self.lock(true, cx),
            LoginAction::Unlock => self.login_unlock(cx),
            LoginAction::Nothing => {}
        }
    }

    /// Opens every workspace (local, or a server account's) that keeps a
    /// computer-login item, with no dialog. A failure leaves it locked: the
    /// password still works.
    fn login_unlock(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let skip = AppSettings::get(cx).login_unlock_skip;
        for ws in data.read(cx).login_unlock_workspaces(&skip) {
            if !data.read(cx).is_unlocked(ws) && opnterm_vault::login_unlock::has(ws.0) {
                opnterm_ui::login_unlock::try_unlock(&data, ws, cx, |_, _| {});
            }
        }
    }

    /// The single workspace at start: unlock it from the keychain if the
    /// setting is on; if that fails, ask for the password and say why.
    fn unlock_at_start(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let s = AppSettings::get(cx);
        let key = self.data.read(cx).login_unlock_key(ws);
        let on = s.login_unlock
            && opnterm_vault::login_unlock::supported()
            && self
                .data
                .read(cx)
                .login_unlock_workspaces(&s.login_unlock_skip)
                .contains(&key);
        let has = on && opnterm_vault::login_unlock::has(key.0);
        if !login_unlock::unlock_at_start(on, has) {
            return self.show_unlock_with(ws, login_unlock::start_note(on, true, false), cx);
        }
        let data = self.data.clone();
        let this = cx.weak_entity();
        opnterm_ui::login_unlock::try_unlock(&data, key, cx, move |cx, ok| {
            if !ok {
                let refused = opnterm_vault::login_unlock::was_refused(key.0);
                let note = login_unlock::start_note(true, true, refused);
                let _ = this.update(cx, |shell, cx| shell.show_unlock_with(ws, note, cx));
            }
        });
    }

    fn show_unlock(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        self.show_unlock_with(ws, None, cx)
    }

    /// [`Self::show_unlock`], with `note` above the password field.
    fn show_unlock_with(&mut self, ws: WorkspaceId, note: Option<&str>, cx: &mut Context<Self>) {
        if self.data.read(cx).is_unlocked(ws) {
            return;
        }
        // Already asking for this workspace (the switcher and the host
        // list can both ask): one dialog.
        if self
            .unlocking
            .as_ref()
            .is_some_and(|(w, d)| *w == ws && d.upgrade().is_some())
        {
            return;
        }
        let data = self.data.clone();
        let modals = self.modals.clone();
        let note = note.map(str::to_string);
        let view = cx.new(|cx| {
            let d = UnlockDialog::new(data, ws, cx).with_modals(modals);
            match &note {
                Some(n) => d.with_note(n),
                None => d,
            }
        });
        self.unlocking = Some((ws, view.downgrade()));
        // Unlocked (not cancelled): the unlock animation plays over the
        // Dashboard, which is already there; the vault work is done.
        opnterm_ui::unlock_anim::prefetch_reduce_motion();
        cx.subscribe(
            &view,
            move |this: &mut Shell, _, _: &opnterm_ui::Dismissed, cx| {
                if this.data.read(cx).is_unlocked(ws) {
                    this.play_unlock_animation(cx);
                }
                // An attempt may have forgotten the Touch ID item.
                if let Some(d) = this.content.dashboard.clone() {
                    d.update(cx, |d, cx| d.refresh_touch_id(true, cx));
                }
            },
        )
        .detach();
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// "Use Touch ID" on the locked Dashboard: the unlock dialog opens and
    /// asks for the fingerprint at once; the password stays its fallback.
    fn use_touch_id(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        self.show_unlock(ws, cx);
        let dialog = self
            .unlocking
            .as_ref()
            .filter(|(w, _)| *w == ws)
            .and_then(|(_, d)| d.upgrade());
        if let Some(d) = dialog {
            d.update(cx, |d, cx| d.unlock_with_touch_id(cx));
        }
    }

    fn play_unlock_animation(&mut self, cx: &mut Context<Self>) {
        let Some(view) = opnterm_ui::UnlockOverlay::start(cx) else {
            return;
        };
        cx.subscribe(
            &view,
            |this: &mut Shell, _, _: &opnterm_ui::UnlockOverlayDone, cx| {
                this.unlock_overlay = None;
                cx.notify();
            },
        )
        .detach();
        self.unlock_overlay = Some(view);
        cx.notify();
    }

    /// Restore from a backup (menu, Settings, or first run). Whenever the
    /// restore ends, or the new master password step before it is
    /// cancelled, with still no workspace, the first-run setup comes back.
    fn show_restore(&mut self, cx: &mut Context<Self>) {
        let shell = cx.entity().downgrade();
        let on_close = move |cx: &mut App| {
            let _ = shell.update(cx, |this: &mut Shell, cx| {
                if this.data.read(cx).needs_setup() && !this.modals.read(cx).is_open() {
                    this.show_startup(cx);
                }
            });
        };
        let Some(view) = opnterm_ui::open_restore(&self.data, &self.modals, on_close, cx) else {
            return;
        };
        cx.subscribe(&view, |_: &mut Shell, _, _: &opnterm_ui::Dismissed, cx| {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this: &mut Shell, cx| {
                    if this.data.read(cx).needs_setup() && !this.modals.read(cx).is_open() {
                        this.show_startup(cx);
                    }
                });
            })
            .detach();
        })
        .detach();
        self.setup = Some(view.downgrade());
    }

    /// Add workspace: local, or a server account (mockup 4).
    /// `connect`: start at the server address. Closing it while there is
    /// still no workspace (first run) goes back to the first-run setup.
    fn show_add_workspace(&mut self, connect: bool, cx: &mut Context<Self>) {
        if self
            .add_workspace
            .as_ref()
            .is_some_and(|d| d.upgrade().is_some())
        {
            return;
        }
        let (data, modals) = (self.data.clone(), self.modals.clone());
        let view = cx.new(|cx| {
            let d = AddWorkspaceDialog::new(data, modals, cx);
            if connect { d.connect() } else { d }
        });
        cx.subscribe(&view, |_: &mut Shell, _, _: &opnterm_ui::Dismissed, cx| {
            // After the modal layer has closed it (and maybe opened the
            // local setup instead).
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this: &mut Shell, cx| {
                    if this.data.read(cx).needs_setup() && !this.modals.read(cx).is_open() {
                        this.show_startup(cx);
                    }
                });
            })
            .detach();
        })
        .detach();
        self.add_workspace = Some(view.downgrade());
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Locks every vault: drops the keys and decrypted data and closes the
    /// dialogs that may hold them. Open sessions keep running; the sidebar
    /// shows "Vault locked" until the user unlocks.
    /// `forced` (the computer sleeps or its screen locks): lock even while a
    /// server call runs.
    fn lock(&mut self, forced: bool, cx: &mut Context<Self>) {
        let waiting_since = self.lock_pending.take();
        let setup_open = self.setup.as_ref().is_some_and(|s| s.upgrade().is_some())
            || self
                .add_workspace
                .as_ref()
                .and_then(|d| d.upgrade())
                .is_some_and(|d| d.read(cx).shows_one_time_secret())
            // Recovery codes from Settings → Workspaces, or a sign-in again.
            || opnterm_ui::server_sessions::HeldSecrets::any(cx);
        if !lock_allowed(setup_open, self.data.read(cx).any_unlocked()) {
            return;
        }
        // A restore being applied (seconds) finishes first: locking would
        // close its dialog half way. The lock timer retries.
        if opnterm_ui::restore_in_progress(cx) {
            self.lock_pending = Some(waiting_since.unwrap_or_else(Instant::now));
            return;
        }
        // A server call may still rotate a refresh token that must be stored
        // first: an auto or manual lock waits for it (the lock timer
        // retries), at most a minute; a forced lock signs those sessions out
        // here so the next unlock does not reuse a token.
        let waited = waiting_since.map_or(0, |t| t.elapsed().as_secs());
        match lock_decision(
            forced,
            opnterm_ui::ServerSessions::lock_must_wait(cx),
            waited,
        ) {
            LockDecision::Wait => {
                self.lock_pending = Some(waiting_since.unwrap_or_else(Instant::now));
                return;
            }
            LockDecision::Force => {
                opnterm_ui::server_sessions::prepare_forced_lock(&self.data.clone(), cx)
            }
            LockDecision::Lock => {}
        }
        opnterm_ui::ServerSessions::clear(cx);
        // Dashboard checks stop and close their connections at once.
        opnterm_ui::collector_runner::CollectorRunner::stop(cx);
        // Discovery's scan, rescan and continuous ping stop too.
        let discovery: Vec<_> = self.content.discovery.values().cloned().collect();
        for v in discovery {
            v.update(cx, |v, cx| v.on_lock(cx));
        }
        // Command history (#105) changed in the last moments is sealed
        // while the vault is still open.
        opnterm_ui::cmd_history::flush(&self.data, false, cx);
        self.data.update(cx, |d, cx| {
            if d.lock_all() {
                cx.notify();
            }
        });
        self.modals.update(cx, |m, cx| m.close_all(cx));
        self.unlock_overlay = None;
        cx.notify();
    }

    /// Any key or mouse input restarts the auto-lock delay.
    fn touch(&mut self) {
        self.auto_lock.touch(Instant::now());
    }

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let s = AppSettings::get(cx);
        if self.auto_lock.timeout() != s.auto_lock() {
            self.auto_lock = AutoLock::new(s.auto_lock());
        }
        // Settings > Dashboard: intervals and parallel checks, applied live.
        opnterm_ui::collector_runner::CollectorRunner::set_limits(s.dashboard.limits, cx);
        self.save_tabs_soon(cx);
        let prefs = s.terminal_prefs();
        if prefs != self.prefs {
            self.prefs = prefs.clone();
            for view in self.content.terminals.values() {
                view.update(cx, |v, cx| v.set_prefs(prefs.clone(), cx));
            }
        }
        cx.notify();
    }

    /// The workspace whose snippets the panel lists: the active host tab's,
    /// else the open one.
    fn snippet_workspace(&self, cx: &App) -> Option<WorkspaceId> {
        let tab = self.workbench.read(cx).active_tab();
        tab.and_then(|t| self.host_tabs.get(&t).map(|h| h.workspace))
            .or_else(|| {
                opnterm_state::shown_workspace(
                    &self.data.read(cx).views(),
                    AppSettings::get(cx).sidebar_workspace,
                )
            })
    }

    /// Updates what the Snippets panel shows for the active tab.
    fn sync_snippets(&self, cx: &mut Context<Self>) {
        let ws = self.snippet_workspace(cx);
        let wb = self.workbench.read(cx);
        let shared = wb.shared_live_count();
        let terminals = wb.tabs().filter(|t| t.is_live_terminal()).count();
        let profile = wb
            .active_tab()
            .and_then(|t| self.content.terminals.get(&t))
            .and_then(|v| {
                let id = v.read(cx).profile_choice().id()?.to_string();
                let name = opnterm_ui::Profiles::lib(cx).get(&id)?.name.clone();
                Some((id, name))
            });
        let host = wb
            .active_tab()
            .and_then(|t| self.host_tabs.get(&t))
            .map(|h| h.host);
        let history = wb
            .active_tab()
            .and_then(|t| self.host_tabs.get(&t))
            .map(|h| (h.workspace, h.host));
        self.snippets.update(cx, |p, cx| {
            p.set_context(ws, profile, host, shared, terminals, cx);
            p.set_history_host(history, cx);
        });
    }

    /// The open tabs, for the pickers.
    fn tab_entries(
        &self,
        cx: &gpui::App,
    ) -> Vec<opnterm_core::palette::Entry<opnterm_ui::PaletteTarget>> {
        use opnterm_core::palette::{Entry, Kind};
        let mut v = Vec::new();
        for t in self.workbench.read(cx).tabs() {
            // A host's tools are tabs of its host tab: picking one shows
            // that tool there.
            if t.kind == TabKind::Choose {
                continue;
            }
            let title = match t.kind.tool() {
                Some(tool) if tool != ToolKind::Terminal => {
                    format!("{} \u{b7} {}", t.label(), tool.label())
                }
                _ => t.label(),
            };
            v.push(Entry {
                kind: Kind::Tab,
                title,
                detail: String::new(),
                target: opnterm_ui::PaletteTarget::Tab(t.id),
            });
        }
        v
    }

    /// Split right or down (#133): a new pane with a picker for what goes
    /// in it.
    fn split_choosing(&mut self, dir: SplitDir, cx: &mut Context<Self>) {
        let (pane, from) = {
            let w = self.workbench.read(cx);
            (w.focused(), w.active_tab())
        };
        // Not of a pane that is still being chosen for.
        if from.is_some_and(|t| self.content.choosers.contains_key(&t)) {
            return;
        }
        self.choose_in_split(pane, dir, false, cx);
    }

    /// Goes to the pane on that side of the focused one.
    fn focus_side(&mut self, side: Side, cx: &mut Context<Self>) {
        self.update(cx, |w| {
            w.focus_side(side);
        });
    }

    /// Splits `pane` and shows the picker in the new one: its tab.
    fn choose_in_split(
        &mut self,
        pane: opnterm_state::PaneId,
        dir: SplitDir,
        before: bool,
        cx: &mut Context<Self>,
    ) -> Option<TabId> {
        let from = self.workbench.read(cx).active_tab();
        let mut choose = None;
        self.update(cx, |w| choose = w.split_choose(pane, dir, before));
        let choose = choose?;
        let entries = self.pane_entries(from, cx);
        let view = cx.new(|cx| opnterm_ui::Palette::in_pane(entries, cx));
        cx.subscribe(&view, move |this, _, pick: &opnterm_ui::PalettePick, cx| {
            this.pane_pick(choose, pick.target.clone(), cx);
        })
        .detach();
        cx.subscribe(&view, move |this, _, _: &opnterm_ui::Dismissed, cx| {
            this.update(cx, |w| w.close_choose(choose, from));
        })
        .detach();
        Rc::make_mut(&mut self.content)
            .choosers
            .insert(choose, view);
        cx.notify();
        Some(choose)
    }

    /// What a new pane offers: the host of the tab it was split from
    /// again, a shell here, the open tabs, recent addresses, every host.
    fn pane_entries(
        &self,
        from: Option<TabId>,
        cx: &gpui::App,
    ) -> Vec<opnterm_core::palette::Entry<opnterm_ui::PaletteTarget>> {
        use opnterm_core::palette::{Entry, Kind};
        use opnterm_ui::PaletteTarget as T;
        let mut v = Vec::new();
        let again = from
            .and_then(|t| self.workbench.read(cx).tab(t))
            .and_then(|t| t.kind.host())
            .and_then(|h| Some((self.workspace_of_host(h, cx)?, h)));
        if let Some((ws, h)) = again {
            let name = self
                .data
                .read(cx)
                .snapshot(ws)
                .and_then(|s| s.hosts.iter().find(|x| x.id == h))
                .or_else(|| self.quick_hosts.get(&h))
                .map(|x| x.name.clone())
                .unwrap_or_default();
            v.push(Entry {
                kind: Kind::Host,
                title: "Same host again".into(),
                detail: name,
                target: T::Host(ws, h),
            });
        }
        v.push(Entry {
            kind: Kind::Local,
            title: if cfg!(target_os = "macos") {
                "This Mac".into()
            } else {
                "This computer".into()
            },
            detail: "A shell here".into(),
            target: T::Local,
        });
        v.extend(self.tab_entries(cx));
        for text in &self.recents.0 {
            if let Some(t) = opnterm_core::quick::parse_loose(text) {
                v.push(Entry {
                    kind: Kind::Recent,
                    title: text.clone(),
                    detail: "Recent connection".into(),
                    target: T::Quick(t),
                });
            }
        }
        v.extend(self.host_entries(cx));
        v
    }

    /// `target` in the place of the picker `choose`.
    fn pane_pick(
        &mut self,
        choose: TabId,
        target: opnterm_ui::PaletteTarget,
        cx: &mut Context<Self>,
    ) {
        use opnterm_ui::PaletteTarget as T;
        match target {
            T::Tab(id) => self.update(cx, |w| w.move_in_place(choose, id)),
            T::Local => self.update(cx, |w| {
                w.open_in_place(choose, TabKind::Local, LOCAL_TAB_TITLE.to_string());
            }),
            T::Host(ws, h) => self.open_host_at(ws, h, choose, cx),
            T::Quick(t) => {
                if let Some(ws) = self.sidebar.read(cx).current_workspace(cx) {
                    let h = self.quick_host(ws, &t);
                    self.open_host_at(ws, h, choose, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Opens the host's terminal in the place of the picker `choose`.
    fn open_host_at(
        &mut self,
        ws: WorkspaceId,
        host: HostId,
        choose: TabId,
        cx: &mut Context<Self>,
    ) {
        let how = Opening {
            into: Some(choose),
            ..Opening::default()
        };
        self.open_host_how(ws, host, how, cx);
    }

    /// Opens the host in a new pane beside `pane` (in that pane when there
    /// is no room for one more).
    fn open_host_in_split(
        &mut self,
        ws: WorkspaceId,
        host: HostId,
        pane: opnterm_state::PaneId,
        (dir, before): (SplitDir, bool),
        cx: &mut Context<Self>,
    ) {
        match self.choose_in_split(pane, dir, before, cx) {
            Some(choose) => self.open_host_at(ws, host, choose, cx),
            None => self.open_host(ws, host, cx),
        }
    }

    /// A host dragged from the list onto `pane` (#133).
    fn host_dropped(
        &mut self,
        ws: WorkspaceId,
        host: HostId,
        pane: opnterm_state::PaneId,
        at: Option<(SplitDir, bool)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(side) = at {
            return self.open_host_in_split(ws, host, pane, side, cx);
        }
        self.update(cx, |w| w.focus(pane));
        // On a picker: that is what goes there.
        let choose = self
            .workbench
            .read(cx)
            .active_tab()
            .filter(|t| self.content.choosers.contains_key(t));
        match choose {
            Some(c) => self.open_host_at(ws, host, c, cx),
            None => self.open_host(ws, host, cx),
        }
    }

    /// Cmd/Ctrl+Enter in the palette: what was picked, in a split. `false`:
    /// it is nothing that goes in one, or there is no room.
    fn pick_in_split(
        &mut self,
        target: &opnterm_ui::PaletteTarget,
        cx: &mut Context<Self>,
    ) -> bool {
        use opnterm_ui::PaletteTarget as T;
        let (pane, room) = {
            let w = self.workbench.read(cx);
            (w.focused(), w.has_room(w.focused(), SplitDir::Horizontal))
        };
        let right = (SplitDir::Horizontal, false);
        match target {
            T::Tab(id) => {
                let mut moved = None;
                self.update(cx, |w| moved = w.split_moving(*id, pane, right.0, right.1));
                moved.is_some()
            }
            T::Host(ws, h) if room => {
                self.open_host_in_split(*ws, *h, pane, right, cx);
                true
            }
            T::Quick(t) if room => match self.sidebar.read(cx).current_workspace(cx) {
                Some(ws) => {
                    let h = self.quick_host(ws, t);
                    self.open_host_in_split(ws, h, pane, right, cx);
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    /// The saved hosts of every workspace, for the pickers.
    fn host_entries(
        &self,
        cx: &gpui::App,
    ) -> Vec<opnterm_core::palette::Entry<opnterm_ui::PaletteTarget>> {
        let data = self.data.read(cx);
        let mut v = Vec::new();
        for w in data.workspaces() {
            let Some(snap) = data.snapshot(w.id) else {
                continue;
            };
            let space = opnterm_core::same_machine::Space {
                workspace: w,
                folders: &snap.folders,
                hosts: &snap.hosts,
                credentials: &snap.credentials,
            };
            // By name, so equal matches come in a steady order.
            let mut hosts: Vec<_> = snap.hosts.iter().collect();
            hosts.sort_by_key(|h| h.name.to_lowercase());
            for h in hosts {
                v.push(opnterm_core::palette::Entry {
                    kind: opnterm_core::palette::Kind::Host,
                    title: h.name.clone(),
                    detail: opnterm_core::same_machine::host_detail(&space, h),
                    target: opnterm_ui::PaletteTarget::Host(w.id, h.id),
                });
            }
        }
        v
    }

    /// The command palette, over tabs, hosts, snippets, pages and actions.
    fn show_palette(&mut self, cx: &mut Context<Self>) {
        use opnterm_core::palette::{Entry, Kind};
        use opnterm_ui::PaletteTarget as T;
        let entry = |kind, title: &str, detail: String, target| Entry {
            kind,
            title: title.to_string(),
            detail,
            target,
        };
        let mut v = self.tab_entries(cx);
        v.extend(self.host_entries(cx));
        {
            let data = self.data.read(cx);
            for w in data.workspaces() {
                let Some(snap) = data.snapshot(w.id) else {
                    continue;
                };
                for sn in &snap.snippets {
                    let first = sn.body.lines().next().unwrap_or_default();
                    let detail = format!("{} \u{b7} {first}", w.name);
                    v.push(entry(
                        Kind::Snippet,
                        &sn.name,
                        detail,
                        T::Snippet(sn.clone()),
                    ));
                }
            }
        }
        let page =
            |title: &str, detail: &str, target| entry(Kind::Page, title, detail.into(), target);
        v.push(page("Dashboard", "Hosts, checks and alerts", T::Dashboard));
        if opnterm_ui::server_sessions::ServerSessions::any(cx) {
            v.push(page(
                "Server",
                "Running sessions, tunnels, scheduled snippets",
                T::Server,
            ));
        }
        v.push(page(
            "Discovery",
            "Network scans and inventory",
            T::Discovery,
        ));
        v.push(page("Nmap", "Build and run nmap scans", T::Nmap));
        v.push(page(
            "Scripts",
            "Your script library: import, edit, export",
            T::Scripts,
        ));
        v.push(page(
            "Runs",
            "Scripts run on hosts and their output",
            T::Runs,
        ));
        v.push(page("Settings", "Settings", T::Settings));
        let action =
            |title: &str, detail: &str, target| entry(Kind::Action, title, detail.into(), target);
        v.push(action(
            "New host\u{2026}",
            "In the selected workspace",
            T::NewHost,
        ));
        v.push(action(
            "Import SSH config\u{2026}",
            "Into the selected workspace",
            T::ImportSshConfig,
        ));
        v.push(action(
            "Import hosts\u{2026}",
            "From OpnTerm, PuTTY, Termix or Remote Desktop Manager",
            T::Import,
        ));
        v.push(action(
            "Open serial console\u{2026}",
            "A USB console cable on this computer",
            T::Serial,
        ));
        v.push(action("Lock", "Lock the vaults", T::Lock));
        // Recent connections, below the saved hosts so those rank first.
        for text in &self.recents.0 {
            if let Some(t) = opnterm_core::quick::parse_loose(text) {
                v.push(entry(
                    Kind::Recent,
                    text,
                    "Recent connection".into(),
                    T::Quick(t),
                ));
            }
        }
        if !self.recents.0.is_empty() {
            v.push(action(
                "Clear recent connections",
                "Forget the addresses typed here (this computer only)",
                T::ClearRecents,
            ));
        }
        let view = cx.new(|cx| opnterm_ui::Palette::new(v, cx));
        self.show_picker(view, cx);
    }

    /// Shows a palette and does what is picked in it.
    fn show_picker(&mut self, view: Entity<opnterm_ui::Palette>, cx: &mut Context<Self>) {
        cx.subscribe(&view, |this, _, pick: &opnterm_ui::PalettePick, cx| {
            if pick.split && this.pick_in_split(&pick.target, cx) {
                return;
            }
            this.palette_pick(pick.target.clone(), cx);
        })
        .detach();
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn palette_pick(&mut self, t: opnterm_ui::PaletteTarget, cx: &mut Context<Self>) {
        use opnterm_ui::PaletteTarget as T;
        match t {
            T::Tab(id) => self.update(cx, |w| w.activate(id)),
            T::Local => self.update(cx, |w| {
                w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
            }),
            T::Host(ws, h) => self.open_host(ws, h, cx),
            T::Snippet(sn) => {
                // No questions: sent where typing goes (this tab, or the
                // panes sharing the keyboard); else the snippets panel, which
                // asks for the values.
                let text = opnterm_core::snippets::placeholders(&sn.body)
                    .is_empty()
                    .then(|| {
                        opnterm_core::snippets::render(&sn.body, &std::collections::BTreeMap::new())
                            .ok()
                    })
                    .flatten();
                let target = SendTarget::like_typing(self.workbench.read(cx));
                match text {
                    Some(text) => self.snippets_event(
                        &SnippetsEvent::Send {
                            name: sn.name,
                            text,
                            target,
                            save: None,
                            snippet: Some(sn.id),
                        },
                        cx,
                    ),
                    None => self.show_commands(cx),
                }
            }
            T::Dashboard => self.update(cx, |w| {
                w.open_dashboard();
            }),
            T::Server => self.open_server(cx),
            T::Discovery => self.open_discovery(None, cx),
            T::Nmap => self.open_nmap(None, cx),
            T::Scripts => self.open_scripts(cx),
            T::Runs => self.open_runs(cx),
            T::Settings => self.open_settings(None, cx),
            T::NewHost => self.sidebar.update(cx, |s, cx| s.new_host_current(cx)),
            T::ImportSshConfig => self
                .sidebar
                .update(cx, |s, cx| s.import_ssh_config_current(cx)),
            T::Import => self.sidebar.update(cx, |s, cx| s.import_current(cx)),
            T::Serial => self.show_serial_ports(cx),
            T::Lock => self.lock(false, cx),
            T::Quick(t) => {
                let ws = self.sidebar.read(cx).current_workspace(cx);
                if let Some(ws) = ws {
                    self.quick_connect(ws, &t, cx);
                }
            }
            T::ClearRecents => {
                self.recents.clear();
                if let Some(p) = recents_path() {
                    self.recents.save(&p);
                }
            }
        }
        cx.notify();
    }

    /// Sends a snippet's text to the tabs it targets, asking first when it
    /// goes to more than one.
    fn snippets_event(&mut self, ev: &SnippetsEvent, cx: &mut Context<Self>) {
        // The terminal has the keyboard again, not the panel's search.
        self.refocus = true;
        let (name, text, target, save, snippet) = match ev {
            SnippetsEvent::Send {
                name,
                text,
                target,
                save,
                snippet,
            } => (name, text, target, save, snippet),
            // History's Type (#105): on the prompt, no Enter.
            SnippetsEvent::Type(text) => {
                let view = self
                    .workbench
                    .read(cx)
                    .active_tab()
                    .and_then(|t| self.content.terminals.get(&t))
                    .cloned();
                if let Some(v) = view {
                    v.read(cx).send_text(text.clone().into_bytes());
                }
                return;
            }
        };
        let snippet = *snippet;
        let plan = {
            let terminals = &self.content.terminals;
            plan_send(self.workbench.read(cx), *target, &|t| {
                terminals.contains_key(&t)
            })
        };
        if plan.send_to.is_empty() && plan.skipped_disconnected == 0 {
            let note = match target {
                SendTarget::Shared => "The shared keyboard is off.",
                _ => "No terminal tab to send to.",
            };
            self.snippets
                .update(cx, |p, cx| p.show_toast(note.into(), cx));
            return;
        }
        if let Some(snippet) = *save {
            self.ask_save_output(snippet, name, text, plan, cx);
            return;
        }
        let bytes = to_wire(text);
        if plan.needs_confirm {
            let this = cx.weak_entity();
            let n = plan.send_to.len();
            let title = format!("Send \u{201c}{name}\u{201d} to {n} tabs?");
            let name = name.clone();
            let view = cx.new(|cx| {
                ConfirmDialog::new(
                    title,
                    "Each tab receives the commands as if you typed them.",
                    "Send",
                    move |cx| {
                        let (bytes, plan, name) = (bytes.clone(), plan.clone(), name.clone());
                        this.update(cx, |shell, cx| {
                            shell.send_to_tabs(&plan, bytes, (&name, snippet), cx)
                        })
                        .map_err(|_| "The window is gone.".to_string())
                    },
                    cx,
                )
                .safe()
            });
            self.modals.update(cx, |m, cx| m.show(view, cx));
        } else {
            self.send_to_tabs(&plan, bytes, (name, snippet), cx);
        }
    }

    /// Types a snippet into the plan's tabs, and keeps that in the run
    /// history (#108): typed, so no exit code.
    /// Types a snippet into the plan's tabs, unless an approval rule holds
    /// it on one of their hosts (#110): then into all of them once every
    /// held host is approved.
    fn send_to_tabs(
        &mut self,
        plan: &opnterm_state::SendPlan,
        bytes: Vec<u8>,
        (name, snippet): (&str, Option<opnterm_core::ids::SnippetId>),
        cx: &mut Context<Self>,
    ) {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let title = format!("Run snippet {name}");
        let items: Vec<opnterm_ui::approvals::Item> = plan
            .send_to
            .iter()
            .filter_map(|t| self.host_tabs.get(t))
            .map(|h| {
                let mut i = opnterm_ui::approvals::Item::new(
                    h.workspace,
                    h.host,
                    opnterm_proto::approvals::ActionKind::Snippet,
                    &title,
                )
                .detail("Typed into the terminal")
                .text(&text);
                if let Some(snippet) = snippet {
                    i = i.again(opnterm_core::run_history::Again::Snippet { snippet });
                }
                i
            })
            .collect();
        let this = cx.weak_entity();
        let (plan, name) = (plan.clone(), name.to_string());
        let data = self.data.clone();
        opnterm_ui::approvals::guard(&data, items, cx, move |_, cx| {
            this.update(cx, |shell, cx| {
                shell.send_to_tabs_now(&plan, bytes, (&name, snippet), cx)
            })
            .is_ok()
        });
    }

    fn send_to_tabs_now(
        &mut self,
        plan: &opnterm_state::SendPlan,
        bytes: Vec<u8>,
        (name, snippet): (&str, Option<opnterm_core::ids::SnippetId>),
        cx: &mut Context<Self>,
    ) {
        let mut sent = Vec::new();
        let mut skipped = plan.skipped_disconnected;
        for tab in &plan.send_to {
            match self.content.terminals.get(tab) {
                Some(v) if !v.read(cx).is_closed() => {
                    v.read(cx).send_text(bytes.clone());
                    sent.push(*tab);
                }
                _ => skipped += 1,
            }
        }
        let now = opnterm_state::now_ms();
        for (mut e, _) in self.snippet_entries(&sent, name, snippet, cx) {
            for t in &mut e.targets {
                t.done(now);
            }
            e.finish_if_over(now);
            opnterm_ui::run_books::log(e, cx);
        }
        let note = send_summary(sent.len(), skipped);
        self.snippets.update(cx, |p, cx| p.show_toast(note, cx));
    }

    /// The run history entries (#108) of a snippet sent to `tabs`: one per
    /// workspace, so a Local workspace's hosts never go to a server; each
    /// tab's host is running in its entry, at the index given with it.
    fn snippet_entries(
        &self,
        tabs: &[TabId],
        name: &str,
        snippet: Option<opnterm_core::ids::SnippetId>,
        cx: &App,
    ) -> Vec<(opnterm_core::run_history::RunEntry, Vec<(TabId, usize)>)> {
        use opnterm_core::run_history::{Again, RunEntry, RunKind, RunTarget};
        let now = opnterm_state::now_ms();
        // Each workspace's entry, with each tab's host index in it.
        type PerWorkspace = (Option<WorkspaceId>, RunEntry, Vec<(TabId, usize)>);
        let mut out: Vec<PerWorkspace> = Vec::new();
        for tab in tabs {
            let ht = self.host_tabs.get(tab);
            let ws = ht.map(|h| h.workspace);
            let i = match out.iter().position(|(w, ..)| *w == ws) {
                Some(i) => i,
                None => {
                    let mut e = RunEntry::new(RunKind::Snippet, name, Vec::new(), now);
                    e.workspace = ws;
                    e.device = opnterm_ui::run_books::device_name();
                    e.detail = "Typed into the terminal".into();
                    e.again = snippet.map(|snippet| Again::Snippet { snippet });
                    out.push((ws, e, Vec::new()));
                    out.len() - 1
                }
            };
            let mut t = RunTarget::new(ht.map(|h| h.host), &self.name_vars(*tab, cx).host);
            t.start(now);
            let (_, e, places) = &mut out[i];
            e.targets.push(t);
            places.push((*tab, e.targets.len() - 1));
        }
        out.into_iter().map(|(_, e, p)| (e, p)).collect()
    }

    /// What `{host}` and `{folder}` are for a tab (#17): its host's name
    /// and folders, or the tab's title for a local or quick tab.
    fn name_vars(&self, tab: TabId, cx: &App) -> opnterm_core::output_name::NameVars {
        let now = chrono::Local::now();
        let mut vars = opnterm_core::output_name::NameVars {
            host: String::new(),
            folder: Vec::new(),
            date: now.format("%Y-%m-%d").to_string(),
            time: now.format("%H-%M-%S").to_string(),
            ..Default::default()
        };
        let found = self.host_tabs.get(&tab).and_then(|ht| {
            let snap = self.data.read(cx).snapshot(ht.workspace)?;
            let host = snap.hosts.iter().find(|h| h.id == ht.host)?;
            let mut folders: Vec<String> =
                opnterm_core::inherit::folder_chain(&snap.folders, host.folder)
                    .into_iter()
                    .map(|f| f.name.clone())
                    .collect();
            folders.reverse();
            Some((host.name.clone(), folders))
        });
        match found {
            Some((host, folder)) => {
                vars.host = host;
                vars.folder = folder;
            }
            None => {
                vars.host = self
                    .workbench
                    .read(cx)
                    .tab(tab)
                    .map_or_else(|| "terminal".to_string(), |t| t.title.clone());
            }
        }
        vars
    }

    /// "Send and save output..." (#17): asks where, then sends to each tab
    /// and saves what it prints.
    fn ask_save_output(
        &mut self,
        snippet: opnterm_core::ids::SnippetId,
        name: &str,
        text: &str,
        plan: opnterm_state::SendPlan,
        cx: &mut Context<Self>,
    ) {
        let Some(first) = plan.send_to.first().copied() else {
            self.snippets.update(cx, |p, cx| {
                p.show_toast("Every target tab has disconnected.".into(), cx)
            });
            return;
        };
        let n = plan.send_to.len();
        let mut targets = if n == 1 {
            "To this tab.".to_string()
        } else {
            format!("To {n} tabs, a file each.")
        };
        if plan.skipped_disconnected > 0 {
            targets.push_str(&format!(
                " {} disconnected skipped.",
                plan.skipped_disconnected
            ));
        }
        let place = AppSettings::get(cx).snippet_output.place(snippet);
        let mut sample = self.name_vars(first, cx);
        sample.job = name.to_string();
        sample.file = OUTPUT_FILE.into();
        let destinations = match self.host_tabs.get(&first) {
            Some(ht) => opnterm_ui::destinations::listed(self.data.read(cx), ht.workspace, cx),
            None => AppSettings::get(cx).folder_destinations,
        };
        let job = name.to_string();
        let this = cx.weak_entity();
        let text = text.to_string();
        let view = cx.new(|cx| {
            opnterm_ui::snippet_dialogs::SaveOutputDialog::new(
                name,
                targets,
                place,
                sample,
                destinations,
                move |place, cx| {
                    AppSettings::update_quietly(cx, |s| {
                        s.snippet_output.remember(snippet, place.clone())
                    });
                    let (plan, text) = (plan.clone(), text.clone());
                    let job = job.clone();
                    let _ = this.update(cx, |shell, cx| {
                        shell.start_save_output(&plan, &text, (&job, snippet), place, cx)
                    });
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn start_save_output(
        &mut self,
        plan: &opnterm_state::SendPlan,
        text: &str,
        (job, snippet): (&str, opnterm_core::ids::SnippetId),
        place: opnterm_state::output_save::SavePlace,
        cx: &mut Context<Self>,
    ) {
        let destination = match place.destination {
            None => None,
            Some(id) => {
                let ws = plan
                    .send_to
                    .iter()
                    .find_map(|t| self.host_tabs.get(t).map(|h| h.workspace));
                let found = match ws {
                    Some(ws) => opnterm_ui::destinations::find(self.data.read(cx), ws, id, cx),
                    None => AppSettings::get(cx)
                        .folder_destinations
                        .into_iter()
                        .find(|d| d.id == id),
                };
                match found {
                    Some(d) => Some(d),
                    None => {
                        self.snippets.update(cx, |p, cx| {
                            p.show_toast("That destination was deleted.".into(), cx)
                        });
                        return;
                    }
                }
            }
        };
        self.next_capture += 1;
        let batch = self.next_capture;
        let mut started = 0;
        let mut busy = 0;
        let mut tags: Vec<(TabId, u64)> = Vec::new();
        for tab in &plan.send_to {
            let Some(view) = self.content.terminals.get(tab).cloned() else {
                continue;
            };
            self.next_capture += 1;
            let tag = self.next_capture;
            let mut vars = self.name_vars(*tab, cx);
            vars.job = job.to_string();
            vars.file = OUTPUT_FILE.into();
            if view.update(cx, |v, cx| v.start_capture(tag, text, cx)) {
                self.capture_jobs.insert(
                    tag,
                    CaptureJob {
                        batch,
                        folder: place.folder.clone().into(),
                        pattern: place.pattern.clone(),
                        vars,
                        destination: destination.clone(),
                        run: None,
                    },
                );
                tags.push((*tab, tag));
                started += 1;
            } else {
                busy += 1;
            }
        }
        if started == 0 {
            let note = if busy > 0 {
                "That tab is still saving the last output, or has disconnected."
            } else {
                "No terminal tab to send to."
            };
            self.snippets
                .update(cx, |p, cx| p.show_toast(note.into(), cx));
            return;
        }
        // Each tab's host in the run history (#108), done when its output is.
        let tabs: Vec<TabId> = tags.iter().map(|(t, _)| *t).collect();
        for (mut e, places) in self.snippet_entries(&tabs, job, Some(snippet), cx) {
            e.detail = "Typed into the terminal, output saved".into();
            for (tab, i) in places {
                if let Some((_, tag)) = tags.iter().find(|(t, _)| *t == tab)
                    && let Some(j) = self.capture_jobs.get_mut(tag)
                {
                    j.run = Some((e.id, i));
                }
            }
            self.snippet_runs.insert(e.id, e);
        }
        self.capture_batches.insert(
            batch,
            CaptureBatch {
                left: started,
                place: match &destination {
                    Some(d) => d.name.clone(),
                    None => place.folder.clone(),
                },
                ..Default::default()
            },
        );
        let note = if started == 1 {
            "Saving the output\u{2026}".to_string()
        } else {
            format!("Saving the output of {started} tabs\u{2026}")
        };
        self.snippets.update(cx, |p, cx| p.show_toast(note, cx));
    }

    /// A tab's capture ended: writes its file, and reports when the whole
    /// batch is done.
    fn capture_done(
        &mut self,
        tag: u64,
        outcome: &opnterm_highlight::capture::Outcome,
        cx: &mut Context<Self>,
    ) {
        use opnterm_highlight::capture::Ending;
        let Some(job) = self.capture_jobs.remove(&tag) else {
            return;
        };
        let cut_short = outcome.ending != Ending::Prompt;
        if let Some((id, i)) = job.run {
            self.snippet_output(id, i, &outcome.text, cut_short, cx);
        }
        if let Some(d) = job.destination.clone() {
            // To a backup destination (#21), off the main thread.
            let access = opnterm_ui::destinations::access(self.data.read(cx), &d);
            let access = match access {
                Ok(a) => a,
                Err(e) => return self.capture_saved(job.batch, &job.vars.host, Err(e), false, cx),
            };
            let rx = opnterm_ui::destinations::save_all(
                cx,
                d,
                access,
                vec![(job.vars.clone(), outcome.text.clone().into_bytes())],
            );
            let host = job.vars.host.clone();
            cx.spawn(async move |this, cx| {
                let r = match rx.recv().await {
                    Ok(Ok(mut v)) => v.pop().unwrap_or_else(|| Err("Nothing was saved.".into())),
                    Ok(Err(e)) => Err(e),
                    Err(_) => Err("The save stopped.".into()),
                };
                let _ = this.update(cx, |shell, cx| {
                    shell.capture_saved(job.batch, &host, r, cut_short, cx)
                });
            })
            .detach();
            return;
        }
        let written = opnterm_core::output_name::expand(&job.pattern, &job.vars)
            .map_err(std::io::Error::other)
            .and_then(|parts| {
                opnterm_state::output_save::write_output(&job.folder, &parts, &outcome.text)
            })
            .map(|p| opnterm_core::destinations::Saved::Written {
                path: p.display().to_string(),
                removed: Vec::new(),
            })
            .map_err(|e| e.to_string());
        self.capture_saved(job.batch, &job.vars.host, written, cut_short, cx);
    }

    /// A tab's output for its host in a snippet's run history entry
    /// (#108); the entry is kept once every host is over.
    fn snippet_output(
        &mut self,
        id: uuid::Uuid,
        index: usize,
        text: &str,
        cut_short: bool,
        cx: &mut Context<Self>,
    ) {
        let now = opnterm_state::now_ms();
        let Some(e) = self.snippet_runs.get_mut(&id) else {
            return;
        };
        if let Some(t) = e.targets.get_mut(index) {
            t.append(text);
            if cut_short {
                t.error = Some("The prompt did not come back: the output may be cut short.".into());
            }
            t.done(now);
        }
        e.finish_if_over(now);
        if e.ended_ms.is_some()
            && let Some(e) = self.snippet_runs.remove(&id)
        {
            opnterm_ui::run_books::log(e, cx);
        }
    }

    /// One file of a "Send and save output" is saved (or not): reports
    /// when the whole batch is done.
    fn capture_saved(
        &mut self,
        batch: u64,
        host: &str,
        saved: Result<opnterm_core::destinations::Saved, String>,
        cut_short: bool,
        cx: &mut Context<Self>,
    ) {
        use opnterm_core::destinations::Saved;
        let Some(b) = self.capture_batches.get_mut(&batch) else {
            return;
        };
        b.left = b.left.saturating_sub(1);
        match saved {
            Ok(Saved::Written { path, .. }) => {
                b.saved.push(path);
                if cut_short {
                    b.no_prompt += 1;
                }
            }
            Ok(Saved::Unchanged { .. }) => b.unchanged += 1,
            Err(e) => b.failed.push(format!("{host}: {e}")),
        }
        if b.left > 0 {
            return;
        }
        let Some(b) = self.capture_batches.remove(&batch) else {
            return;
        };
        let note = save_output_summary(&b);
        self.snippets.update(cx, |p, cx| p.show_toast(note, cx));
    }

    /// Shows the Settings tab (one per window), on `page` when given (a
    /// deep link: Workspaces from the switcher's "Manage...", Networks
    /// from the status bar); else where it was left.
    fn open_settings(&mut self, page: Option<SettingsPage>, cx: &mut Context<Self>) {
        let mut opened = None;
        self.page_opens(cx);
        self.update(cx, |w| opened = Some(w.open_settings()));
        let Some((tab, _)) = opened else { return };
        let view = match self.content.settings.get(&tab) {
            Some(view) => view.clone(),
            None => {
                let (data, modals) = (self.data.clone(), self.modals.clone());
                let view = cx.new(|cx| SettingsView::new(data, modals, cx));
                Rc::make_mut(&mut self.content)
                    .settings
                    .insert(tab, view.clone());
                view
            }
        };
        if let Some(page) = page {
            view.update(cx, |v, cx| v.show_page(page, cx));
        }
        cx.notify();
    }

    /// The status bar's network item: the networks of unlocked workspaces
    /// that are up. Redraws only when it changed.
    fn refresh_networks_line(&mut self, cx: &mut Context<Self>) {
        let manager = opnterm_connect::shared_manager();
        let up: Vec<UpNetwork> = {
            let d = self.data.read(cx);
            d.workspaces()
                .iter()
                .flat_map(|w| d.networks(w.id))
                .filter_map(|n| match &*manager.status(n.id).borrow() {
                    opnterm_connect::NetworkStatus::Up(stats) => Some(UpNetwork {
                        name: n.name.clone(),
                        bytes_in: stats.bytes_in,
                        bytes_out: stats.bytes_out,
                    }),
                    _ => None,
                })
                .collect()
        };
        let line = networks_line(&up);
        if line != self.networks_line {
            self.networks_line = line;
            cx.notify();
        }
    }

    /// At launch: at most once a day, asks GitHub for the latest release.
    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        let s = AppSettings::get(cx);
        if !should_check(s.last_update_check_time(), update::now(), s.update_check) {
            return;
        }
        self.run_update_check(false, cx);
    }

    /// Asks GitHub for the latest release and shows the banner when it is
    /// newer. `manual` (Settings > Check now) also reports the outcome in
    /// Settings and brings back a banner that was closed. With "Install
    /// updates automatically" on, a newer release is downloaded and
    /// verified right away.
    fn run_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if manual {
            if cx
                .try_global::<UpdateCheck>()
                .is_some_and(|c| c.0 == CheckStatus::Checking)
            {
                return;
            }
            cx.set_global(UpdateCheck(CheckStatus::Checking));
        }
        let this = cx.weak_entity();
        let check = async {
            let info = update::fetch_latest().await?;
            // On Linux this asks the package managers, so not on the main
            // thread.
            let target = tokio::task::spawn_blocking(install::current_target)
                .await
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((info, target))
        };
        cx.global::<Runtime>()
            .spawn_bridged(cx, check, move |result, cx| match result {
                Ok((info, target)) => {
                    AppSettings::update(cx, |s| s.set_last_update_check(update::now()));
                    let auto = AppSettings::get(cx).auto_update;
                    let tag = info.version.clone();
                    let banner = update::banner_for(env!("CARGO_PKG_VERSION"), info);
                    if manual {
                        cx.set_global(UpdateCheck(match &banner {
                            Some(_) => CheckStatus::Available(tag),
                            None => CheckStatus::UpToDate,
                        }));
                    }
                    let _ = this.update(cx, |shell, cx| {
                        // A check never interrupts an update in progress
                        // or one that is ready.
                        if matches!(
                            shell.update_phase,
                            UpdatePhase::Available | UpdatePhase::Failed(_)
                        ) && (banner.is_some() || !manual)
                        {
                            shell.install_target = Some(target);
                            shell.update = banner;
                            shell.banner_closed = false;
                            shell.update_phase = UpdatePhase::Available;
                            shell.publish_update(cx);
                            cx.notify();
                            if auto && shell.update.is_some() && shell.installable() {
                                shell.run_update(true, cx);
                            }
                        }
                    });
                }
                Err(e) => {
                    update::log_failure(&e);
                    if manual {
                        cx.set_global(UpdateCheck(CheckStatus::Failed(e)));
                    }
                }
            })
            .detach();
    }

    /// Whether "Update now" can install the offered release here.
    fn installable(&self) -> bool {
        match (&self.update, &self.install_target) {
            (Some(info), Some(Ok(target))) => info.installable(target.kind),
            _ => false,
        }
    }

    /// Shows the current offer and progress in Settings.
    fn publish_update(&self, cx: &mut Context<Self>) {
        let offer = self.update.clone().map(|info| opnterm_ui::PendingUpdate {
            info,
            phase: self.update_phase.clone(),
            installable: self.installable(),
        });
        cx.set_global(opnterm_ui::UpdateOffer(offer));
    }

    fn set_update_phase(&mut self, phase: UpdatePhase, cx: &mut Context<Self>) {
        self.update_phase = phase;
        self.publish_update(cx);
        cx.notify();
    }

    /// "Update now", "Restart now" or "Install now": asks first when
    /// sessions are open (restarting closes them), then installs.
    fn start_update(&mut self, cx: &mut Context<Self>) {
        match update_confirm_text(self.host_tabs.len()) {
            None => self.run_update(false, cx),
            Some(body) => {
                let this = cx.weak_entity();
                let view = cx.new(|cx| {
                    ConfirmDialog::new(
                        "Update OpnTerm?",
                        body,
                        "Update now",
                        move |cx| {
                            this.update(cx, |shell, cx| shell.run_update(false, cx))
                                .map_err(|_| "The window is gone.".to_string())
                        },
                        cx,
                    )
                });
                self.modals.update(cx, |m, cx| m.show(view, cx));
            }
        }
    }

    /// Downloads and verifies the offered release, then installs it and
    /// restarts, or (`auto`) keeps it ready to install. An update already
    /// ready is installed straight away. Progress and errors show in
    /// Settings.
    fn run_update(&mut self, auto: bool, cx: &mut Context<Self>) {
        let Some(info) = self.update.clone() else {
            return;
        };
        if matches!(
            self.update_phase,
            UpdatePhase::Downloading(_) | UpdatePhase::Installing | UpdatePhase::Restarting
        ) {
            return;
        }
        if let Some(prepared) = self.prepared.take() {
            self.apply_update(prepared, None, cx);
            return;
        }
        let target = match self.install_target.clone() {
            Some(Ok(t)) => t,
            Some(Err(e)) => return self.set_update_phase(UpdatePhase::Failed(e), cx),
            None => {
                let e = "check for updates first".to_string();
                return self.set_update_phase(UpdatePhase::Failed(e), cx);
            }
        };
        self.set_update_phase(UpdatePhase::Downloading(None), cx);
        let (tx, progress) = async_channel::bounded(8);
        let done = cx
            .global::<Runtime>()
            .spawn_channel(install::prepare(info, target, tx));
        cx.spawn(async move |this, cx| {
            // The progress channel closes when the download task finishes.
            while let Ok(p) = progress.recv().await {
                let phase = match p {
                    install::Progress::Downloading(f) => UpdatePhase::Downloading(f),
                    install::Progress::Installing => UpdatePhase::Installing,
                };
                let _ = this.update(cx, |shell, cx| shell.set_update_phase(phase, cx));
            }
            let result = done
                .recv()
                .await
                .unwrap_or_else(|_| Err("the update stopped unexpectedly".into()));
            let _ = this.update(cx, |shell, cx| match result {
                Ok(prepared) if auto => {
                    let on_quit = prepared.applies_on_quit();
                    shell.prepared = Some(prepared);
                    shell.set_update_phase(UpdatePhase::Ready { on_quit }, cx);
                }
                Ok(prepared) => shell.apply_update(prepared, None, cx),
                Err(e) => shell.set_update_phase(UpdatePhase::Failed(e), cx),
            });
        })
        .detach();
    }

    /// Settings > "Go back to X": asks, then installs that release again;
    /// at its start it puts the data from before the update back.
    fn undo_update(&mut self, cx: &mut Context<Self>) {
        let Some(k) = cx
            .try_global::<opnterm_ui::GoingBack>()
            .and_then(|g| g.to.clone())
        else {
            return;
        };
        let body = undo_confirm_text(&k, self.host_tabs.len());
        let title = format!("Go back to OpnTerm {}?", k.version);
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title.clone(),
                body,
                "Go back",
                move |cx| {
                    this.update(cx, |shell, cx| shell.go_back(k.clone(), cx))
                        .map_err(|_| "The window is gone.".to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn go_back(&mut self, k: Kept, cx: &mut Context<Self>) {
        if matches!(
            self.update_phase,
            UpdatePhase::Downloading(_) | UpdatePhase::Installing | UpdatePhase::Restarting
        ) {
            return;
        }
        // A downloaded update must not be installed when OpnTerm quits.
        self.prepared = None;
        self.update = Some(opnterm_state::UpdateInfo {
            version: k.version.clone(),
            ..Default::default()
        });
        self.set_update_phase(UpdatePhase::Downloading(None), cx);
        let (tx, progress) = async_channel::bounded(8);
        let version = k.version.clone();
        let done = cx.global::<Runtime>().spawn_channel(async move {
            let info = update::fetch_version(&version).await?;
            let target = tokio::task::spawn_blocking(install::current_target)
                .await
                .map_err(|e| e.to_string())??;
            install::prepare(info, target, tx).await
        });
        cx.spawn(async move |this, cx| {
            while let Ok(p) = progress.recv().await {
                let phase = match p {
                    install::Progress::Downloading(f) => UpdatePhase::Downloading(f),
                    install::Progress::Installing => UpdatePhase::Installing,
                };
                let _ = this.update(cx, |shell, cx| shell.set_update_phase(phase, cx));
            }
            let result = done
                .recv()
                .await
                .unwrap_or_else(|_| Err("it stopped unexpectedly".into()));
            let _ = this.update(cx, |shell, cx| match result {
                Ok(prepared) => shell.apply_update(prepared, Some(k), cx),
                Err(e) => shell.going_back_failed(&e, cx),
            });
        })
        .detach();
    }

    /// Nothing changed; Settings says why, and "Go back" stays.
    fn going_back_failed(&mut self, why: &str, cx: &mut Context<Self>) {
        self.update = None;
        self.set_update_phase(UpdatePhase::Available, cx);
        let g = cx.default_global::<opnterm_ui::GoingBack>();
        g.note = Some(format!("Could not go back: {why}. Nothing was changed."));
    }

    /// Puts a prepared update in place (on Linux the system asks for the
    /// administrator password), then restarts. `back`: the copy to go back
    /// to with it.
    fn apply_update(
        &mut self,
        prepared: install::Prepared,
        back: Option<Kept>,
        cx: &mut Context<Self>,
    ) {
        let unsaved = self.unsaved_files(cx);
        let Some((title, body)) = opnterm_state::unsaved_confirm_text(&unsaved, "Restart") else {
            return self.apply_update_now(prepared, back, cx);
        };
        let going_back = back.is_some();
        let (go, stop) = (cx.weak_entity(), cx.weak_entity());
        let view = cx.new(|cx| {
            opnterm_ui::ChoiceDialog::new(
                title,
                body,
                vec![opnterm_ui::Choice::new(
                    "Restart without saving",
                    opnterm_ui::widgets::ButtonKind::Danger,
                    move |cx| {
                        let _ = go.update(cx, |s, cx| s.apply_update_now(prepared, back, cx));
                    },
                )],
                cx,
            )
            .on_cancel(move |cx| {
                let _ = stop.update(cx, |s, cx| {
                    if going_back {
                        s.going_back_failed("some files are not saved", cx);
                    } else {
                        s.set_update_phase(UpdatePhase::Available, cx);
                    }
                });
            })
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn apply_update_now(
        &mut self,
        prepared: install::Prepared,
        back: Option<Kept>,
        cx: &mut Context<Self>,
    ) {
        let dir = data_dir();
        let going_back = back.is_some();
        // Before it is installed: the installed version looks for it.
        if let (Some(k), Some(dir)) = (&back, &dir)
            && let Err(e) = before_update::ask(dir, env!("CARGO_PKG_VERSION"), k)
        {
            return self.going_back_failed(&format!("cannot write in {}: {e}", dir.display()), cx);
        }
        self.set_update_phase(UpdatePhase::Installing, cx);
        let asked = self.unsaved_files(cx);
        let done = cx.global::<Runtime>().spawn_channel(async move {
            tokio::task::spawn_blocking(move || install::apply(prepared, going_back))
                .await
                .map_err(|e| e.to_string())?
        });
        cx.spawn(async move |this, cx| {
            let result = done
                .recv()
                .await
                .unwrap_or_else(|_| Err("the update stopped unexpectedly".into()));
            let _ = this.update(cx, |shell, cx| {
                match result.and_then(|app| install::restart_after_exit(&app)) {
                    Ok(()) => {
                        shell.set_update_phase(UpdatePhase::Restarting, cx);
                        // Something typed since it was asked: asks again.
                        if shell.unsaved_files(cx) == asked {
                            cx.quit();
                        } else {
                            shell.request_quit(cx);
                        }
                    }
                    Err(e) if going_back => {
                        if let Some(dir) = &dir {
                            before_update::cancel(dir);
                        }
                        shell.going_back_failed(&e, cx);
                    }
                    Err(e) => shell.set_update_phase(UpdatePhase::Failed(e), cx),
                }
            });
        })
        .detach();
    }

    /// Lets the active terminal tab ask its host for the status bar's
    /// figures when they are due; tabs in the background ask nothing.
    fn poll_host_stats(&mut self, cx: &mut Context<Self>) {
        let view = self
            .workbench
            .read(cx)
            .active_tab()
            .and_then(|t| self.content.terminals.get(&t).cloned());
        if let Some(view) = view {
            view.update(cx, |v, cx| v.poll_host_stats(cx));
        }
    }

    /// The status bar line for the active tab.
    /// Saves a login typed at the sign-in question, now that it worked.
    fn save_typed_login(&mut self, login: &TypedLogin, cx: &mut Context<Self>) {
        let saved = self.data.update(cx, |d, cx| {
            let r = d.save_typed_login(login);
            cx.notify();
            r
        });
        let why = match saved {
            Ok(true) => return,
            Ok(false) => "the workspace was locked or the host is gone".to_string(),
            Err(e) => e.to_string(),
        };
        opnterm_ui::server_close::toast(format!("{LOGIN_NOT_SAVED}: {why}."), None, cx);
    }

    fn status(&self, cx: &App) -> Option<StatusLine> {
        // With no tab open, the bar still shows running tunnels.
        let Some(tab) = self.workbench.read(cx).active_tab() else {
            let (tunnels, networks) = (self.tunnels.line(), self.networks_line.clone());
            return (tunnels.is_some() || networks.is_some())
                .then(|| StatusLine::tunnels_only(tunnels, networks));
        };
        let size = self
            .content
            .terminals
            .get(&tab)
            .map_or(INITIAL_SIZE, |v| v.read(cx).size());
        let mut line = status_line(StatusSource::Local, size.cols, size.rows);
        line.device = self
            .content
            .terminals
            .get(&tab)
            .and_then(|v| v.read(cx).device_label(cx));
        line.host_stats = self
            .content
            .terminals
            .get(&tab)
            .and_then(|v| v.read(cx).host_stats())
            .and_then(|s| opnterm_state::host_stats_label(&s));
        if self.files_tabs.contains_key(&tab) {
            line.connection = "SFTP".into();
            line.size = String::new();
        }
        if self.editor_tabs.contains_key(&tab) {
            line.connection = "Editor".into();
            line.size = String::new();
        }
        if self.tmux_tabs.contains_key(&tab) {
            line.connection = "tmux sessions".into();
            line.size = String::new();
        }
        if self.services_tabs.contains_key(&tab) {
            line.connection = "systemd services".into();
            line.size = String::new();
        }
        if self.docker_tabs.contains_key(&tab) {
            line.connection = "Docker".into();
            line.size = String::new();
        }
        let dashboard = self
            .workbench
            .read(cx)
            .tab(tab)
            .is_some_and(|t| t.kind == TabKind::Dashboard);
        let metrics = match self.workbench.read(cx).tab(tab) {
            Some(t) if matches!(t.kind, TabKind::Metrics(_)) => Some(t.title.clone()),
            _ => None,
        };
        if self.content.choosers.contains_key(&tab) {
            line.connection = "New pane".into();
            line.size = String::new();
            line.encoding = "";
        }
        if let Some(name) = metrics {
            line.connection = format!("Metrics \u{b7} {name}");
            line.size = String::new();
            line.encoding = "";
            line.device = None;
        }
        let discovery = self
            .workbench
            .read(cx)
            .tab(tab)
            .is_some_and(|t| t.kind == TabKind::Discovery);
        let kind = self.workbench.read(cx).tab(tab).map(|t| t.kind);
        let server = kind == Some(TabKind::Server);
        let scripts = kind == Some(TabKind::Scripts);
        let runs = kind == Some(TabKind::Runs);
        let credentials = kind == Some(TabKind::Credentials);
        let nmap = kind == Some(TabKind::Nmap);
        let settings = kind == Some(TabKind::Settings);
        if dashboard || discovery || nmap || server || scripts || runs || credentials || settings {
            line.connection = if dashboard {
                "Dashboard"
            } else if discovery {
                "Discovery"
            } else if nmap {
                "Nmap"
            } else if scripts {
                "Scripts"
            } else if runs {
                "Runs"
            } else if credentials {
                "Credentials"
            } else if settings {
                "Settings"
            } else {
                "Server"
            }
            .into();
            line.size = String::new();
            line.encoding = "";
            line.device = None;
        }
        if let Some(ht) = self.host_tabs.get(&tab) {
            match &ht.connection {
                Some(c) => line.connection = c.clone(),
                None => line.connection = String::new(),
            }
        }
        line.forwards = match (
            self.forward_runs.get(&tab),
            self.forwards_elsewhere.get(&tab),
        ) {
            (Some(run), _) => forwards_line(&run.statuses),
            (None, Some(owner)) => {
                let wb = self.workbench.read(cx);
                wb.tab(*owner).map(|t| forwards_elsewhere_line(&t.title))
            }
            (None, None)
                if self
                    .host_tabs
                    .get(&tab)
                    .is_some_and(|h| self.tunnels.runs_for_tab(tab, h.host)) =>
            {
                Some(forwards_in_tunnel_line())
            }
            (None, None) => None,
        };
        line.tunnels = self.tunnels.line();
        line.networks = self.networks_line.clone();
        Some(line)
    }

    /// The tab that runs `host`'s forwards, other than `tab`.
    fn forwards_owner(&self, host: HostId, tab: TabId) -> Option<TabId> {
        self.forward_runs
            .iter()
            .find(|(t, r)| **t != tab && r.host == host)
            .map(|(t, _)| *t)
    }

    /// Follows the forwards a tab's connection started until they stop.
    fn watch_forwards(
        &mut self,
        tab: TabId,
        host: HostId,
        mut watch: ForwardWatch,
        cx: &mut Context<Self>,
    ) {
        let statuses = watch.borrow_and_update().clone();
        let task = cx.spawn(async move |this, cx| {
            loop {
                let next = match watch.changed().await {
                    Ok(()) => Some(watch.borrow_and_update().clone()),
                    Err(_) => None,
                };
                let done = next.is_none();
                let alive = this.update(cx, |shell: &mut Shell, cx| {
                    shell.forwards_changed(tab, next, cx)
                });
                if done || alive.is_err() {
                    break;
                }
            }
        });
        let entry = self.host_tabs.get(&tab).map(|ht| ht.workspace).map(|ws| {
            let forwards: Vec<_> = statuses.iter().map(|s| s.forward.clone()).collect();
            opnterm_ui::run_books::tunnel_started(
                &self.data.clone(),
                ws,
                host,
                "Port forwards",
                &forwards,
                cx,
            )
        });
        if let Some(old) = self.forward_runs.remove(&tab) {
            self.forwards_over(old, cx);
        }
        self.forward_runs.insert(
            tab,
            ForwardRun {
                host,
                statuses: statuses.clone(),
                _watch: task,
                entry,
            },
        );
        self.forwards_changed(tab, Some(statuses), cx);
    }

    /// A tab's forwards stopped: their run history entry ends (#108).
    fn forwards_over(&mut self, mut run: ForwardRun, cx: &mut Context<Self>) {
        if let Some(e) = run.entry.take() {
            let failed = forwards_failed(&run.statuses);
            opnterm_ui::run_books::tunnel_stopped(e, failed.as_deref(), cx);
        }
    }

    /// New forward states for `tab`; `None` once they have stopped.
    fn forwards_changed(
        &mut self,
        tab: TabId,
        statuses: Option<Vec<ForwardStatus>>,
        cx: &mut Context<Self>,
    ) {
        let statuses = match statuses {
            Some(s) => {
                if let Some(run) = self.forward_runs.get_mut(&tab) {
                    run.statuses = s.clone();
                }
                s
            }
            None => {
                // The task ends by itself; dropping it here is fine.
                if let Some(run) = self.forward_runs.remove(&tab) {
                    self.forwards_over(run, cx);
                }
                self.forwards_elsewhere.retain(|_, owner| *owner != tab);
                Vec::new()
            }
        };
        let mark = forward_mark(&statuses);
        self.workbench.update(cx, |w, cx| {
            if w.tab(tab).is_some_and(|t| t.forwards != mark) {
                w.set_forwards(tab, mark);
                cx.notify();
            }
        });
        self.refresh_forwards_dialog(cx);
        cx.notify();
    }

    /// The forwards list for the active tab.
    fn show_forwards(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.workbench.read(cx).active_tab() else {
            return;
        };
        let (title, note, rows) = self.forwards_dialog_content(tab, cx);
        let view = cx.new(|cx| ForwardsDialog::new(title, note, rows, cx));
        self.forwards_dialog = Some((tab, view.downgrade()));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn forwards_dialog_content(
        &self,
        tab: TabId,
        cx: &App,
    ) -> (String, Option<String>, Vec<ForwardRow>) {
        let wb = self.workbench.read(cx);
        let title_of = |t: TabId| wb.tab(t).map_or_else(String::new, |t| t.title.clone());
        let owner = self.forwards_elsewhere.get(&tab).copied();
        let tunnel = self
            .host_tabs
            .get(&tab)
            .filter(|_| self.tunnels.deferring_tabs.contains(&tab))
            .and_then(|h| self.tunnels.report_for(h.host));
        let note = match (owner, tunnel) {
            (Some(o), _) => Some(format!(
                "They run in the tab \u{201c}{}\u{201d}, which connected to this host first.",
                title_of(o)
            )),
            (None, Some(_)) => Some(
                "They run as a tunnel (the status bar\u{2019}s tunnels count lists it).".into(),
            ),
            (None, None) => None,
        };
        let rows = match (owner, tunnel) {
            (None, Some(r)) => r.forwards.iter().map(forward_row).collect(),
            _ => self
                .forward_runs
                .get(&owner.unwrap_or(tab))
                .map(|r| r.statuses.iter().map(forward_row).collect())
                .unwrap_or_default(),
        };
        (
            format!("Port forwards \u{b7} {}", title_of(tab)),
            note,
            rows,
        )
    }

    fn refresh_forwards_dialog(&mut self, cx: &mut Context<Self>) {
        let Some((tab, weak)) = self.forwards_dialog.clone() else {
            return;
        };
        let Some(view) = weak.upgrade() else {
            self.forwards_dialog = None;
            return;
        };
        let (_, _, rows) = self.forwards_dialog_content(tab, cx);
        view.update(cx, |d, cx| d.set_rows(rows, cx));
    }

    /// A tab with running forwards asked to close: confirm first, since
    /// closing it stops the tunnels.
    fn confirm_close(&mut self, cx: &mut Context<Self>) {
        while let Some(tab) = self.workbench.update(cx, |w, _| w.take_close_request()) {
            self.confirm_close_of(tab, cx);
        }
    }

    fn confirm_close_of(&mut self, tab: TabId, cx: &mut Context<Self>) {
        if let Some(view) = self.content.editors.get(&tab).cloned() {
            return self.confirm_close_editor(tab, view, cx);
        }
        let title = self
            .workbench
            .read(cx)
            .tab(tab)
            .map_or_else(String::new, |t| t.label());
        let statuses = self
            .forward_runs
            .get(&tab)
            .map(|r| r.statuses.clone())
            .unwrap_or_default();
        let (heading, body) = close_confirm_text(&title, &statuses);
        let workbench = self.workbench.clone();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                heading,
                body,
                "Close tab",
                move |cx| {
                    workbench.update(cx, |w, cx| {
                        w.close_entry(tab);
                        cx.notify();
                    });
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Starts shells for new Local tabs and drops the views of closed tabs
    /// (dropping a view ends its session).
    fn sync_terminals(&mut self, cx: &mut Context<Self>) {
        let wb = self.workbench.read(cx);
        let open: HashSet<TabId> = wb.tabs().map(|t| t.id).collect();
        let new_local: Vec<TabId> = wb
            .tabs()
            .filter(|t| t.kind == TabKind::Local)
            .map(|t| t.id)
            .filter(|id| {
                !self.content.terminals.contains_key(id)
                    && !self.content.messages.contains_key(id)
                    && !self.starting.contains(id)
            })
            .collect();
        let closed_tmux: Vec<Entity<opnterm_ui::TmuxView>> = self
            .content
            .tmux
            .iter()
            .filter(|(t, _)| !open.contains(t))
            .map(|(_, v)| v.clone())
            .collect();
        let closed_services: Vec<Entity<opnterm_ui::services_view::ServicesView>> = self
            .content
            .services
            .iter()
            .filter(|(t, _)| !open.contains(t))
            .map(|(_, v)| v.clone())
            .collect();
        let closed_docker: Vec<Entity<opnterm_ui::docker_view::DockerView>> = self
            .content
            .docker
            .iter()
            .filter(|(t, _)| !open.contains(t))
            .map(|(_, v)| v.clone())
            .collect();
        let closed_files: Vec<Entity<FilesView>> = self
            .content
            .files
            .iter()
            .filter(|(t, _)| !open.contains(t))
            .map(|(_, v)| v.clone())
            .collect();
        let closed_editors: Vec<_> = self
            .content
            .editors
            .iter()
            .filter(|(t, _)| !open.contains(t))
            .map(|(_, v)| v.clone())
            .collect();
        if self.content.terminals.keys().any(|t| !open.contains(t))
            || self.content.messages.keys().any(|t| !open.contains(t))
            || !closed_files.is_empty()
            || !closed_editors.is_empty()
            || !closed_tmux.is_empty()
            || !closed_services.is_empty()
            || !closed_docker.is_empty()
            || self.content.choosers.keys().any(|t| !open.contains(t))
            || self.content.metrics.keys().any(|t| !open.contains(t))
            || self.content.discovery.keys().any(|t| !open.contains(t))
            || self.content.nmap.keys().any(|t| !open.contains(t))
            || self.content.server.keys().any(|t| !open.contains(t))
            || self.content.scripts.keys().any(|t| !open.contains(t))
            || self.content.runs.keys().any(|t| !open.contains(t))
            || self.content.credentials.keys().any(|t| !open.contains(t))
            || self.content.settings.keys().any(|t| !open.contains(t))
        {
            let content = Rc::make_mut(&mut self.content);
            content.terminals.retain(|t, _| open.contains(t));
            content.messages.retain(|t, _| open.contains(t));
            content.files.retain(|t, _| open.contains(t));
            content.editors.retain(|t, _| open.contains(t));
            content.choosers.retain(|t, _| open.contains(t));
            content.tmux.retain(|t, _| open.contains(t));
            content.services.retain(|t, _| open.contains(t));
            content.docker.retain(|t, _| open.contains(t));
            // A closed Metrics tab's page lets go of its host: its detail
            // runs stop.
            content.metrics.retain(|t, _| open.contains(t));
            // A closed Discovery tab's scans and ping stop with its view.
            content.discovery.retain(|t, _| open.contains(t));
            content.nmap.retain(|t, _| open.contains(t));
            // A closed Server tab stops asking the servers.
            content.server.retain(|t, _| open.contains(t));
            content.scripts.retain(|t, _| open.contains(t));
            content.runs.retain(|t, _| open.contains(t));
            content.credentials.retain(|t, _| open.contains(t));
            // Closing the tab on Host defaults saves what was edited.
            for (t, v) in content.settings.iter() {
                if !open.contains(t) {
                    v.update(cx, |v, cx| {
                        v.flush(cx);
                    });
                }
            }
            content.settings.retain(|t, _| open.contains(t));
        }
        for v in closed_tmux {
            v.update(cx, |v, cx| v.close(cx));
        }
        for v in closed_services {
            v.update(cx, |v, cx| v.close(cx));
        }
        for v in closed_docker {
            v.update(cx, |v, cx| v.close(cx));
        }
        self.docker_tabs.retain(|t, _| open.contains(t));
        self.tmux_tabs.retain(|t, _| open.contains(t));
        self.services_tabs.retain(|t, _| open.contains(t));
        // A closed Files tab signs out.
        for v in closed_files {
            v.update(cx, |v, cx| v.close(cx));
        }
        for v in closed_editors {
            v.update(cx, |v, cx| v.close(cx));
        }
        self.editor_tabs.retain(|t, _| open.contains(t));
        // A connected tab closed: "disconnected" for the Dashboard.
        let closed: Vec<TabId> = self
            .connected_tabs
            .iter()
            .filter(|t| !open.contains(t))
            .copied()
            .collect();
        for t in closed {
            self.connected_tabs.remove(&t);
            let target = self
                .host_tabs
                .get(&t)
                .map(|h| (h.workspace, h.host, None))
                .or_else(|| {
                    self.files_tabs
                        .get(&t)
                        .map(|f| (f.workspace, f.host, Some("Files")))
                });
            if let Some((ws, host, detail)) = target {
                let _ = self.data.read(cx).store().log_activity(
                    Some(ws),
                    Some(host),
                    "disconnected",
                    detail,
                );
            }
        }
        self.files_tabs.retain(|t, _| open.contains(t));
        self.subscriptions.retain(|t, _| open.contains(t));
        self.starting.retain(|t| open.contains(t));
        // A closed tab's session on the server ends, keeps running or asks.
        let closed_hosts: Vec<(TabId, HostTab)> = self
            .host_tabs
            .iter()
            .filter(|(t, _)| !open.contains(t))
            .map(|(t, h)| (*t, h.clone()))
            .collect();
        self.keep_closed(&closed_hosts, cx);
        self.host_tabs.retain(|t, _| open.contains(t));
        self.forget_closed_serial(&open);
        self.pending_quick.retain(|t, _| open.contains(t));
        self.pending_nmap.retain(|t, _| open.contains(t));
        self.type_later.retain(|t, _| open.contains(t));
        if !closed_hosts.is_empty() {
            self.server_tabs_closed(closed_hosts, cx);
        }
        // A closed tab's session ends, which stops its forwards; stop
        // following them now.
        let gone: Vec<TabId> = self
            .forward_runs
            .keys()
            .filter(|t| !open.contains(t))
            .copied()
            .collect();
        for t in gone {
            if let Some(run) = self.forward_runs.remove(&t) {
                self.forwards_over(run, cx);
            }
        }
        self.forwards_elsewhere
            .retain(|t, owner| open.contains(t) && open.contains(owner));
        self.tunnels.deferring_tabs.retain(|t| open.contains(t));
        for tab in new_local {
            self.start_new_local(tab, cx);
        }
    }

    /// A new local shell, started at its pane's real size: one started at
    /// another size and resized at once leaves zsh's "%" above the first
    /// prompt (#138).
    fn start_new_local(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let view = TerminalView::waiting(self.prefs.scrollback, self.prefs.clone(), cx);
        // A Mac's own shell highlights as macOS even with a prompt
        // auto-detect does not know.
        if cfg!(target_os = "macos") {
            view.update(cx, |v, cx| v.set_fallback_profile(Some("macos".into()), cx));
        }
        self.add_view(tab, view.clone(), cx);
        cx.spawn(async move |this, cx| {
            // Drawn within a frame or two; a tab that is not in front is
            // not drawn and starts at the usual size.
            for _ in 0..20 {
                if view.read_with(cx, |v, _| v.is_laid_out()) {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(15))
                    .await;
            }
            let size = view.read_with(cx, |v, _| v.size());
            let _ = this.update(cx, |shell, cx| {
                if shell.workbench.read(cx).tab(tab).is_some() {
                    shell.start_local(tab, size, cx);
                }
            });
        })
        .detach();
    }

    fn start_local(&mut self, tab: TabId, size: TermSize, cx: &mut Context<Self>) {
        if !self.starting.insert(tab) {
            return;
        }
        let this = cx.weak_entity();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    tokio::task::spawn_blocking(move || spawn_login_shell(size))
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()))
                },
                move |result, cx| {
                    let _ = this.update(cx, |shell, cx| shell.local_ready(tab, result, cx));
                },
            )
            .detach();
    }

    fn local_ready(
        &mut self,
        tab: TabId,
        result: Result<SessionHandle, String>,
        cx: &mut Context<Self>,
    ) {
        self.starting.remove(&tab);
        if self.workbench.read(cx).tab(tab).is_none() {
            return; // closed meanwhile; dropping the handle ends the shell
        }
        match result {
            Ok(session) => {
                if let Some(view) = self.content.terminals.get(&tab).cloned() {
                    let first = !view.read(cx).had_session();
                    view.update(cx, |v, cx| v.attach(session, cx));
                    if first {
                        self.type_waiting(tab, cx);
                    }
                } else {
                    let view = TerminalView::new(
                        session,
                        self.prefs.scrollback,
                        None,
                        self.prefs.clone(),
                        cx,
                    );
                    // A Mac's own shell highlights as macOS even with a
                    // prompt auto-detect does not know.
                    if cfg!(target_os = "macos") {
                        view.update(cx, |v, cx| v.set_fallback_profile(Some("macos".into()), cx));
                    }
                    self.add_view(tab, view, cx);
                    self.set_status(tab, TabStatus::Connected, cx);
                    self.type_waiting(tab, cx);
                }
            }
            Err(e) => {
                let msg = format!("Could not start the shell: {e}");
                let content = Rc::make_mut(&mut self.content);
                // Never started: the message shows in the terminal's place.
                if let Some(v) = content.terminals.get(&tab)
                    && !v.read(cx).had_session()
                {
                    content.terminals.remove(&tab);
                }
                content.messages.insert(tab, msg.clone());
                self.set_status(tab, TabStatus::Disconnected(msg), cx);
            }
        }
        cx.notify();
    }

    fn terminal_event(
        &mut self,
        tab: TabId,
        view: &Entity<TerminalView>,
        ev: &TerminalEvent,
        cx: &mut Context<Self>,
    ) {
        match ev {
            TerminalEvent::Connected => {
                self.set_status(tab, TabStatus::Connected, cx);
                // A quick-connect tab: offer "Save as host", once.
                if self
                    .host_tabs
                    .get(&tab)
                    .is_some_and(|h| self.quick_hosts.contains_key(&h.host))
                    && self.save_offered.insert(tab)
                {
                    self.save_offer = Some(tab);
                    cx.notify();
                }
            }
            TerminalEvent::OpenFilesHere => self.open_files_here(tab, cx),
            TerminalEvent::PasteImages(images) => self.paste_images(tab, images.clone(), cx),
            // The status bar and Snippets panel show the device type.
            TerminalEvent::ProfileChanged => cx.notify(),
            // Marks the tab until it is looked at (unless it is in front).
            TerminalEvent::Attention(_) => {
                self.update(cx, |w| {
                    if w.active_tab() != Some(tab) {
                        w.set_attention(tab, true);
                    }
                });
            }
            TerminalEvent::Closed(reason) => {
                // Closed before it connected: its quick action is not typed
                // into a later reconnect.
                self.pending_quick.remove(&tab);
                self.pending_nmap.remove(&tab);
                self.serial_closed(tab, reason, cx);
                self.set_status(tab, TabStatus::Disconnected(reason.clone()), cx)
            }
            // Local tabs reconnect by starting a fresh shell; host tabs by
            // connecting again.
            TerminalEvent::ReconnectRequested { auto } => {
                let size = view.read(cx).size();
                if self.host_tabs.contains_key(&tab) {
                    self.start_remote_as(tab, size, *auto, cx);
                } else {
                    self.start_local(tab, size, cx);
                }
            }
            TerminalEvent::ConnectRequested { all } => self.connect_waiting(tab, *all, cx),
            // Its session has ended, so there is nothing to confirm unless
            // forwards still run (the workbench asks then).
            TerminalEvent::CloseRequested => {
                self.update(cx, |w| {
                    w.request_close(tab);
                });
                self.confirm_close(cx);
            }
            TerminalEvent::EndServerSessions(ids) => {
                self.end_then_connect(tab, ids.clone(), cx);
            }
            TerminalEvent::CaptureDone { tag, outcome } => self.capture_done(*tag, outcome, cx),
            // Command history (#105): kept for the tab's saved host.
            TerminalEvent::CommandKept(line) => {
                if let Some(h) = self.host_tabs.get(&tab) {
                    let (ws, host) = (h.workspace, h.host);
                    opnterm_ui::cmd_history::add(&self.data, ws, host, line, cx);
                }
            }
            TerminalEvent::ShowHistory => {
                self.show_commands(cx);
                self.snippets.update(cx, |p, cx| p.show_history(cx));
            }
            TerminalEvent::ConnectHere => {
                self.server_tabs.direct_once.insert(tab);
                let size = view.read(cx).size();
                self.start_remote(tab, size, cx);
            }
            // The shared keyboard: what is typed or pasted in a pane of
            // the group goes to the other panes' terminals too.
            TerminalEvent::Typed(key) => {
                for v in self.shared_targets(tab, cx) {
                    v.update(cx, |v, cx| v.type_shared_key(key, cx));
                }
            }
            TerminalEvent::AnsweredSudo { fill } => {
                for v in self.shared_targets(tab, cx) {
                    v.update(cx, |v, cx| v.answer_shared_sudo(*fill, cx));
                }
            }
            TerminalEvent::Pasted(text) => {
                for v in self.shared_targets(tab, cx) {
                    v.update(cx, |v, cx| v.paste_shared(text, cx));
                }
            }
        }
    }

    /// The other terminals a key typed in `from` reaches (the shared
    /// keyboard): live terminal tabs only, never Files or Dashboard tabs,
    /// ended sessions or closed tabs.
    fn shared_targets(&self, from: TabId, cx: &App) -> Vec<Entity<TerminalView>> {
        let wb = self.workbench.read(cx);
        wb.input_targets(from)
            .into_iter()
            .filter(|t| *t != from && wb.tab(*t).is_some_and(|t| t.is_live_terminal()))
            .filter_map(|t| self.content.terminals.get(&t).cloned())
            .collect()
    }

    /// The icon rail: Hosts opens or closes the drawer; the others open
    /// their page (and close it).
    fn rail_picked(&mut self, item: RailItem, cx: &mut Context<Self>) {
        self.drawer.on_rail(item);
        self.keep_drawer(cx);
        self.refocus |= !self.drawer.open;
        match item {
            RailItem::Hosts => {}
            RailItem::Dashboard => self.update(cx, |w| {
                w.open_dashboard();
            }),
            RailItem::Discovery => self.open_discovery(None, cx),
            RailItem::Nmap => self.open_nmap(None, cx),
            RailItem::Credentials => self.sidebar.update(cx, |s, cx| s.credentials_current(cx)),
            RailItem::Settings => self.open_settings(None, cx),
        }
        cx.notify();
    }

    /// Saves whether the host drawer is pinned, and open while it is, for
    /// the next start.
    fn keep_drawer(&self, cx: &mut Context<Self>) {
        let Drawer { open, pinned } = self.drawer;
        AppSettings::update(cx, |s| {
            s.hosts_pinned = pinned;
            if pinned {
                s.sidebar_collapsed = !open;
            }
        });
    }

    /// A page opens, however it was asked for: the host drawer would cover
    /// it (#142).
    fn page_opens(&mut self, cx: &mut Context<Self>) {
        if self.drawer.on_page() {
            self.refocus = true;
            cx.notify();
        }
    }

    /// Escape while the host drawer is open: its menu, selection or search
    /// goes first, then the drawer; the terminal has the keyboard again.
    /// A pinned drawer takes the key only while it has the keyboard, and
    /// stays open.
    fn drawer_escape(&mut self, e: &gpui::KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if !self.drawer.open
            || k.key != "escape"
            || k.modifiers.modified()
            || self.modals.read(cx).is_open()
            || (self.drawer.pinned && !self.sidebar.read(cx).has_keyboard(window, cx))
        {
            return;
        }
        let busy = self.sidebar.update(cx, |s, cx| s.escape(cx));
        self.drawer.on_escape(busy);
        self.refocus = !busy;
        cx.stop_propagation();
        cx.notify();
    }

    /// The rail's current item: Hosts while the drawer lies over the page,
    /// else the page in front, else Hosts while the drawer is pinned open.
    fn rail_active(&self, cx: &App) -> Option<RailItem> {
        if self.drawer.open && !self.drawer.pinned {
            return Some(RailItem::Hosts);
        }
        let wb = self.workbench.read(cx);
        match wb.active_tab().and_then(|t| wb.tab(t)).map(|t| t.kind) {
            Some(TabKind::Dashboard) => Some(RailItem::Dashboard),
            Some(TabKind::Discovery) => Some(RailItem::Discovery),
            Some(TabKind::Nmap) => Some(RailItem::Nmap),
            Some(TabKind::Credentials) => Some(RailItem::Credentials),
            Some(TabKind::Settings) => Some(RailItem::Settings),
            _ => self.drawer.open.then_some(RailItem::Hosts),
        }
    }

    fn sidebar_event(&mut self, ev: &SidebarEvent, cx: &mut Context<Self>) {
        // Opening a tab from the host list (a terminal, Files, tmux,
        // Metrics, Docker, Services) or its tunnels closes the drawer, so
        // the new tab is not hidden behind it. Menus and dialogs keep it.
        if matches!(
            ev,
            SidebarEvent::OpenHost(..)
                | SidebarEvent::OpenInSplit(..)
                | SidebarEvent::RunQuick(..)
                | SidebarEvent::OpenLocal
                | SidebarEvent::QuickConnect(..)
                | SidebarEvent::OpenFiles(..)
                | SidebarEvent::OpenTmux(..)
                | SidebarEvent::OpenMetrics(..)
                | SidebarEvent::OpenDocker(..)
                | SidebarEvent::OpenServices(..)
                | SidebarEvent::StartTunnels(..)
                | SidebarEvent::StopTunnels(..)
                | SidebarEvent::OpenNmap(..)
        ) {
            self.drawer.on_terminal_focus();
            // A pinned drawer stays: its search or list gives up the keyboard.
            self.refocus = true;
        }
        match ev {
            SidebarEvent::TogglePin => {
                self.drawer.toggle_pin();
                self.keep_drawer(cx);
                cx.notify();
            }
            SidebarEvent::OpenHost(workspace, host) => self.open_host(*workspace, *host, cx),
            SidebarEvent::RunQuick(workspace, host, command) => {
                self.run_quick(*workspace, *host, command, cx)
            }
            SidebarEvent::OpenInSplit(workspace, host, dir) => {
                let pane = self.workbench.read(cx).focused();
                self.open_host_in_split(*workspace, *host, pane, (*dir, false), cx)
            }
            // A host's tools open on its tab: the pane that holds it.
            SidebarEvent::OpenFiles(workspace, host) => {
                self.focus_host_entry(*host, cx);
                self.open_files(*workspace, *host, None, cx)
            }
            SidebarEvent::OpenTmux(workspace, host) => {
                self.focus_host_entry(*host, cx);
                self.open_tmux(*workspace, *host, cx)
            }
            SidebarEvent::OpenServices(workspace, host) => {
                self.focus_host_entry(*host, cx);
                self.open_services(*workspace, *host, cx)
            }
            SidebarEvent::OpenDocker(workspace, host) => {
                self.focus_host_entry(*host, cx);
                self.open_docker(*workspace, *host, cx)
            }
            SidebarEvent::OpenMetrics(workspace, host) => {
                self.focus_host_entry(*host, cx);
                self.open_metrics(*workspace, *host, cx)
            }
            SidebarEvent::EditHost(ws, host) => {
                self.sidebar.update(cx, |s, cx| s.edit(*ws, *host, cx))
            }
            SidebarEvent::OpenLocal => self.update(cx, |w| {
                w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
            }),
            SidebarEvent::Unlock(ws) => self.show_unlock(*ws, cx),
            SidebarEvent::StartTunnels(ws, host) => self.start_tunnel(*ws, *host, cx),
            SidebarEvent::StopTunnels(host) => self.stop_tunnel(*host, cx),
            SidebarEvent::AddWorkspace => self.show_add_workspace(false, cx),
            SidebarEvent::WorkspaceRemoved(hosts) => self.workspace_removed(hosts, None, cx),
            SidebarEvent::OpenNmap(target) => self.open_nmap(Some(target.clone()), cx),
            SidebarEvent::OpenDiscovery(dest) => self.open_discovery(*dest, cx),
            SidebarEvent::OpenCredentials(ws) => self.open_credentials(*ws, cx),
            SidebarEvent::QuickConnect(ws, t) => self.quick_connect(*ws, t, cx),
            SidebarEvent::SignInAgain(ws) => {
                let (data, modals) = (self.data.clone(), self.modals.clone());
                if let Some(view) = AddWorkspaceDialog::sign_in_again(data, modals, *ws, cx) {
                    self.modals.update(cx, |m, cx| m.show(view, cx));
                }
            }
        }
    }

    fn plan(&self, tab: TabId, cx: &App) -> Result<ConnectPlan, String> {
        let ht = self.host_tabs.get(&tab).ok_or("not a host tab")?;
        self.plan_for(ht.workspace, ht.host, cx)
    }

    fn plan_for(
        &self,
        workspace: WorkspaceId,
        host: HostId,
        cx: &App,
    ) -> Result<ConnectPlan, String> {
        let data = self.data.read(cx);
        let ws = data.workspace(workspace).ok_or("the workspace is gone")?;
        let snap = data.snapshot(workspace).ok_or("the workspace is locked")?;
        let host = snap
            .hosts
            .iter()
            .find(|h| h.id == host)
            .or_else(|| self.quick_hosts.get(&host))
            .ok_or("the host was deleted")?;
        Ok(connect_plan(host, snap, ws))
    }

    /// The host `host`: saved in `workspace`, or a quick-connect one.
    fn find_host<'a>(
        &'a self,
        workspace: WorkspaceId,
        host: HostId,
        cx: &'a App,
    ) -> Option<&'a opnterm_core::model::Host> {
        self.data
            .read(cx)
            .snapshot(workspace)
            .and_then(|s| s.hosts.iter().find(|h| h.id == host))
            .or_else(|| self.quick_hosts.get(&host))
    }

    /// Quick connect: a terminal on `t` in `workspace`, without saving a
    /// host (File › Save Tab as Host keeps it).
    fn quick_connect(
        &mut self,
        workspace: WorkspaceId,
        t: &opnterm_core::quick::QuickTarget,
        cx: &mut Context<Self>,
    ) {
        let id = self.quick_host(workspace, t);
        self.open_host(workspace, id, cx);
    }

    /// A host for the typed address `t`, not saved.
    fn quick_host(
        &mut self,
        workspace: WorkspaceId,
        t: &opnterm_core::quick::QuickTarget,
    ) -> HostId {
        // Remembered on this computer, newest first.
        self.recents.add(&t.text());
        if let Some(p) = recents_path() {
            self.recents.save(&p);
        }
        let h = opnterm_core::quick::quick_host(t, workspace);
        let id = h.id;
        self.quick_hosts.insert(id, h);
        id
    }

    /// File › Save Tab as Host: the host editor with the active
    /// quick-connect tab's host.
    fn save_tab_as_host(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.workbench.read(cx).active_tab() else {
            return;
        };
        let Some(ht) = self.host_tabs.get(&tab) else {
            return;
        };
        let Some(host) = self.quick_hosts.get(&ht.host).cloned() else {
            return;
        };
        let (data, modals, ws) = (self.data.clone(), self.modals.clone(), ht.workspace);
        let view = cx.new(|cx| opnterm_ui::HostEditor::from_quick(data, modals, ws, &host, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// The workspace of `host` (saved hosts, and quick-connect ones).
    fn workspace_of_host(&self, host: HostId, cx: &gpui::App) -> Option<WorkspaceId> {
        if let Some(h) = self.quick_hosts.get(&host) {
            return Some(h.workspace);
        }
        let d = self.data.read(cx);
        d.workspaces()
            .iter()
            .find(|w| {
                d.snapshot(w.id)
                    .is_some_and(|s| s.hosts.iter().any(|h| h.id == host))
            })
            .map(|w| w.id)
    }

    /// Makes the pane that holds `host`'s tab the focused one (so its tool
    /// opens there, on the same host tab), when the focused pane has none.
    fn focus_host_entry(&mut self, host: HostId, cx: &mut Context<Self>) {
        let wb = self.workbench.read(cx);
        let focused = wb.focused();
        let mut other = None;
        for t in wb.tabs().filter(|t| t.kind.host() == Some(host)) {
            match wb.pane_of(t.id) {
                Some(p) if p == focused => return,
                Some(p) => other = other.or(Some(p)),
                None => {}
            }
        }
        if let Some(p) = other {
            self.update(cx, |w| w.focus(p));
        }
    }

    /// The tool strip's click: shows `tool` on the host tab that was showing
    /// `tab`: the tool's tab if open, else it opens in that pane.
    fn pick_tool(&mut self, tab: TabId, tool: ToolKind, cx: &mut Context<Self>) {
        let (host, pane) = {
            let wb = self.workbench.read(cx);
            let Some(host) = wb.tab(tab).and_then(|t| t.kind.host()) else {
                return;
            };
            (host, wb.pane_of(tab))
        };
        let Some(workspace) = self.workspace_of_host(host, cx) else {
            return;
        };
        if let Some(p) = pane {
            self.update(cx, |w| w.focus(p));
        }
        // The tool already open on this host's tab.
        let open = self.workbench.read(cx).tool_tab(host, tool, pane);
        match tool {
            ToolKind::Terminal => match open {
                Some(t) => self.update(cx, |w| w.activate(t)),
                None => self.open_host(workspace, host, cx),
            },
            ToolKind::Files => match open {
                Some(t) => self.update(cx, |w| w.activate(t)),
                None => self.open_files(workspace, host, None, cx),
            },
            ToolKind::Services => self.open_services(workspace, host, cx),
            ToolKind::Docker => self.open_docker(workspace, host, cx),
            ToolKind::Tmux => self.open_tmux(workspace, host, cx),
            ToolKind::Metrics => self.open_metrics(workspace, host, cx),
            ToolKind::Tunnels => {
                if self.tunnels.holds(host) {
                    self.stop_tunnel(host, cx)
                } else {
                    self.start_tunnel(workspace, host, cx)
                }
            }
        }
        cx.notify();
    }

    /// The tool strips of the host tabs, as the hosts' Features and what
    /// is open now say; the panes draw them.
    fn refresh_tool_strips(&mut self, cx: &mut Context<Self>) {
        let mut strips = HashMap::new();
        {
            let wb = self.workbench.read(cx);
            let d = self.data.read(cx);
            for e in wb.entries(wb.focused()).into_iter().chain(
                // The other panes' entries too.
                wb.pane_ids()
                    .into_iter()
                    .filter(|p| *p != wb.focused())
                    .flat_map(|p| wb.entries(p)),
            ) {
                let Some(host_id) = e.host else { continue };
                // An editor is a file's tab, not the host's tools.
                if wb
                    .tab(e.lead)
                    .is_some_and(|t| matches!(t.kind, TabKind::Editor(_)))
                {
                    continue;
                }
                let found = self
                    .quick_hosts
                    .get(&host_id)
                    .map(|h| (h, None))
                    .or_else(|| {
                        d.workspaces().iter().find_map(|w| {
                            let snap = d.snapshot(w.id)?;
                            let h = snap.hosts.iter().find(|h| h.id == host_id)?;
                            Some((h, Some((snap, w))))
                        })
                    });
                let Some((host, snap)) = found else { continue };
                let has = CardHas {
                    forwards: !host.settings.forwards.is_empty(),
                    tunnel_running: self.tunnels.holds(host_id),
                    metrics: snap.is_some_and(|(snap, w)| {
                        opnterm_state::dashboard::coverage_of(host, snap, w)
                            == opnterm_state::dashboard::Coverage::Metrics
                    }),
                };
                let mut tools = tools_for(host.protocol, &host.settings.about.features, has);
                // A tool that is open stays in the strip even when the
                // host's Features hide its button now.
                for m in &e.members {
                    if let Some(t) = wb.tab(*m).and_then(|t| t.kind.tool())
                        && !tools.contains(&t)
                    {
                        tools.push(t);
                    }
                }
                tools.sort_by_key(|t| ToolKind::ORDER.iter().position(|o| o == t));
                if tools.is_empty() {
                    continue;
                }
                strips.insert(
                    e.lead,
                    opnterm_ui::tool_strip::ToolStrip {
                        name: host.name.clone(),
                        address: host.address.clone(),
                        tools: tools
                            .into_iter()
                            .map(|t| (t, t == ToolKind::Tunnels && self.tunnels.holds(host_id)))
                            .collect(),
                    },
                );
            }
        }
        if self.content.strips != strips {
            Rc::make_mut(&mut self.content).strips = strips;
        }
    }

    /// Shows the Discovery tab (one per window); Add as host puts new
    /// hosts in `dest` first when given.
    fn open_discovery(
        &mut self,
        dest: Option<(WorkspaceId, Option<opnterm_core::ids::FolderId>)>,
        cx: &mut Context<Self>,
    ) {
        let mut opened = None;
        self.page_opens(cx);
        self.update(cx, |w| opened = Some(w.open_discovery()));
        let Some((tab, _)) = opened else { return };
        let view = match self.content.discovery.get(&tab) {
            Some(v) => v.clone(),
            None => {
                let (data, modals, wb) = (
                    self.data.clone(),
                    self.modals.clone(),
                    self.workbench.clone(),
                );
                let view = cx.new(|cx| opnterm_ui::DiscoveryView::new(data, modals, wb, tab, cx));
                // Connect opens terminals and Files tabs.
                let sub = cx.subscribe(&view, |this: &mut Shell, _, ev: &SidebarEvent, cx| {
                    this.sidebar_event(ev, cx)
                });
                self.subscriptions.insert(tab, sub);
                Rc::make_mut(&mut self.content)
                    .discovery
                    .insert(tab, view.clone());
                view
            }
        };
        view.update(cx, |v, cx| v.set_destination(dest, cx));
        cx.notify();
    }

    /// Shows the Scripts tab (one per window, #18), on the active host
    /// tab's workspace (else the first).
    fn open_scripts(&mut self, cx: &mut Context<Self>) {
        self.open_library(opnterm_ui::library_view::LibraryPart::Scripts, cx);
    }

    /// Shows the library tab (one per window: Scripts, Snippets and Run
    /// history) on `part`.
    fn open_library(
        &mut self,
        part: opnterm_ui::library_view::LibraryPart,
        cx: &mut Context<Self>,
    ) {
        let ws = self.snippet_workspace(cx);
        let mut opened = None;
        self.page_opens(cx);
        self.update(cx, |w| opened = Some(w.open_scripts()));
        let Some((tab, fresh)) = opened else { return };
        if !self.content.scripts.contains_key(&tab) {
            let (data, modals) = (self.data.clone(), self.modals.clone());
            let view =
                cx.new(|cx| opnterm_ui::library_view::LibraryView::new(data, modals, ws, cx));
            let sub = cx.subscribe(
                &view,
                |this: &mut Shell, _, ev: &opnterm_ui::library_view::LibraryEvent, cx| {
                    let opnterm_ui::library_view::LibraryEvent::Runs(ev) = ev;
                    this.runs_event(ev, cx)
                },
            );
            self.subscriptions.insert(tab, sub);
            Rc::make_mut(&mut self.content).scripts.insert(tab, view);
        }
        // Opening the tab fresh shows `part`; opening it again only moves
        // to another part when one was asked for.
        if (fresh || part != opnterm_ui::library_view::LibraryPart::Scripts)
            && let Some(view) = self.content.scripts.get(&tab).cloned()
        {
            view.update(cx, |v, cx| v.show(part, cx));
        }
        cx.notify();
    }

    /// Shows the Credentials tab (one per window) on `ws`.
    fn open_credentials(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let mut opened = None;
        self.page_opens(cx);
        self.update(cx, |w| opened = Some(w.open_credentials()));
        let Some((tab, _)) = opened else { return };
        match self.content.credentials.get(&tab) {
            Some(view) => view.update(cx, |v, cx| v.set_workspace(ws, cx)),
            None => {
                let (data, modals) = (self.data.clone(), self.modals.clone());
                let view = cx.new(|cx| opnterm_ui::CredentialsView::new(data, modals, ws, cx));
                Rc::make_mut(&mut self.content)
                    .credentials
                    .insert(tab, view);
            }
        }
        cx.notify();
    }

    /// Shows the Runs tab (one per window, #19): the scripts run from
    /// this computer and their output.
    fn open_runs(&mut self, cx: &mut Context<Self>) {
        self.open_library(opnterm_ui::library_view::LibraryPart::History, cx);
    }

    /// Shows the Server tab (one per window, #86): what runs and is kept
    /// on the servers of the signed-in accounts.
    fn open_server(&mut self, cx: &mut Context<Self>) {
        let mut opened = None;
        self.page_opens(cx);
        self.update(cx, |w| opened = Some(w.open_server()));
        let Some((tab, _)) = opened else { return };
        if !self.content.server.contains_key(&tab) {
            let (data, modals) = (self.data.clone(), self.modals.clone());
            let view = cx.new(|cx| {
                opnterm_ui::workspace_settings::WorkspacesPane::server_page(data, modals, cx)
            });
            Rc::make_mut(&mut self.content).server.insert(tab, view);
        }
        cx.notify();
    }

    /// Shows the Metrics page of an SSH host (one tab per host).
    fn open_metrics(&mut self, workspace: WorkspaceId, host: HostId, cx: &mut Context<Self>) {
        let found = self
            .data
            .read(cx)
            .snapshot(workspace)
            .and_then(|s| s.hosts.iter().find(|h| h.id == host))
            .map(|h| (h.name.clone(), h.protocol));
        let Some((name, Protocol::Ssh)) = found else {
            return;
        };
        let mut opened = None;
        self.update(cx, |w| opened = Some(w.open_metrics(host, name)));
        let Some((tab, true)) = opened else { return };
        let (data, wb) = (self.data.clone(), self.workbench.clone());
        let view = cx.new(|cx| opnterm_ui::MetricsView::new(data, wb, tab, workspace, host, cx));
        Rc::make_mut(&mut self.content).metrics.insert(tab, view);
        cx.notify();
    }

    /// Opens the tmux session browser for an SSH host.
    fn open_tmux(&mut self, workspace: WorkspaceId, host: HostId, cx: &mut Context<Self>) {
        let found = self
            .find_host(workspace, host, cx)
            .map(|h| (h.name.clone(), h.protocol));
        let Some((name, Protocol::Ssh)) = found else {
            return;
        };
        // One tmux tool per host: shown again if open.
        let open = self.workbench.read(cx).tool_tab(host, ToolKind::Tmux, None);
        if let Some(t) = open {
            self.update(cx, |w| w.activate(t));
            return;
        }
        let mut tab = None;
        self.update(cx, |w| {
            tab = Some(w.open(TabKind::Tmux(host), name.clone()))
        });
        let Some(tab) = tab else { return };
        self.tmux_tabs.insert(tab, FilesTab { workspace, host });
        let modals = self.modals.clone();
        let view = cx.new(|cx| opnterm_ui::TmuxView::new(name, modals, cx));
        let sub = cx.subscribe(
            &view,
            move |this: &mut Shell, _, ev: &opnterm_ui::TmuxEvent, cx| match ev {
                opnterm_ui::TmuxEvent::Reconnect => this.start_tmux(tab, cx),
                opnterm_ui::TmuxEvent::Attach(session) => {
                    if let Some(t) = this.tmux_tabs.get(&tab).copied() {
                        this.open_host_in_tmux(t.workspace, t.host, Some(session.clone()), cx);
                    }
                }
            },
        );
        self.subscriptions.insert(tab, sub);
        Rc::make_mut(&mut self.content).tmux.insert(tab, view);
        self.start_tmux(tab, cx);
    }

    /// A tool tab's host and view (tmux or Services).
    fn tool(&self, tab: TabId) -> Option<(FilesTab, ToolView)> {
        if let (Some(t), Some(v)) = (self.tmux_tabs.get(&tab), self.content.tmux.get(&tab)) {
            return Some((*t, ToolView::Tmux(v.clone())));
        }
        if let (Some(t), Some(v)) = (self.docker_tabs.get(&tab), self.content.docker.get(&tab)) {
            return Some((*t, ToolView::Docker(v.clone())));
        }
        let (t, v) = (
            self.services_tabs.get(&tab)?,
            self.content.services.get(&tab)?,
        );
        Some((*t, ToolView::Services(v.clone())))
    }

    /// Opens the Docker tool (#106) for an SSH host (one tab per host).
    fn open_docker(&mut self, workspace: WorkspaceId, host: HostId, cx: &mut Context<Self>) {
        let found = self
            .data
            .read(cx)
            .snapshot(workspace)
            .and_then(|s| s.hosts.iter().find(|h| h.id == host))
            .map(|h| (h.name.clone(), h.protocol));
        let Some((name, Protocol::Ssh)) = found else {
            return;
        };
        let open = self
            .workbench
            .read(cx)
            .tabs()
            .find(|t| t.kind == TabKind::Docker(host))
            .map(|t| t.id);
        if let Some(t) = open {
            self.update(cx, |w| w.activate(t));
            return;
        }
        let mut tab = None;
        self.update(cx, |w| {
            tab = Some(w.open(TabKind::Docker(host), name.clone()))
        });
        let Some(tab) = tab else { return };
        self.docker_tabs.insert(tab, FilesTab { workspace, host });
        let (modals, data) = (self.modals.clone(), self.data.clone());
        let view = cx.new(|cx| {
            opnterm_ui::docker_view::DockerView::new(name, data, workspace, host, modals, cx)
        });
        let sub = cx.subscribe(
            &view,
            move |this: &mut Shell, _, ev: &opnterm_ui::docker_view::DockerEvent, cx| match ev {
                opnterm_ui::docker_view::DockerEvent::Reconnect => this.start_tmux(tab, cx),
                opnterm_ui::docker_view::DockerEvent::Shell { command, title } => {
                    let run = Some((command.clone(), title.clone()));
                    this.open_host_running(workspace, host, None, None, run, cx);
                }
            },
        );
        self.subscriptions.insert(tab, sub);
        Rc::make_mut(&mut self.content).docker.insert(tab, view);
        self.start_tmux(tab, cx);
    }

    /// Opens the Services tool (#107) for an SSH host.
    fn open_services(&mut self, workspace: WorkspaceId, host: HostId, cx: &mut Context<Self>) {
        let found = self
            .data
            .read(cx)
            .snapshot(workspace)
            .and_then(|s| s.hosts.iter().find(|h| h.id == host))
            .map(|h| (h.name.clone(), h.protocol));
        let Some((name, Protocol::Ssh)) = found else {
            return;
        };
        // One Services tab per host: shown again if open.
        let open = self
            .workbench
            .read(cx)
            .tabs()
            .find(|t| t.kind == TabKind::Services(host))
            .map(|t| t.id);
        if let Some(t) = open {
            self.update(cx, |w| w.activate(t));
            return;
        }
        let mut tab = None;
        self.update(cx, |w| {
            tab = Some(w.open(TabKind::Services(host), name.clone()))
        });
        let Some(tab) = tab else { return };
        self.services_tabs.insert(tab, FilesTab { workspace, host });
        let (modals, data) = (self.modals.clone(), self.data.clone());
        let view = cx.new(|cx| {
            opnterm_ui::services_view::ServicesView::new(name, data, workspace, host, modals, cx)
        });
        let sub = cx.subscribe(
            &view,
            move |this: &mut Shell, _, ev: &opnterm_ui::services_view::ServicesEvent, cx| match ev {
                opnterm_ui::services_view::ServicesEvent::Reconnect => this.start_tmux(tab, cx),
                // A cron.d file or a timer unit is edited in Files.
                opnterm_ui::services_view::ServicesEvent::OpenInFiles(dir) => {
                    this.open_files(workspace, host, Some(dir.clone()), cx)
                }
            },
        );
        self.subscriptions.insert(tab, sub);
        Rc::make_mut(&mut self.content).services.insert(tab, view);
        self.start_tmux(tab, cx);
    }

    /// Signs a tool tab (tmux or Services) in (again).
    fn start_tmux(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some((tt, view)) = self.tool(tab) else {
            return;
        };
        self.set_status(tab, TabStatus::Connecting, cx);
        let plan = match self.plan_for(tt.workspace, tt.host, cx) {
            Ok(p) => p,
            Err(e) => {
                view.failed(e.clone(), cx);
                self.set_status(tab, TabStatus::Disconnected(e), cx);
                return;
            }
        };
        let prompter = Arc::new(GpuiPrompter::new(
            self.prompts.clone(),
            plan.host.name.clone(),
            plan.username_hint.clone(),
        ));
        let target = target(
            &plan,
            None,
            opnterm_ui::networks::dialer(self.data.read(cx), &plan),
        );
        // A host that runs on the server: its tmux commands run there too
        // (on a Files session), so a host only the server reaches works.
        // This computer connects itself when the server can't, saying why.
        let server = plan
            .on_server
            .then(|| self.server_route_for_files(&plan, cx));
        let asked = plan.clone();
        let this = cx.weak_entity();
        let verified = prompter.clone();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let why = match server {
                        None | Some(Ok(None)) => None,
                        Some(Err(why)) => Some(why),
                        Some(Ok(Some(mut route))) => {
                            match route
                                .start(opnterm_proto::server_sessions::Kind::Files, None)
                                .await
                            {
                                Ok(running) => {
                                    return TmuxOpened::Server(crate::tmux::ServerTmux {
                                        client: route.client.clone(),
                                        shared: route.shared.clone(),
                                        session: running.id,
                                    });
                                }
                                // The tmux list falls back, even at the limit.
                                Err(why) => why.note(),
                            }
                        }
                    };
                    if let Err(e) = from_here(&asked, why.clone()) {
                        return TmuxOpened::Direct(Err(e), None);
                    }
                    TmuxOpened::Direct(opnterm_connect::open_client(&target, prompter).await, why)
                },
                move |opened, cx| {
                    let (result, why) = match opened {
                        TmuxOpened::Server(remote) => {
                            let _ = this.update(cx, |shell, cx| {
                                let view = shell.tool(tab).map(|(_, v)| v);
                                match view {
                                    Some(view) if shell.workbench.read(cx).tab(tab).is_some() => {
                                        view.connected(Rc::new(remote), cx);
                                        shell.set_status(tab, TabStatus::Connected, cx);
                                    }
                                    // Closed meanwhile: end it on the server.
                                    _ => opnterm_ui::RemoteTmux::close(&remote, cx),
                                }
                            });
                            return;
                        }
                        TmuxOpened::Direct(result, why) => (result, why),
                    };
                    let _ = this.update(cx, |shell, cx| {
                        save_trusted_key(
                            &shell.data,
                            tt.workspace,
                            verified.take_trusted_keys(),
                            cx,
                        );
                        if shell.workbench.read(cx).tab(tab).is_none() {
                            if let Ok((client, _)) = result {
                                cx.global::<Runtime>()
                                    .spawn(async move { client.close().await });
                            }
                            return;
                        }
                        match result {
                            Ok((client, _)) => {
                                let remote = Rc::new(crate::tmux::AppTmux {
                                    client: Arc::new(tokio::sync::Mutex::new(Some(client))),
                                });
                                view.connected(remote, cx);
                                shell.set_status(tab, TabStatus::Connected, cx);
                            }
                            Err(e) => {
                                let mut text = error_text(&e);
                                if let Some(why) = &why {
                                    text = format!(
                                        "{text} (it couldn\u{2019}t run on the server: {why})"
                                    );
                                }
                                view.failed(text.clone(), cx);
                                shell.set_status(tab, TabStatus::Disconnected(text), cx);
                            }
                        }
                    });
                },
            )
            .detach();
    }

    /// A quick action on a host's card: typed into its open terminal, else
    /// into a new one once it connects.
    fn run_quick(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        command: &str,
        cx: &mut Context<Self>,
    ) {
        let live = self
            .host_tabs
            .iter()
            .filter(|(_, h)| h.host == host && h.run.is_none())
            .map(|(t, _)| *t)
            .filter(|t| {
                self.content
                    .terminals
                    .get(t)
                    .is_some_and(|v| !v.read(cx).is_closed())
            })
            .min_by_key(|t| t.0);
        if let Some(tab) = live
            && let Some(view) = self.content.terminals.get(&tab).cloned()
        {
            self.update(cx, |w| w.activate(tab));
            view.update(cx, |v, _| v.run_quick_action(command));
            cx.notify();
            return;
        }
        let before: Vec<TabId> = self.host_tabs.keys().copied().collect();
        self.open_host(workspace, host, cx);
        // The tab is made at once (its approval, if any, comes later).
        if let Some(tab) = self
            .host_tabs
            .iter()
            .filter(|(t, h)| h.host == host && !before.contains(t))
            .map(|(t, _)| *t)
            .max_by_key(|t| t.0)
        {
            self.pending_quick.insert(tab, command.to_string());
        }
    }

    fn open_host(&mut self, workspace: WorkspaceId, host: HostId, cx: &mut Context<Self>) {
        self.open_host_in_tmux(workspace, host, None, cx);
    }

    /// Opens a terminal tab for the host; with `tmux`, attached to that tmux
    /// session whatever the host's Start in tmux setting.
    fn open_host_in_tmux(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        tmux: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_host_with(workspace, host, tmux, None, cx);
    }

    /// "Attach" in Settings: a tab attached to `session`, running on the
    /// server for `host` (or the tab already attached to it).
    fn attach_server_session(&mut self, cx: &mut Context<Self>) {
        let Some((workspace, host, session)) = opnterm_ui::server_sessions::AttachRequest::take(cx)
        else {
            return;
        };
        self.modals.update(cx, |m, cx| m.close_all(cx));
        let open = self
            .host_tabs
            .iter()
            .find(|(_, h)| h.server == Some(session))
            .map(|(t, _)| *t);
        if let Some(tab) = open {
            self.update(cx, |w| w.activate(tab));
            cx.notify();
            return;
        }
        self.open_host_with(workspace, host, None, Some(session), cx);
    }

    fn open_host_with(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        tmux: Option<String>,
        server: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) {
        self.open_host_running(workspace, host, tmux, server, None, cx);
    }

    /// [`Self::open_host_with`]; `run`: a command the tab runs instead of
    /// the login shell (titled `title`). An approval rule may hold opening
    /// it (#110); attaching to a session that runs already is not held.
    fn open_host_running(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        tmux: Option<String>,
        server: Option<uuid::Uuid>,
        run: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let how = Opening {
            tmux,
            server,
            run,
            ..Opening::default()
        };
        self.open_host_how(workspace, host, how, cx);
    }

    /// Opens the host's tab as `how` says, once no approval rule holds it.
    fn open_host_how(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        how: Opening,
        cx: &mut Context<Self>,
    ) {
        if how.server.is_some() || self.quick_hosts.contains_key(&host) {
            self.open_host_now(workspace, host, how, cx);
            return;
        }
        let title = match &how.run {
            Some((command, _)) => format!("Run {command}"),
            None => "Open a terminal".to_string(),
        };
        let mut item = opnterm_ui::approvals::Item::new(
            workspace,
            host,
            opnterm_proto::approvals::ActionKind::Terminal,
            &title,
        );
        if let Some((command, _)) = &how.run {
            item = item.text(command);
        }
        let this = cx.weak_entity();
        let data = self.data.clone();
        opnterm_ui::approvals::guard(&data, vec![item], cx, move |ids, cx| {
            let ids = ids.to_vec();
            let _ = this.update(cx, |shell, cx| {
                let how = Opening {
                    approval: ids,
                    ..how
                };
                shell.open_host_now(workspace, host, how, cx);
            });
            // Reported once the tab connects.
            false
        });
    }

    /// Opens the tab and connects it; `None`: the host is gone.
    fn open_host_now(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        how: Opening,
        cx: &mut Context<Self>,
    ) -> Option<TabId> {
        let Opening {
            tmux,
            server,
            run,
            plain,
            approval,
            into,
            look,
        } = how;
        let name = self
            .find_host(workspace, host, cx)
            .map(|h| h.name.clone())?;
        let (run, name) = match run {
            Some((command, title)) => (Some(command), title),
            None => (None, name),
        };
        let mut tab = None;
        self.update(cx, |w| {
            tab = Some(match into {
                Some(choose) => w.open_in_place(choose, TabKind::Host(host), name.clone()),
                None => w.open(TabKind::Host(host), name.clone()),
            })
        });
        let tab = tab?;
        if let Some(l) = look {
            self.tabs_look(tab, &l, cx);
        }
        if !self.quick_hosts.contains_key(&host) {
            AppSettings::update_quietly(cx, |s| s.note_opened(host));
        }
        // A plain tab is never offered a session that runs already.
        let fresh = server.is_none() && tmux.is_none() && run.is_none() && !plain;
        self.host_tabs.insert(
            tab,
            HostTab {
                workspace,
                host,
                connection: None,
                tmux,
                run,
                plain,
                server,
                server_exec: None,
                approval,
            },
        );
        Rc::make_mut(&mut self.content)
            .messages
            .insert(tab, format!("Connecting to {name}\u{2026}"));
        // A host that runs on the server, with a session of it there that
        // nobody is attached to: offer that one first (#116).
        if fresh {
            self.offer_detached(tab, workspace, host, name, cx);
        } else {
            self.start_remote(tab, INITIAL_SIZE, cx);
        }
        Some(tab)
    }

    /// Opens the Files tab for an SSH tab's host, at the folder its shell
    /// is in (or home when that cannot be told).
    /// Pastes images into host tab `tab` (#94): copies them to the host
    /// over SFTP (through the server when the host runs there) and types
    /// their paths in the terminal.
    fn paste_images(
        &mut self,
        tab: TabId,
        images: Vec<(&'static str, Vec<u8>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.content.terminals.get(&tab).cloned() else {
            return;
        };
        let say = move |text: &str, cx: &mut App| {
            let text = text.to_string();
            view.update(cx, |v, cx| v.pasted(String::new(), text, cx));
        };
        let settings = AppSettings::get(cx);
        if !settings.paste_images {
            return say("Pasting images is off (Settings > Terminal).", cx);
        }
        let folder = settings.paste_folder.clone();
        let Some(ht) = self.host_tabs.get(&tab).cloned() else {
            return say(
                "Pasting images works in SSH tabs: the image is copied to the host.",
                cx,
            );
        };
        let plan = match self.plan_for(ht.workspace, ht.host, cx) {
            Ok(p) => p,
            Err(e) => return say(&e, cx),
        };
        if plan.host.protocol != Protocol::Ssh {
            return say(
                "Pasting images needs SSH: the image is copied to the host over SFTP.",
                cx,
            );
        }
        let prompter = Arc::new(GpuiPrompter::new(
            self.prompts.clone(),
            plan.host.name.clone(),
            plan.username_hint.clone(),
        ));
        let server = if plan.on_server {
            self.server_route_for_files(&plan, cx)
        } else {
            Ok(None)
        };
        let target = target(
            &plan,
            None,
            opnterm_ui::networks::dialer(self.data.read(cx), &plan),
        );
        say(
            if images.len() == 1 {
                "Copying the image to the host\u{2026}"
            } else {
                "Copying the images to the host\u{2026}"
            },
            cx,
        );
        let this = cx.weak_entity();
        let verified = prompter.clone();
        let workspace = ht.workspace;
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let sftp = match server {
                        Ok(Some(route)) => match crate::connect::open_files(route).await {
                            Ok((s, _)) => s,
                            Err(why) => {
                                from_here(&plan, Some(why)).map_err(|e| error_text(&e))?;
                                opnterm_connect::open_sftp(&target, prompter)
                                    .await
                                    .map_err(|e| error_text(&e))?
                                    .0
                            }
                        },
                        _ => {
                            opnterm_connect::open_sftp(&target, prompter)
                                .await
                                .map_err(|e| error_text(&e))?
                                .0
                        }
                    };
                    let list: Vec<(&str, &[u8])> =
                        images.iter().map(|(e, b)| (*e, b.as_slice())).collect();
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let r = sftp.paste_images(&folder, &list, now).await;
                    sftp.close().await;
                    r.map_err(|e| e.to_string())
                },
                move |result: Result<Vec<String>, String>, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        save_trusted_key(&shell.data, workspace, verified.take_trusted_keys(), cx);
                        let Some(view) = shell.content.terminals.get(&tab).cloned() else {
                            return;
                        };
                        view.update(cx, |v, cx| match result {
                            Ok(paths) => v.pasted(
                                opnterm_core::paste::typed(&paths),
                                opnterm_core::paste::pasted_note(&paths),
                                cx,
                            ),
                            Err(e) => v.pasted(
                                String::new(),
                                format!("The image wasn\u{2019}t pasted: {e}"),
                                cx,
                            ),
                        });
                    });
                },
            )
            .detach();
    }

    fn open_files_here(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(ht) = self.host_tabs.get(&tab).cloned() else {
            return;
        };
        let folder = self
            .content
            .terminals
            .get(&tab)
            .and_then(|v| v.read(cx).shell_folder());
        self.open_files(ht.workspace, ht.host, folder, cx);
    }

    /// Opens the host's Files tab, at `start_at` on the server when given
    /// (from "Files here"), else in the host's "Files open in" folder, else
    /// in the home folder.
    fn open_files(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        start_at: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // Files is one tool of the host's tab: shown again when open
        // (unless "Files here" asks for a folder).
        if start_at.is_none() {
            let open = self
                .workbench
                .read(cx)
                .tool_tab(host, ToolKind::Files, None);
            if let Some(t) = open {
                self.update(cx, |w| w.activate(t));
                return;
            }
        }
        // Not saved, so no rule names it: as its terminal.
        if self.quick_hosts.contains_key(&host) {
            self.open_files_now(workspace, host, start_at, cx);
            return;
        }
        // An approval rule may hold opening Files (#110).
        let item = opnterm_ui::approvals::Item::new(
            workspace,
            host,
            opnterm_proto::approvals::ActionKind::Files,
            "Open Files",
        );
        let this = cx.weak_entity();
        let data = self.data.clone();
        opnterm_ui::approvals::guard(&data, vec![item], cx, move |_, cx| {
            this.update(cx, |shell, cx| {
                shell.open_files_now(workspace, host, start_at, cx)
            })
            .is_ok()
        });
    }

    fn open_files_now(
        &mut self,
        workspace: WorkspaceId,
        host: HostId,
        start_at: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let found = self.find_host(workspace, host, cx).map(|h| {
            (
                h.name.clone(),
                h.protocol,
                h.settings.about.files_path.clone(),
            )
        });
        let Some((name, protocol, files_path)) = found else {
            return;
        };
        // "Files here" wins; else the host's own folder (#103), else home.
        let start_at = start_at.or(files_path);
        if protocol != Protocol::Ssh {
            return;
        }
        let mut tab = None;
        self.update(cx, |w| {
            tab = Some(w.open(TabKind::Files(host), name.clone()))
        });
        let Some(tab) = tab else { return };
        self.files_tabs.insert(tab, FilesTab { workspace, host });
        let modals = self.modals.clone();
        let view = cx.new(|cx| FilesView::new(name, start_at, modals, cx));
        let sub = cx.subscribe(
            &view,
            move |this: &mut Shell, _, ev: &FilesEvent, cx| match ev {
                FilesEvent::Reconnect => this.start_files(tab, cx),
                FilesEvent::WantEdit(entry, path) => {
                    this.want_edit(tab, entry.clone(), path.clone(), cx)
                }
                FilesEvent::Edit(file) => this.open_editor(tab, file.clone(), cx),
                FilesEvent::TransferDone => {
                    // The Dashboard's Recent activity: the host only.
                    if let Some(f) = this.files_tabs.get(&tab).copied() {
                        let _ = this.data.read(cx).store().log_activity(
                            Some(f.workspace),
                            Some(f.host),
                            "transfer",
                            None,
                        );
                    }
                }
            },
        );
        self.subscriptions.insert(tab, sub);
        Rc::make_mut(&mut self.content).files.insert(tab, view);
        self.start_files(tab, cx);
    }

    /// Signs the Files tab in (again).
    fn start_files(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let (Some(ft), Some(view)) = (
            self.files_tabs.get(&tab).copied(),
            self.content.files.get(&tab).cloned(),
        ) else {
            return;
        };
        self.set_status(tab, TabStatus::Connecting, cx);
        self.sign_in_files(
            tab,
            ft,
            move |shell, result, cx| match result {
                Ok(fs) => {
                    view.update(cx, |v, cx| v.connected(fs, cx));
                    shell.set_status(tab, TabStatus::Connected, cx);
                }
                Err(text) => {
                    view.update(cx, |v, cx| v.failed(text.clone(), cx));
                    shell.set_status(tab, TabStatus::Disconnected(text), cx);
                }
            },
            cx,
        );
    }

    /// Signs in to a host for its files and hands over the connection, or
    /// why it failed; nothing once `tab` is closed.
    fn sign_in_files(
        &mut self,
        tab: TabId,
        ft: FilesTab,
        done: impl FnOnce(&mut Shell, Result<Rc<dyn opnterm_ui::RemoteFs>, String>, &mut Context<Shell>)
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let plan = match self.plan_for(ft.workspace, ft.host, cx) {
            Ok(p) => p,
            Err(e) => return done(self, Err(e), cx),
        };
        let prompter = Arc::new(GpuiPrompter::new(
            self.prompts.clone(),
            plan.host.name.clone(),
            plan.username_hint.clone(),
        ));
        // For a host that connects from the server, a Files session there
        // first; this computer when it can't (Q8).
        let server = if plan.on_server {
            self.server_route_for_files(&plan, cx)
        } else {
            Ok(None)
        };
        let target = target(
            &plan,
            None,
            opnterm_ui::networks::dialer(self.data.read(cx), &plan),
        );
        let this = cx.weak_entity();
        let verified = prompter.clone();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    // Over a server session, Compress and Extract run their
                    // commands through it.
                    let why = match server {
                        Ok(Some(route)) => match crate::connect::open_files(route).await {
                            Ok((sftp, on)) => {
                                return Ok((sftp, crate::files::Exec::Server(on)));
                            }
                            Err(why) => Some(why),
                        },
                        Ok(None) => None,
                        Err(why) => Some(why),
                    };
                    from_here(&plan, why)?;
                    opnterm_connect::open_sftp(&target, prompter)
                        .await
                        .map(|(sftp, _)| (sftp, crate::files::Exec::Direct))
                },
                move |result, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        save_trusted_key(
                            &shell.data,
                            ft.workspace,
                            verified.take_trusted_keys(),
                            cx,
                        );
                        if shell.workbench.read(cx).tab(tab).is_none() {
                            if let Ok((sftp, _)) = result {
                                cx.global::<Runtime>()
                                    .spawn(async move { sftp.close().await });
                            }
                            return;
                        }
                        match result {
                            Ok((sftp, exec)) => {
                                let fs = Rc::new(crate::files::AppRemoteFs {
                                    sftp: Arc::new(sftp),
                                    exec,
                                    sudo: shell.sudo_password_of(ft),
                                });
                                done(shell, Ok(fs), cx);
                            }
                            Err(e) => done(shell, Err(error_text(&e)), cx),
                        }
                    });
                },
            )
            .detach();
    }

    fn start_remote(&mut self, tab: TabId, size: TermSize, cx: &mut Context<Self>) {
        self.start_remote_as(tab, size, false, cx);
    }

    /// Connects a host tab. `auto`: an automatic reconnect after a lost
    /// connection, which asks nothing (no password, host key or other
    /// question) and reports a failure to the tab, which tries again later
    /// or stops.
    fn start_remote_as(&mut self, tab: TabId, size: TermSize, auto: bool, cx: &mut Context<Self>) {
        if !self.starting.insert(tab) {
            return;
        }
        if auto {
            self.auto_attempts.insert(tab);
        } else {
            self.auto_attempts.remove(&tab);
        }
        self.set_status(tab, TabStatus::Connecting, cx);
        let plan = match self.plan(tab, cx) {
            Ok(p) => self.plan_for_tab(tab, p),
            Err(e) => {
                self.starting.remove(&tab);
                // A locked vault or a deleted host: trying again by itself
                // would not help.
                self.auto_attempts.remove(&tab);
                self.remote_failed(tab, None, e, cx);
                return;
            }
        };
        if let Some(ht) = self.host_tabs.get_mut(&tab) {
            ht.connection = Some(connection_line(&plan, &plan.via()));
        }
        if plan.host.protocol == Protocol::Serial {
            self.start_serial(tab, plan, cx);
            return;
        }
        let session = self.tmux_session(tab, &plan);
        let prompter = Arc::new(GpuiPrompter::new(
            self.prompts.clone(),
            plan.host.name.clone(),
            plan.username_hint.clone(),
        ));
        let prompter = if auto {
            Arc::new(prompter.unattended())
        } else {
            prompter
        };
        // A host's forwards run in one place: a second tab to it, or a tab
        // to a host running as a tunnel, would find their ports taken, so
        // it starts none and says where they run.
        let owner = self.forwards_owner(plan.host.id, tab);
        // Forwards switched off never start, so they do not count here.
        let on = opnterm_core::forward::PortForward::active(&plan.host.settings.forwards);
        let configured = if plan.host.protocol == Protocol::Ssh {
            on.as_slice()
        } else {
            &[]
        };
        let in_tunnel = !configured.is_empty() && self.tunnels.holds(plan.host.id);
        if in_tunnel {
            self.tunnels.deferring_tabs.insert(tab);
        } else {
            self.tunnels.deferring_tabs.remove(&tab);
        }
        match owner {
            Some(o) if !configured.is_empty() => {
                self.forwards_elsewhere.insert(tab, o);
            }
            _ => {
                self.forwards_elsewhere.remove(&tab);
            }
        }
        let server = self.server_route(tab, &plan, session.as_deref(), cx);
        self.server_tabs.direct_once.remove(&tab);
        let forwards = forwards_to_start(configured, owner.is_some() || in_tunnel);
        let dialer = opnterm_ui::networks::dialer(self.data.read(cx), &plan);
        let mut target = with_forwards(target(&plan, session.as_deref(), dialer), forwards);
        if let (Some(run), opnterm_connect::Target::Remote { command, .. }) = (
            self.host_tabs.get(&tab).and_then(|h| h.run.clone()),
            &mut target,
        ) {
            *command = Some(run);
        }
        // The network it was set to use was deleted: it connects directly,
        // and the tab says why.
        let network_deleted = matches!(plan.network, opnterm_state::NetworkPlan::Deleted);
        // A terminal on the server fills the host's own sudo password
        // (#103); the login password stays on the server.
        let server_sudo = plan
            .host
            .settings
            .about
            .sudo_password
            .clone()
            .filter(|_| plan.sudo_autofill || plan.settings.su_autofill.value);
        let this = cx.weak_entity();
        let verified = prompter.clone();
        let asked = plan.clone();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    // The server first, for a host that connects from it;
                    // this computer when it can't (Q8), saying why.
                    let note = match server {
                        Ok(None) => None,
                        Err(why) => Some(why),
                        Ok(Some(route)) => match (
                            (route.client.clone(), route.shared.clone()),
                            route.open(size).await,
                        ) {
                            (exec, Ok((id, session))) => {
                                let opened = Opened {
                                    session,
                                    new_known_host: None,
                                    sudo_password: server_sudo,
                                    forwards: None,
                                    network: None,
                                    connection: None,
                                };
                                return (Ok(opened), Some((id, exec)), None);
                            }
                            // At the limit the tab stops and lists the
                            // sessions to end one (#116).
                            (_, Err(RouteError::AtLimit(why))) => {
                                return (Err(ConnectError::Io(why.clone())), None, Some(why));
                            }
                            (_, Err(RouteError::Unavailable(why))) => Some(why),
                            // Nothing to say: it connects by itself.
                            (_, Err(RouteError::Direct)) => None,
                        },
                    };
                    if let Err(e) = from_here(&asked, note.clone()) {
                        return (Err(e), None, None);
                    }
                    let opened = opnterm_connect::open(&target, size, prompter).await;
                    let opened = opened.map(|mut o| {
                        if let Some(why) = note {
                            o.session =
                                with_note(o.session, opnterm_sync::server_run::fallback_note(&why));
                        }
                        if network_deleted {
                            o.session = with_note(
                                o.session,
                                opnterm_core::network::NetworkRoute::DELETED_NOTICE.to_string(),
                            );
                        }
                        o
                    });
                    (opened, None, None)
                },
                move |(result, server, at_limit), cx| {
                    let trusted = verified.take_trusted_keys();
                    let _ = this.update(cx, |shell, cx| {
                        let (server, exec) = match server {
                            Some((id, exec)) => (Some(id), Some(exec)),
                            None => (None, None),
                        };
                        if let Some(ht) = shell.host_tabs.get_mut(&tab) {
                            ht.server = server;
                            ht.server_exec = exec;
                        }
                        shell.update(cx, |w| w.set_on_server(tab, server.is_some()));
                        if let Some(why) = at_limit {
                            // Not tried again by itself: the banner waits.
                            shell.auto_attempts.remove(&tab);
                            shell.remote_ready(tab, plan.clone(), result, trusted, cx);
                            shell.at_limit(tab, &plan, why, cx);
                        } else {
                            shell.remote_ready(tab, plan, result, trusted, cx)
                        }
                    });
                },
            )
            .detach();
    }

    /// A route to open a Files session for `plan`'s host on the server.
    fn server_route_for_files(
        &self,
        plan: &ConnectPlan,
        cx: &mut Context<Self>,
    ) -> Result<Option<ServerRoute>, String> {
        if self.is_quick(plan) {
            return Ok(None);
        }
        self.route_with(plan, None, None, None, None, cx).map(Some)
    }

    /// A quick-connect host: it isn't saved, so the server doesn't have it.
    fn is_quick(&self, plan: &ConnectPlan) -> bool {
        self.quick_hosts.contains_key(&plan.host.id)
    }

    fn route_with(
        &self,
        plan: &ConnectPlan,
        off: Option<String>,
        command: Option<String>,
        attached: Option<uuid::Uuid>,
        approval: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> Result<ServerRoute, String> {
        let ws = plan.host.workspace;
        let Some((client, shared)) = opnterm_ui::ServerSessions::live_for(&self.data, ws, cx)
        else {
            return Err("this workspace isn\u{2019}t signed in to its server".into());
        };
        Ok(ServerRoute {
            client,
            shared,
            host: plan.host.id.0,
            off,
            // The server says no to a terminal on a host with forwards:
            // they run on this computer.
            no_forwards: false,
            unsent: opnterm_ui::sync_runner::send_changes(&self.data, ws, cx),
            command,
            attached,
            approval,
        })
    }

    /// How tab `tab` reaches its host through the server: `Ok(None)` when
    /// it doesn't (the host connects from this computer, and no session to
    /// attach to again), `Err` why it can't now.
    fn server_route(
        &self,
        tab: TabId,
        plan: &ConnectPlan,
        tmux: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<Option<ServerRoute>, String> {
        // "Connect from this device" at the session limit (#116).
        if self.server_tabs.direct_once.contains(&tab) {
            return Ok(None);
        }
        let attached = self.host_tabs.get(&tab).and_then(|h| h.server);
        let on = plan.terminal_on_server();
        if (!on && attached.is_none()) || self.is_quick(plan) {
            return Ok(None);
        }
        let off = (!on).then(|| "this host connects from this device".to_string());
        let run = self.host_tabs.get(&tab).and_then(|h| h.run.clone());
        let command = match (plan.host.protocol, tmux) {
            _ if run.is_some() => run,
            (Protocol::Ssh, Some(s)) => Some(opnterm_state::tmux_command(s)),
            _ => None,
        };
        let approval = self
            .host_tabs
            .get(&tab)
            .and_then(|h| h.approval.first().copied());
        self.route_with(plan, off, command, attached, approval, cx)
            .map(Some)
    }

    /// The tmux session for a host tab when "Start in tmux" is on: the one
    /// it used before, else a new name no other open tab uses.
    fn tmux_session(&mut self, tab: TabId, plan: &ConnectPlan) -> Option<String> {
        if plan.host.protocol != Protocol::Ssh
            || self.host_tabs.get(&tab).is_some_and(|h| h.run.is_some())
        {
            return None;
        }
        // A tab opened from the tmux browser keeps its session.
        if let Some(s) = self.host_tabs.get(&tab).and_then(|h| h.tmux.clone())
            && !plan.tmux
        {
            return Some(s);
        }
        if !plan.tmux {
            if let Some(ht) = self.host_tabs.get_mut(&tab) {
                ht.tmux = None;
            }
            return None;
        }
        if let Some(s) = self.host_tabs.get(&tab).and_then(|h| h.tmux.clone()) {
            return Some(s);
        }
        let taken: Vec<String> = self
            .host_tabs
            .values()
            .filter_map(|h| h.tmux.clone())
            .collect();
        let refs: Vec<&str> = taken.iter().map(String::as_str).collect();
        let name = opnterm_state::tmux_session_name(&plan.host.name, &refs);
        if let Some(ht) = self.host_tabs.get_mut(&tab) {
            ht.tmux = Some(name.clone());
        }
        Some(name)
    }

    fn remote_ready(
        &mut self,
        tab: TabId,
        plan: ConnectPlan,
        result: Result<Opened, ConnectError>,
        trusted: Vec<KnownHostEntry>,
        cx: &mut Context<Self>,
    ) {
        self.starting.remove(&tab);
        let auto = self.auto_attempts.remove(&tab);
        // Saved whether or not signing in worked, and even if the tab was
        // closed meanwhile: the handshake proved the server holds this key.
        save_trusted_key(&self.data.clone(), plan.host.workspace, trusted, cx);
        if self.workbench.read(cx).tab(tab).is_none() {
            return; // closed meanwhile; dropping the session ends it
        }
        let opened = match result {
            Ok(o) => o,
            Err(e) if auto && self.content.terminals.contains_key(&tab) => {
                let keep = opnterm_connect::worth_retrying(&e);
                let text = auto_retry_text(&e);
                if let Some(view) = self.content.terminals.get(&tab).cloned() {
                    view.update(cx, |v, cx| v.retry_failed(text.clone(), keep, cx));
                }
                self.set_status(tab, TabStatus::Disconnected(text), cx);
                if let Some((expected, got)) = mismatch_of(&e) {
                    self.host_key_changed(tab, &plan, expected, got, cx);
                }
                cx.notify();
                return;
            }
            Err(e) => {
                self.remote_failed(tab, Some(&plan), error_text(&e), cx);
                if let Some((expected, got)) = mismatch_of(&e) {
                    self.host_key_changed(tab, &plan, expected, got, cx);
                }
                return;
            }
        };
        Rc::make_mut(&mut self.content).messages.remove(&tab);
        // The way it actually went: "Only when away" may have connected
        // directly.
        if let Some(ht) = self.host_tabs.get_mut(&tab) {
            let via = plan.via_used(opened.network.is_some());
            ht.connection = Some(connection_line(&plan, &via));
        }
        if let Some(watch) = opened.forwards.clone() {
            self.watch_forwards(tab, plan.host.id, watch, cx);
        }
        let in_tmux = self.host_tabs.get(&tab).is_some_and(|h| h.tmux.is_some());
        // The tab's own connection, or the server's session (#115).
        let on_server = self.host_tabs.get(&tab).and_then(|h| {
            let (client, shared) = h.server_exec.clone()?;
            Some(Rc::new(crate::host_stats::ServerExec {
                client,
                shared,
                session: h.server?,
            }) as Rc<dyn opnterm_ui::RemoteExec>)
        });
        let exec = opened
            .connection
            .map(|connection| {
                Rc::new(crate::host_stats::TabExec { connection }) as Rc<dyn opnterm_ui::RemoteExec>
            })
            .or(on_server);
        if let Some(view) = self.content.terminals.get(&tab).cloned() {
            // Reconnect (or first success after a failed attempt): apply
            // the host's current settings, including starting a log.
            // A log the user stopped stays off; one they started stays on.
            let (has, stopped) = {
                let v = view.read(cx);
                (v.has_log(), v.log_stopped_by_user())
            };
            let action = log_action(plan.log_session && !stopped, has);
            let log = match action {
                LogAction::Start => start_log(&plan, self.prefs.log_timestamps),
                _ => None,
            };
            view.update(cx, |v, cx| {
                if action == LogAction::Start {
                    v.set_log(log);
                }
                v.set_log_name(&plan.host.name);
                v.set_scrollback(plan.scrollback);
                v.set_base_font(plan.font_size, cx);
                v.set_terminal_theme(plan.host.settings.about.terminal_theme.clone(), cx);
                v.set_files_here(plan.host.protocol == Protocol::Ssh);
                v.set_is_port(plan.host.protocol == Protocol::Serial);
                v.set_device(plan.settings.device_profile.value.clone(), cx);
                v.set_in_tmux(in_tmux, cx);
                v.set_sudo_password(opened.sudo_password, cx);
                v.set_remote_exec(exec);
                v.set_behaviour(behaviour(&plan), cx);
                v.attach(opened.session, cx);
            });
        } else {
            let log = if plan.log_session {
                start_log(&plan, self.prefs.log_timestamps)
            } else {
                None
            };
            let view =
                TerminalView::new(opened.session, plan.scrollback, log, self.prefs.clone(), cx);
            let sudo = opened.sudo_password;
            view.update(cx, |v, cx| {
                v.set_log_name(&plan.host.name);
                v.set_sudo_password(sudo, cx);
                v.set_behaviour(behaviour(&plan), cx);
                v.set_base_font(plan.font_size, cx);
                v.set_terminal_theme(plan.host.settings.about.terminal_theme.clone(), cx);
                v.set_files_here(plan.host.protocol == Protocol::Ssh);
                v.set_is_port(plan.host.protocol == Protocol::Serial);
                v.set_device(plan.settings.device_profile.value.clone(), cx);
                v.set_in_tmux(in_tmux, cx);
                v.set_remote_exec(exec);
            });
            self.add_view(tab, view, cx);
        }
        self.set_status(tab, TabStatus::Connected, cx);
        cx.notify();
    }

    fn remote_failed(
        &mut self,
        tab: TabId,
        plan: Option<&ConnectPlan>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        // Not typed into a later reconnect.
        self.pending_quick.remove(&tab);
        self.pending_nmap.remove(&tab);
        Rc::make_mut(&mut self.content).messages.remove(&tab);
        if let Some(view) = self.content.terminals.get(&tab).cloned() {
            view.update(cx, |v, cx| v.show_error(text.clone(), cx));
        } else {
            let scrollback = plan.map_or(self.prefs.scrollback, |p| p.scrollback);
            let view =
                TerminalView::disconnected(text.clone(), scrollback, None, self.prefs.clone(), cx);
            if let Some(p) = plan {
                view.update(cx, |v, cx| {
                    v.set_base_font(p.font_size, cx);
                    v.set_terminal_theme(p.host.settings.about.terminal_theme.clone(), cx);
                });
            }
            self.add_view(tab, view, cx);
        }
        self.set_status(tab, TabStatus::Disconnected(text), cx);
        cx.notify();
    }

    /// The saved host key differs: a red warning; "Replace saved key"
    /// (after a second confirmation) stores the new key and reconnects.
    fn host_key_changed(
        &mut self,
        tab: TabId,
        plan: &ConnectPlan,
        expected: String,
        got: String,
        cx: &mut Context<Self>,
    ) {
        let Some(ht) = self.host_tabs.get(&tab).cloned() else {
            return;
        };
        let host = plan.host.address.clone();
        let port = plan.host.effective_port().unwrap_or(22);
        let (data, this) = (self.data.clone(), cx.weak_entity());
        let (h, e, g) = (host.clone(), expected.clone(), got.clone());
        let view = cx.new(|cx| {
            HostKeyChangedDialog::new(
                host,
                port,
                expected,
                got,
                move |cx| {
                    let known = data
                        .read(cx)
                        .snapshot(ht.workspace)
                        .ok_or("The workspace is locked.")?
                        .known_hosts
                        .clone();
                    let entry = mismatch_replacement(&known, &h, port, &e, &g)
                        .ok_or("The saved key is no longer there.")?;
                    data.update(cx, |d, cx| {
                        let r = d.save_known_host(ht.workspace, &entry);
                        cx.notify();
                        r
                    })
                    .map_err(|e| format!("Could not save the key: {e}"))?;
                    let _ = this.update(cx, |shell, cx| {
                        let size = shell
                            .content
                            .terminals
                            .get(&tab)
                            .map_or(INITIAL_SIZE, |v| v.read(cx).size());
                        shell.start_remote(tab, size, cx);
                    });
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn add_view(&mut self, tab: TabId, view: Entity<TerminalView>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(&view, move |this: &mut Shell, view, ev, cx| {
            this.terminal_event(tab, &view, ev, cx);
        });
        self.subscriptions.insert(tab, sub);
        Rc::make_mut(&mut self.content).terminals.insert(tab, view);
        // The new view takes the keyboard if its tab is active.
        self.focused_tab = None;
    }

    fn set_status(&mut self, tab: TabId, status: TabStatus, cx: &mut Context<Self>) {
        let (was_connected, changed) = self.workbench.update(cx, |w, cx| {
            let before = w.tab(tab).map(|t| t.status.clone());
            let changed = before.as_ref().is_some_and(|s| *s != status);
            if changed {
                w.set_status(tab, status.clone());
                cx.notify();
            }
            (before == Some(TabStatus::Connected), changed)
        });
        // The Dashboard's Recent activity (device-local): the host by id,
        // never a name, address or error text.
        let target = self
            .host_tabs
            .get(&tab)
            .map(|h| (h.workspace, h.host, None))
            .or_else(|| {
                self.files_tabs
                    .get(&tab)
                    .map(|f| (f.workspace, f.host, Some("Files")))
            });
        if status == TabStatus::Connected && target.is_some() {
            self.connected_tabs.insert(tab);
            self.type_waiting(tab, cx);
            // An approved opening (#110) is used: say so once.
            if let Some(h) = self.host_tabs.get_mut(&tab)
                && !h.approval.is_empty()
            {
                let (ws, ids) = (h.workspace, std::mem::take(&mut h.approval));
                opnterm_ui::approvals::ran(&self.data.clone(), ws, &ids, cx);
            }
        } else {
            self.connected_tabs.remove(&tab);
        }
        if let (true, Some((ws, host, detail))) = (changed, target) {
            let kind = match status {
                TabStatus::Connected => Some("connected"),
                TabStatus::Disconnected(_) if was_connected => Some("disconnected"),
                _ => None,
            };
            if let Some(kind) = kind {
                let _ = self
                    .data
                    .read(cx)
                    .store()
                    .log_activity(Some(ws), Some(host), kind, detail);
            }
        }
    }

    /// Keeps the keyboard on the active tab's page: its terminal, or the
    /// page itself. It moves there when the active tab changes, and comes
    /// back when a click (a toolbar button, a pane header, the gap between
    /// panes) left it on the window, where typing goes nowhere (#132).
    /// Text fields outside the page (the drawer's search, say) keep it.
    fn focus_active_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_page_focus(cx);
        if self.modals.read(cx).is_open() {
            return;
        }
        let active = self.workbench.read(cx).active_tab();
        let page = active
            .and_then(|t| self.content.page_focus.get(&t))
            .cloned();
        let target = active
            .and_then(|t| self.content.view_focus(t, self.workbench.read(cx), cx))
            .or_else(|| page.clone())
            .unwrap_or_else(|| self.focus.clone());
        let focused = window.focused(cx);
        let at = match &focused {
            None => KeyboardAt::Nowhere,
            Some(f) if *f == self.focus || Some(f) == page.as_ref() => KeyboardAt::Nowhere,
            Some(f) if page.as_ref().is_some_and(|p| p.contains(f, window)) => KeyboardAt::InPage,
            Some(_) => KeyboardAt::Elsewhere,
        };
        let back = std::mem::take(&mut self.refocus);
        if moves_to_page(back || active != self.focused_tab, at) {
            target.focus(window, cx);
        }
        self.focused_tab = active;
    }

    /// Every tab has a focus handle for its page, made here.
    fn refresh_page_focus(&mut self, cx: &mut Context<Self>) {
        let tabs: HashSet<TabId> = self.workbench.read(cx).tabs().map(|t| t.id).collect();
        let have = &self.content.page_focus;
        if have.len() == tabs.len() && tabs.iter().all(|t| have.contains_key(t)) {
            return;
        }
        let have = &mut Rc::make_mut(&mut self.content).page_focus;
        have.retain(|t, _| tabs.contains(t));
        for t in tabs {
            have.entry(t).or_insert_with(|| cx.focus_handle());
        }
    }

    /// Asks whether to hand an account's workspaces to its server (#131),
    /// or to follow a server that went back, or shows an invitation, once no
    /// other dialog is open.
    fn ask_hand_over(&mut self, cx: &mut Context<Self>) {
        if self.modals.read(cx).is_open() {
            return;
        }
        if let Some((a, fp)) = opnterm_ui::sync_runner::SyncRunner::hand_over_question(cx) {
            let data = self.data.clone();
            let view = cx.new(|cx| HandOverDialog::new(data, a, fp, cx));
            self.modals.update(cx, |m, cx| m.show(view, cx));
        } else if let Some((a, at)) = opnterm_ui::sync_runner::SyncRunner::went_back_question(cx) {
            let data = self.data.clone();
            let view = cx.new(|cx| WentBackDialog::new(data, a, at, cx));
            self.modals.update(cx, |m, cx| m.show(view, cx));
        } else if let Some((a, i)) = opnterm_ui::members::next_invitation(&self.data, cx) {
            let data = self.data.clone();
            let view = cx.new(|cx| InvitationDialog::new(data, a, i, cx));
            self.modals.update(cx, |m, cx| m.show(view, cx));
        }
    }

    /// A workspace is gone: its hosts' tabs close and their tunnels stop
    /// (they would point at hosts that no longer exist).
    fn workspace_removed(
        &mut self,
        hosts: &[HostId],
        notice: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let tabs: Vec<_> = self
            .workbench
            .read(cx)
            .tabs()
            .filter(|t| match t.kind {
                TabKind::Host(h)
                | TabKind::Files(h)
                | TabKind::Tmux(h)
                | TabKind::Services(h)
                | TabKind::Docker(h)
                | TabKind::Metrics(h) => hosts.contains(&h),
                // Unsaved changes stay, to copy from.
                TabKind::Editor(h) => hosts.contains(&h) && !t.unsaved,
                TabKind::Local
                | TabKind::Choose
                | TabKind::Dashboard
                | TabKind::Discovery
                | TabKind::Nmap
                | TabKind::Server
                | TabKind::Scripts
                | TabKind::Credentials
                | TabKind::Settings
                | TabKind::Runs => false,
            })
            .map(|t| t.id)
            .collect();
        self.update(cx, |w| {
            for t in tabs {
                w.close(t);
            }
        });
        for h in hosts {
            self.stop_tunnel(*h, cx);
        }
        if notice.is_some() {
            self.sidebar.update(cx, |s, cx| s.set_notice(notice, cx));
        }
    }

    fn update(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workbench)) {
        let moved = self.workbench.update(cx, |w, cx| {
            let before = w.active_tab();
            f(w);
            cx.notify();
            w.active_tab() != before
        });
        if moved {
            self.page_opens(cx);
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focus_active_page(window, cx);
        self.refresh_tool_strips(cx);
        let theme = Theme::get(cx).clone();
        let status = self.status(cx);
        let commands = self.commands_shown(cx);
        let commands_over = commands && AppSettings::get(cx).commands_over;
        let (room_right, room_down) = {
            let w = self.workbench.read(cx);
            (
                w.has_room(w.focused(), SplitDir::Horizontal),
                w.has_room(w.focused(), SplitDir::Vertical),
            )
        };
        let rail_active = self.rail_active(cx);
        self.rail.update(cx, |r, _| r.set_active(rail_active));
        let picker = self
            .sidebar
            .update(cx, |s, cx| s.workspace_picker(&theme, cx));
        let traffic = self
            .workbench
            .read(cx)
            .active_tab()
            .and_then(|t| self.content.terminals.get(&t))
            .map(|v| v.read(cx).throughput())
            .unwrap_or_default();
        if commands {
            self.sync_snippets(cx);
        }
        let installable = self.installable();
        let banner = (self.update.clone())
            .filter(|_| !self.banner_closed)
            .map(|u| update_banner(u, &self.update_phase, installable, &theme, cx));
        // Only while that tab is in front.
        let save_offer = self
            .save_offer
            .filter(|t| self.workbench.read(cx).active_tab() == Some(*t))
            .map(|_| save_offer_banner(&theme, cx));
        let root = div()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                this.touch();
                opnterm_ui::tips::key_pressed(e, window, cx);
                if e.keystroke.key == "escape" && opnterm_ui::close_tab_menus(cx) {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if !this.commands_escape(e, window, cx) {
                    this.drawer_escape(e, window, cx);
                }
            }))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.touch()))
            .on_action(cx.listener(|this, _: &LockVault, _, cx| this.lock(false, cx)))
            .on_action(cx.listener(|this, _: &opnterm_ui::AddWorkspace, _, cx| {
                this.show_add_workspace(false, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.open_settings(None, cx);
            }))
            .on_action(
                cx.listener(|this, _: &opnterm_ui::AttachServerSession, _, cx| {
                    this.attach_server_session(cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &CheckForUpdates, _, cx| this.run_update_check(true, cx)),
            )
            // Settings > Update now (the banner calls start_update itself).
            .on_action(cx.listener(|this, _: &InstallUpdate, _, cx| this.start_update(cx)))
            .on_action(cx.listener(|this, _: &opnterm_ui::UndoUpdate, _, cx| this.undo_update(cx)))
            .on_action(cx.listener(|this, _: &ImportHosts, _, cx| {
                this.sidebar.update(cx, |s, cx| s.import_current(cx));
            }))
            .on_action(cx.listener(|this, _: &opnterm_ui::ExportWorkspace, _, cx| {
                this.sidebar.update(cx, |s, cx| s.export_current(cx));
            }))
            .on_action(cx.listener(|this, _: &opnterm_ui::BackUpOpnTerm, _, cx| {
                opnterm_ui::open_backup(&this.data, &this.modals, cx);
            }))
            .on_action(
                cx.listener(|this, _: &opnterm_ui::RestoreFromBackup, _, cx| {
                    this.show_restore(cx);
                }),
            )
            .on_action(cx.listener(|this, _: &OpenFilesHere, _, cx| {
                if let Some(tab) = this.workbench.read(cx).active_tab() {
                    this.open_files_here(tab, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &opnterm_ui::OpenTmuxSessions, _, cx| {
                    let tab = this.workbench.read(cx).active_tab();
                    let host = tab.and_then(|t| {
                        this.host_tabs
                            .get(&t)
                            .map(|h| (h.workspace, h.host))
                            .or_else(|| this.files_tabs.get(&t).map(|f| (f.workspace, f.host)))
                    });
                    if let Some((w, h)) = host {
                        this.open_tmux(w, h, cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &opnterm_ui::OpenDockerTool, _, cx| {
                let tab = this.workbench.read(cx).active_tab();
                let host = tab.and_then(|t| {
                    this.host_tabs
                        .get(&t)
                        .map(|h| (h.workspace, h.host))
                        .or_else(|| this.files_tabs.get(&t).map(|f| (f.workspace, f.host)))
                        .or_else(|| this.tmux_tabs.get(&t).map(|f| (f.workspace, f.host)))
                });
                if let Some((w, h)) = host {
                    this.open_docker(w, h, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &opnterm_ui::OpenServicesTool, _, cx| {
                    let tab = this.workbench.read(cx).active_tab();
                    let host = tab.and_then(|t| {
                        this.host_tabs
                            .get(&t)
                            .map(|h| (h.workspace, h.host))
                            .or_else(|| this.files_tabs.get(&t).map(|f| (f.workspace, f.host)))
                            .or_else(|| this.tmux_tabs.get(&t).map(|f| (f.workspace, f.host)))
                    });
                    if let Some((w, h)) = host {
                        this.open_services(w, h, cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &opnterm_ui::ToggleSidebar, _, cx| {
                this.drawer.toggle();
                this.keep_drawer(cx);
                this.refocus |= !this.drawer.open;
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &opnterm_ui::ManageWorkspaces, _, cx| {
                    this.open_settings(Some(SettingsPage::Workspaces), cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleSnippets, _, cx| this.toggle_commands(cx)))
            .on_action(cx.listener(|this, _: &ScanNetwork, _, cx| {
                this.sidebar.update(cx, |s, cx| s.scan_current(cx));
            }))
            .on_action(cx.listener(|this, _: &opnterm_ui::ImportSshConfig, _, cx| {
                this.sidebar
                    .update(cx, |s, cx| s.import_ssh_config_current(cx));
            }))
            .on_action(cx.listener(|this, _: &FocusHostSearch, _, cx| {
                this.show_palette(cx);
            }))
            .on_action(cx.listener(|this, _: &opnterm_ui::SwitchAccount, _, cx| {
                this.sidebar.update(cx, |s, cx| s.toggle_scope_menu(cx));
            }))
            .key_context("Workbench")
            .on_action(cx.listener(|this, _: &opnterm_ui::OpenDiscovery, _, cx| {
                this.open_discovery(None, cx);
            }))
            .on_action(cx.listener(|this, _: &opnterm_ui::OpenNmap, _, cx| {
                this.open_nmap(None, cx);
            }))
            .on_action(
                cx.listener(|this, _: &opnterm_ui::OpenSerialConsole, _, cx| {
                    this.show_serial_ports(cx);
                }),
            )
            .on_action(cx.listener(|this, _: &opnterm_ui::OpenServer, _, cx| {
                this.open_server(cx);
            }))
            .on_action(cx.listener(|this, _: &opnterm_ui::OpenScripts, _, cx| {
                this.open_scripts(cx);
            }))
            .on_action(cx.listener(|this, _: &opnterm_ui::OpenRuns, _, cx| {
                this.open_runs(cx);
            }))
            .on_action(cx.listener(|this, _: &opnterm_ui::NewHostHere, _, cx| {
                // The shortcut works everywhere, but not over a dialog.
                if this.modals.read(cx).is_open() {
                    return;
                }
                this.sidebar.update(cx, |s, cx| s.new_host_current(cx));
            }))
            .on_action(
                cx.listener(|this, _: &opnterm_ui::ImportSshConfigHere, _, cx| {
                    this.sidebar
                        .update(cx, |s, cx| s.import_ssh_config_current(cx));
                }),
            )
            .on_action(cx.listener(|this, _: &opnterm_ui::SaveTabAsHost, _, cx| {
                this.save_tab_as_host(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenDashboard, _, cx| {
                this.page_opens(cx);
                this.update(cx, |w| {
                    w.open_dashboard();
                });
            }))
            .on_action(cx.listener(|this, _: &NewLocalTab, _, cx| {
                this.update(cx, |w| {
                    w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
                });
            }))
            .on_action(cx.listener(|this, a: &opnterm_ui::OnTab, _, cx| {
                this.on_tab(a.0, a.1, cx);
            }))
            .on_action(cx.listener(|this, _: &opnterm_ui::ReopenTab, _, cx| {
                this.reopen_tab(cx);
            }))
            .on_action(cx.listener(|this, a: &opnterm_ui::PickNewTab, _, cx| {
                this.pick_new_tab(gpui::point(px(a.0), px(a.1)), cx);
            }))
            .on_action(
                cx.listener(|this, _: &opnterm_ui::CloseTabChoosing, _, cx| {
                    if let Some((tab, end)) = opnterm_ui::server_close::CloseChoice::take(cx) {
                        this.close_tab_choosing(tab, end, cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                // A tab with running forwards asks first.
                this.update(cx, Workbench::request_close_active);
            }))
            .on_action(cx.listener(|this, _: &ShowForwards, _, cx| {
                this.show_forwards(cx);
            }))
            .on_action(cx.listener(|this, _: &ShowTunnels, _, cx| {
                this.show_tunnels(cx);
            }))
            .on_action(cx.listener(|this, _: &ShowNetworks, _, cx| {
                this.open_settings(Some(SettingsPage::Networks), cx);
            }))
            // Quitting asks first while forwards run.
            .on_action(cx.listener(|this, _: &Quit, _, cx| {
                this.request_quit(cx);
            }))
            // At four panes, or without room, the split commands are not
            // available: the menu items grey out and the shortcuts do
            // nothing.
            .when(room_right, |d| {
                d.on_action(cx.listener(|this, _: &SplitRight, _, cx| {
                    this.split_choosing(SplitDir::Horizontal, cx);
                }))
            })
            .when(room_down, |d| {
                d.on_action(cx.listener(|this, _: &SplitDown, _, cx| {
                    this.split_choosing(SplitDir::Vertical, cx);
                }))
            })
            // Between panes: with one pane there is nowhere to go.
            .when(self.workbench.read(cx).pane_count() > 1, |d| {
                d.on_action(cx.listener(|this, _: &opnterm_ui::FocusPaneLeft, _, cx| {
                    this.focus_side(Side::Left, cx);
                }))
                .on_action(cx.listener(|this, _: &opnterm_ui::FocusPaneRight, _, cx| {
                    this.focus_side(Side::Right, cx);
                }))
                .on_action(cx.listener(|this, _: &opnterm_ui::FocusPaneAbove, _, cx| {
                    this.focus_side(Side::Up, cx);
                }))
                .on_action(cx.listener(|this, _: &opnterm_ui::FocusPaneBelow, _, cx| {
                    this.focus_side(Side::Down, cx);
                }))
                .on_action(cx.listener(|this, _: &opnterm_ui::ToggleFullPane, _, cx| {
                    this.update(cx, Workbench::toggle_full);
                }))
                .on_action(cx.listener(
                    |this, _: &opnterm_ui::ToggleSharedKeyboard, _, cx| {
                        this.update(cx, opnterm_ui::toggle_shared);
                    },
                ))
            })
            .on_action(cx.listener(|this, go: &opnterm_ui::GoToTab, _, cx| {
                let n = go.0;
                this.update(cx, |w| {
                    w.activate_nth(n);
                });
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| {
                this.update(cx, |w| w.cycle(false));
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| {
                this.update(cx, |w| w.cycle(true));
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(theme.ui_size)
            .child(opnterm_ui::tips::watch())
            .child(TitleBar::new(picker))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(self.rail.clone())
                    // Pinned, the host drawer has its own column.
                    .when(self.drawer.open && self.drawer.pinned, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .w(px(DRAWER))
                                .h_full()
                                .child(self.sidebar.clone()),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .size_full()
                                    // A click in the tabs, panes or status
                                    // bar (not under the drawer) closes the
                                    // drawer; the click still goes through.
                                    .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                                        if this.drawer.open && !this.drawer.pinned {
                                            this.drawer.on_terminal_focus();
                                            cx.notify();
                                        }
                                        this.commands_click_outside(cx);
                                    }))
                                    .child(opnterm_ui::titlebar::tab_row(
                                        self.workbench.clone(),
                                        &theme,
                                    ))
                                    .children(banner)
                                    .children(save_offer)
                                    .child(div().flex().flex_1().min_h_0().child(PaneView::new(
                                        self.workbench.clone(),
                                        self.content.clone(),
                                    )))
                                    .child(skinned_status_bar(status.as_ref(), &traffic, &theme)),
                            )
                            // The host drawer, not pinned: over the tabs and
                            // panes, which keep their size.
                            .when(self.drawer.open && !self.drawer.pinned, |d| {
                                d.child(
                                    div()
                                        .id("host-drawer")
                                        .occlude()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left_0()
                                        .w(px(DRAWER))
                                        .shadow_lg()
                                        .child(self.sidebar.clone()),
                                )
                            })
                            // The Commands panel over the terminals, which
                            // keep their size (#123).
                            .when(commands_over, |d| {
                                d.child(
                                    div()
                                        .id("commands-over")
                                        .occlude()
                                        .absolute()
                                        .top(px(opnterm_ui::titlebar::TAB_ROW))
                                        .bottom_0()
                                        .right_0()
                                        .shadow_lg()
                                        .child(self.snippets.clone()),
                                )
                            }),
                    )
                    .when(commands && !commands_over, |d| {
                        d.child(self.snippets.clone())
                    }),
            )
            .children(opnterm_ui::chrome::frame_overlay(&theme))
            .child(self.toast.clone())
            .children(self.serial_card())
            .child(self.modals.clone())
            .children(self.unlock_overlay.clone());
        opnterm_ui::chrome::window_frame(root, &theme)
    }
}

/// The update banner: "OpnTerm 0.2.0 is available. Update now · View
/// release", then the download and install progress, or why it failed.
/// "Update now" shows where this copy can be updated from inside OpnTerm
/// (`installable`).
fn update_banner(
    u: UpdateInfo,
    phase: &UpdatePhase,
    installable: bool,
    theme: &Theme,
    cx: &mut Context<Shell>,
) -> gpui::Div {
    let url = u.url.clone();
    let busy = matches!(
        phase,
        UpdatePhase::Downloading(_) | UpdatePhase::Installing | UpdatePhase::Restarting
    );
    let failed = matches!(phase, UpdatePhase::Failed(_));
    let primary = match phase {
        _ if busy || !installable => None,
        UpdatePhase::Ready { on_quit: true } => Some("Restart now"),
        UpdatePhase::Ready { on_quit: false } => Some("Install now"),
        UpdatePhase::Failed(_) => Some("Try again"),
        _ => Some("Update now"),
    };
    let link = |id: &'static str, label: &'static str| {
        div()
            .id(id)
            .flex_shrink_0()
            .text_color(theme.accent)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .cursor_pointer()
            .child(label)
    };
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(12.0))
        .h(px(32.0))
        .px(px(14.0))
        .bg(if failed {
            theme.danger_bg
        } else {
            theme.accent_soft
        })
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .when(failed, |d| d.text_color(theme.danger))
                .child(banner_text(&u.version, phase)),
        )
        .when_some(primary, |d, label| {
            d.child(
                link("update-now", label)
                    .on_click(cx.listener(|this, _, _, cx| this.start_update(cx))),
            )
        })
        .when(!busy, |d| {
            d.child(
                link("update-link", "View release")
                    .font_weight(gpui::FontWeight::NORMAL)
                    .on_click(move |_, _, cx| opnterm_ui::open_link(&url, cx)),
            )
        })
        .child(div().flex_1())
        .when(!busy, |d| {
            d.child(
                div()
                    .id("update-close")
                    .text_color(theme.text_muted)
                    .cursor_pointer()
                    .child("\u{2715}")
                    // Later: the update stays in Settings (and a prepared
                    // macOS update still installs when OpnTerm quits).
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.banner_closed = true;
                        cx.notify();
                    })),
            )
        })
}

/// "Connected. Save as host" once after a quick connect.
fn save_offer_banner(theme: &Theme, cx: &mut Context<Shell>) -> gpui::Div {
    let link = |id: &'static str, label: &'static str| {
        div()
            .id(id)
            .flex_shrink_0()
            .text_color(theme.accent)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .cursor_pointer()
            .child(label)
    };
    div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap(px(12.0))
        .h(px(32.0))
        .px(px(14.0))
        .bg(theme.accent_soft)
        .border_b_1()
        .border_color(theme.border)
        .child(div().child("Connected. Keep this host for next time?"))
        .child(
            link("save-offer-save", "Save as host").on_click(cx.listener(|this, _, _, cx| {
                this.save_offer = None;
                this.save_tab_as_host(cx);
                cx.notify();
            })),
        )
        .child(div().flex_1())
        .child(
            link("save-offer-close", "\u{2715}")
                .text_color(theme.text_muted)
                .font_weight(gpui::FontWeight::NORMAL)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.save_offer = None;
                    cx.notify();
                })),
        )
}

/// The status bar's connection text for a remote tab going `via` the hops
/// named.
fn connection_line(plan: &ConnectPlan, via: &[String]) -> String {
    status_line(
        StatusSource::Remote {
            protocol: plan.host.protocol,
            credential: &plan.settings.credential.value,
            via,
        },
        0,
        0,
    )
    .connection
}

/// How a tmux tab got its connection: on the server, or from this computer
/// (with why the server couldn't run it, if it was asked to). Made once per
/// tab, so the size difference doesn't matter.
#[allow(clippy::large_enum_variant)]
enum TmuxOpened {
    Server(crate::tmux::ServerTmux),
    Direct(
        Result<
            (
                opnterm_connect::Client,
                Option<opnterm_core::repo::KnownHostEntry>,
            ),
            opnterm_connect::ConnectError,
        >,
        Option<String>,
    ),
}
