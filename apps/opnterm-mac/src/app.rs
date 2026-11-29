// SPDX-License-Identifier: GPL-3.0-or-later
//! Application start-up and the main window's root view.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext, Application, Bounds, Context, Entity, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Styled, Subscription, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, px, size,
};
use opnterm_connect::{ConnectError, Opened};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::session::{SessionHandle, TermSize};
use opnterm_skin::{Builtin, builtin};
use opnterm_state::{
    AppData, ConnectPlan, LOCAL_TAB_TITLE, SplitDir, TabId, TabKind, TabStatus, TerminalPrefs,
    Workbench, connect_plan,
};
use opnterm_term::{LogWriter, SessionLog, resolve_shell, spawn_local};
use opnterm_ui::terminal_view::INITIAL_SIZE;
#[cfg(target_os = "macos")]
use opnterm_ui::theme::metrics as m;
use opnterm_ui::{
    CloseTab, Connector, ConnectorHandle, FocusHostSearch, ModalLayer, ModalsClosed, NewLocalTab,
    NextTab, PaneContent, PaneView, PreviousTab, PromptDialog, PromptRequest, Quit, SidebarEvent,
    SidebarView, SplitDown, SplitRight, TerminalEvent, TerminalView, TestDone, Theme, TitleBar,
    ToggleLightSkin,
};

use crate::connect::{LogAction, error_text, log_action, log_dir, target};
use crate::menus;
use crate::prompter::GpuiPrompter;
use crate::runtime::Runtime;

// TEMP(task-23): which built-in skin is active; Task 23's settings replace it.
struct ActiveSkin(Builtin);
impl Global for ActiveSkin {}

// TEMP(task-23)
fn toggle_light_skin(_: &ToggleLightSkin, cx: &mut App) {
    let next = match cx.global::<ActiveSkin>().0 {
        Builtin::DefaultDark => Builtin::DefaultLight,
        Builtin::DefaultLight => Builtin::DefaultDark,
    };
    cx.set_global(ActiveSkin(next));
    Theme::install(&builtin(next).skin, cx);
}

pub fn run() {
    Application::new().run(|cx: &mut App| {
        let runtime = match Runtime::new() {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("OpnTerm: cannot start the async runtime: {e}");
                std::process::exit(1);
            }
        };
        cx.set_global(runtime);
        smoke_test_runtime(cx);

        Theme::install(&builtin(Builtin::DefaultDark).skin, cx);
        cx.set_global(ActiveSkin(Builtin::DefaultDark)); // TEMP(task-23)

        // TEMP(task-23): in-memory store with one unlocked workspace and a
        // throwaway vault; Task 23 opens the real store and unlocks it.
        let name = Theme::get(cx)
            .strings
            .get("local_workspace", false)
            .to_string();
        let data = match AppData::dev_bootstrap(&name) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("OpnTerm: cannot open the data store: {e}");
                std::process::exit(1);
            }
        };

        cx.bind_keys(menus::key_bindings());
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(toggle_light_skin); // TEMP(task-23)
        cx.set_menus(menus::app_menus());
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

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
    // Transparent title bar: our 44 px title bar is drawn underneath, with the
    // traffic lights inset 16 px and vertically centred (16 px button frame).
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
    cx.open_window(options, |window, cx| {
        let data = cx.new(|_| data);
        let shell = cx.new(|cx| Shell::new(data, window, cx));
        shell.read(cx).focus.focus(window);
        shell
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Opens `~/OpnTerm Logs/<host>-<time>.log`, written on its own thread.
fn start_log(plan: &ConnectPlan) -> Option<LogWriter> {
    SessionLog::create(&log_dir(), &plan.host.name, chrono::Local::now())
        .and_then(LogWriter::spawn)
        .map_err(|e| eprintln!("OpnTerm: cannot start the session log: {e}"))
        .ok()
}

/// Spawns the user's login shell (`$SHELL -l`, falling back to zsh) in
/// their home directory, off the main thread.
fn spawn_login_shell(size: TermSize) -> Result<SessionHandle, String> {
    let shell = resolve_shell(std::env::var("SHELL").ok().as_deref());
    let home = std::env::var_os("HOME").map(PathBuf::from);
    spawn_local(&shell, &["-l"], home.as_deref(), size).map_err(|e| e.to_string())
}

/// Runs connection tests for the host editor on the tokio runtime.
struct AppConnector {
    prompts: async_channel::Sender<PromptRequest>,
    data: Entity<AppData>,
}

impl Connector for AppConnector {
    fn test(&self, plan: ConnectPlan, cx: &mut App, done: TestDone) {
        let prompter = Arc::new(GpuiPrompter::new(
            self.prompts.clone(),
            plan.host.name.clone(),
            plan.username_hint.clone(),
        ));
        let target = target(&plan);
        let data = self.data.clone();
        let workspace = plan.host.workspace;
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    let r = opnterm_connect::test_connection(&target, prompter.clone()).await;
                    // A key trusted during a successful test is kept, so the
                    // first real connect does not ask again.
                    let key = r.as_ref().ok().and_then(|()| prompter.trusted_key());
                    (r.map_err(|e| error_text(&e)), key)
                },
                move |(result, key), cx| {
                    if let Some(k) = key {
                        let saved = data.update(cx, |d, cx| {
                            let r = d.save_known_host(workspace, &k);
                            cx.notify();
                            r
                        });
                        if let Err(e) = saved {
                            eprintln!("OpnTerm: could not save the host key: {e}");
                        }
                    }
                    done(result, cx)
                },
            )
            .detach();
    }
}

/// The host a tab connects to.
#[derive(Clone, Copy)]
struct HostTab {
    workspace: WorkspaceId,
    host: HostId,
}

/// The main window's root view: title bar, sidebar, panes, modals.
struct Shell {
    workbench: Entity<Workbench>,
    data: Entity<AppData>,
    sidebar: Entity<SidebarView>,
    modals: Entity<ModalLayer>,
    prompts: async_channel::Sender<PromptRequest>,
    host_tabs: HashMap<TabId, HostTab>,
    _prompt_loop: gpui::Task<()>,
    _subs: Vec<Subscription>,
    focus: FocusHandle,
    _observe: Subscription,
    /// Terminal views (and start-up errors) by tab.
    content: Rc<PaneContent>,
    /// Local tabs whose shell is being spawned.
    starting: HashSet<TabId>,
    subscriptions: HashMap<TabId, Subscription>,
    /// The tab whose terminal was last given keyboard focus.
    focused_tab: Option<TabId>,
    prefs: TerminalPrefs,
}

impl Shell {
    fn new(data: Entity<AppData>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workbench = cx.new(|_| {
            let mut w = Workbench::new();
            w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
            w
        });
        let observe = cx.observe(&workbench, |this: &mut Shell, _, cx| {
            this.sync_terminals(cx);
            cx.notify();
        });
        let modals = cx.new(|_| ModalLayer::new());
        let sidebar =
            cx.new(|cx| SidebarView::new(data.clone(), modals.clone(), workbench.clone(), cx));
        let (prompts, prompt_rx) = async_channel::unbounded::<PromptRequest>();
        cx.set_global(ConnectorHandle(Rc::new(AppConnector {
            prompts: prompts.clone(),
            data: data.clone(),
        })));
        // Connection prompts arrive from tokio and are shown as dialogs.
        let prompt_loop = cx.spawn(async move |this, cx| {
            while let Ok(req) = prompt_rx.recv().await {
                let shown = this.update(cx, |shell: &mut Shell, cx| {
                    let view = cx.new(|cx| PromptDialog::new(req, cx));
                    shell.modals.update(cx, |m, cx| m.show(view, cx));
                });
                if shown.is_err() {
                    break;
                }
            }
        });
        let subs = vec![
            cx.subscribe(&sidebar, |this: &mut Shell, _, ev: &SidebarEvent, cx| {
                this.sidebar_event(ev, cx)
            }),
            cx.subscribe(&modals, |this: &mut Shell, _, _: &ModalsClosed, cx| {
                // Give the keyboard back to the active terminal.
                this.focused_tab = None;
                cx.notify();
            }),
        ];
        let mut shell = Shell {
            workbench,
            data,
            sidebar,
            modals,
            prompts,
            host_tabs: HashMap::new(),
            _prompt_loop: prompt_loop,
            _subs: subs,
            focus: cx.focus_handle(),
            _observe: observe,
            content: Rc::new(PaneContent::default()),
            starting: HashSet::new(),
            subscriptions: HashMap::new(),
            focused_tab: None,
            prefs: TerminalPrefs::default(),
        };
        shell.sync_terminals(cx);
        shell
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
        if self.content.terminals.keys().any(|t| !open.contains(t))
            || self.content.messages.keys().any(|t| !open.contains(t))
        {
            let content = Rc::make_mut(&mut self.content);
            content.terminals.retain(|t, _| open.contains(t));
            content.messages.retain(|t, _| open.contains(t));
        }
        self.subscriptions.retain(|t, _| open.contains(t));
        self.starting.retain(|t| open.contains(t));
        self.host_tabs.retain(|t, _| open.contains(t));
        for tab in new_local {
            self.start_local(tab, INITIAL_SIZE, cx);
        }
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
                    view.update(cx, |v, cx| v.attach(session, cx));
                } else {
                    let view = TerminalView::new(session, self.prefs.scrollback, None, cx);
                    self.add_view(tab, view, cx);
                    self.set_status(tab, TabStatus::Connected, cx);
                }
            }
            Err(e) => {
                let msg = format!("Could not start the shell: {e}");
                Rc::make_mut(&mut self.content)
                    .messages
                    .insert(tab, msg.clone());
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
            TerminalEvent::Connected => self.set_status(tab, TabStatus::Connected, cx),
            TerminalEvent::Closed(reason) => {
                self.set_status(tab, TabStatus::Disconnected(reason.clone()), cx)
            }
            // Local tabs reconnect by starting a fresh shell; host tabs by
            // connecting again.
            TerminalEvent::ReconnectRequested => {
                let size = view.read(cx).size();
                if self.host_tabs.contains_key(&tab) {
                    self.start_remote(tab, size, cx);
                } else {
                    self.start_local(tab, size, cx);
                }
            }
        }
    }

    fn sidebar_event(&mut self, ev: &SidebarEvent, cx: &mut Context<Self>) {
        match ev {
            SidebarEvent::OpenHost(workspace, host) => self.open_host(*workspace, *host, cx),
            SidebarEvent::OpenLocal => self.update(cx, |w| {
                w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
            }),
            // TEMP(task-23): the bootstrap workspace is always unlocked;
            // Task 23 adds the unlock dialog.
            SidebarEvent::Unlock(_) => {}
        }
    }

    fn plan(&self, tab: TabId, cx: &App) -> Result<ConnectPlan, String> {
        let HostTab { workspace, host } = *self.host_tabs.get(&tab).ok_or("not a host tab")?;
        let data = self.data.read(cx);
        let ws = data.workspace(workspace).ok_or("the workspace is gone")?;
        let snap = data.snapshot(workspace).ok_or("the workspace is locked")?;
        let host = snap
            .hosts
            .iter()
            .find(|h| h.id == host)
            .ok_or("the host was deleted")?;
        Ok(connect_plan(host, snap, ws))
    }

    fn open_host(&mut self, workspace: WorkspaceId, host: HostId, cx: &mut Context<Self>) {
        let name = self
            .data
            .read(cx)
            .snapshot(workspace)
            .and_then(|s| s.hosts.iter().find(|h| h.id == host))
            .map(|h| h.name.clone());
        let Some(name) = name else { return };
        let mut tab = None;
        self.update(cx, |w| {
            tab = Some(w.open(TabKind::Host(host), name.clone()))
        });
        let Some(tab) = tab else { return };
        self.host_tabs.insert(tab, HostTab { workspace, host });
        Rc::make_mut(&mut self.content)
            .messages
            .insert(tab, format!("Connecting to {name}\u{2026}"));
        self.start_remote(tab, INITIAL_SIZE, cx);
    }

    fn start_remote(&mut self, tab: TabId, size: TermSize, cx: &mut Context<Self>) {
        if !self.starting.insert(tab) {
            return;
        }
        self.set_status(tab, TabStatus::Connecting, cx);
        let plan = match self.plan(tab, cx) {
            Ok(p) => p,
            Err(e) => {
                self.starting.remove(&tab);
                self.remote_failed(tab, None, e, cx);
                return;
            }
        };
        let prompter = Arc::new(GpuiPrompter::new(
            self.prompts.clone(),
            plan.host.name.clone(),
            plan.username_hint.clone(),
        ));
        let target = target(&plan);
        let this = cx.weak_entity();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move { opnterm_connect::open(&target, size, prompter).await },
                move |result, cx| {
                    let _ = this.update(cx, |shell, cx| shell.remote_ready(tab, plan, result, cx));
                },
            )
            .detach();
    }

    fn remote_ready(
        &mut self,
        tab: TabId,
        plan: ConnectPlan,
        result: Result<Opened, ConnectError>,
        cx: &mut Context<Self>,
    ) {
        self.starting.remove(&tab);
        if self.workbench.read(cx).tab(tab).is_none() {
            return; // closed meanwhile; dropping the session ends it
        }
        let opened = match result {
            Ok(o) => o,
            Err(e) => return self.remote_failed(tab, Some(&plan), error_text(&e), cx),
        };
        if let (Some(k), Some(ht)) = (&opened.new_known_host, self.host_tabs.get(&tab).copied()) {
            let saved = self.data.update(cx, |d, cx| {
                let r = d.save_known_host(ht.workspace, k);
                cx.notify();
                r
            });
            if let Err(e) = saved {
                eprintln!("OpnTerm: could not save the host key: {e}");
            }
        }
        Rc::make_mut(&mut self.content).messages.remove(&tab);
        if let Some(view) = self.content.terminals.get(&tab).cloned() {
            // Reconnect (or first success after a failed attempt): apply
            // the host's current settings, including starting a log.
            let action = log_action(plan.log_session, view.read(cx).has_log());
            let log = match action {
                LogAction::Start => start_log(&plan),
                _ => None,
            };
            view.update(cx, |v, cx| {
                match action {
                    LogAction::Start => v.set_log(log),
                    LogAction::Stop => v.set_log(None),
                    LogAction::Keep => {}
                }
                v.set_scrollback(plan.scrollback);
                v.set_base_font(plan.font_size, cx);
                v.attach(opened.session, cx);
            });
        } else {
            let log = if plan.log_session {
                start_log(&plan)
            } else {
                None
            };
            let view = TerminalView::new(opened.session, plan.scrollback, log, cx);
            view.update(cx, |v, cx| v.set_base_font(plan.font_size, cx));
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
        Rc::make_mut(&mut self.content).messages.remove(&tab);
        if let Some(view) = self.content.terminals.get(&tab).cloned() {
            view.update(cx, |v, cx| v.show_error(text.clone(), cx));
        } else {
            let scrollback = plan.map_or(self.prefs.scrollback, |p| p.scrollback);
            let view = TerminalView::disconnected(text.clone(), scrollback, None, cx);
            if let Some(p) = plan {
                view.update(cx, |v, cx| v.set_base_font(p.font_size, cx));
            }
            self.add_view(tab, view, cx);
        }
        self.set_status(tab, TabStatus::Disconnected(text), cx);
        cx.notify();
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
        self.workbench.update(cx, |w, cx| {
            if w.tab(tab).is_some_and(|t| t.status != status) {
                w.set_status(tab, status);
                cx.notify();
            }
        });
    }

    /// Gives keyboard focus to the active tab's terminal when the active tab
    /// changes (or its terminal appears).
    fn focus_active_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modals.read(cx).is_open() {
            return;
        }
        let active = self.workbench.read(cx).active_tab();
        if active == self.focused_tab {
            return;
        }
        if let Some(view) = active.and_then(|t| self.content.terminals.get(&t)) {
            view.focus_handle(cx).focus(window);
            self.focused_tab = active;
        } else if active.is_none() {
            self.focus.focus(window);
            self.focused_tab = None;
        }
    }

    fn update(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Workbench)) {
        self.workbench.update(cx, |w, cx| {
            f(w);
            cx.notify();
        });
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focus_active_terminal(window, cx);
        let theme = Theme::get(cx);
        // ⌘, (Settings) has no handler yet, so its menu item stays
        // disabled until Task 23 adds the view.
        div()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &FocusHostSearch, window, cx| {
                this.sidebar.read(cx).focus_search(window, cx);
            }))
            .key_context("Workbench")
            .on_action(cx.listener(|this, _: &NewLocalTab, _, cx| {
                this.update(cx, |w| {
                    w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
                });
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                this.update(cx, Workbench::close_active);
            }))
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| {
                this.update(cx, |w| {
                    w.split(w.focused(), SplitDir::Horizontal);
                });
            }))
            .on_action(cx.listener(|this, _: &SplitDown, _, cx| {
                this.update(cx, |w| {
                    w.split(w.focused(), SplitDir::Vertical);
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
            .child(TitleBar::new(self.workbench.clone()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar.clone())
                    .child(PaneView::new(self.workbench.clone(), self.content.clone())),
            )
            .child(self.modals.clone())
    }
}
