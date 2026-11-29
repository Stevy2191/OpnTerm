// SPDX-License-Identifier: GPL-3.0-or-later
//! Application start-up and the main window's root view.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    App, AppContext, Application, Bounds, Context, Entity, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Styled, Subscription, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, px, size,
};
use opnterm_core::session::{SessionHandle, TermSize};
use opnterm_skin::{Builtin, builtin};
use opnterm_state::{
    LOCAL_TAB_TITLE, SplitDir, TabId, TabKind, TabStatus, TerminalPrefs, Workbench,
};
use opnterm_term::{resolve_shell, spawn_local};
use opnterm_ui::terminal_view::INITIAL_SIZE;
use opnterm_ui::theme::metrics as m;
use opnterm_ui::{
    CloseTab, NewLocalTab, NextTab, PaneContent, PaneView, PreviousTab, Quit, SplitDown,
    SplitRight, TerminalEvent, TerminalView, Theme, TitleBar, ToggleLightSkin,
};

use crate::menus;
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

        if let Err(e) = open_main_window(cx) {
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

fn open_main_window(cx: &mut App) -> Result<(), String> {
    let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(titlebar_options()),
        window_min_size: Some(size(px(720.0), px(420.0))),
        app_id: Some("opnterm".into()),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        let shell = cx.new(Shell::new);
        shell.read(cx).focus.focus(window);
        shell
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Spawns the user's login shell (`$SHELL -l`, falling back to zsh) in
/// their home directory, off the main thread.
fn spawn_login_shell(size: TermSize) -> Result<SessionHandle, String> {
    let shell = resolve_shell(std::env::var("SHELL").ok().as_deref());
    let home = std::env::var_os("HOME").map(PathBuf::from);
    spawn_local(&shell, &["-l"], home.as_deref(), size).map_err(|e| e.to_string())
}

/// The main window's root view: title bar, sidebar placeholder, panes.
struct Shell {
    workbench: Entity<Workbench>,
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
    fn new(cx: &mut Context<Self>) -> Self {
        let workbench = cx.new(|_| {
            let mut w = Workbench::new();
            w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
            w
        });
        let observe = cx.observe(&workbench, |this: &mut Shell, _, cx| {
            this.sync_terminals(cx);
            cx.notify();
        });
        let mut shell = Shell {
            workbench,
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
                    let sub = cx.subscribe(&view, move |this: &mut Shell, view, ev, cx| {
                        this.terminal_event(tab, &view, ev, cx);
                    });
                    self.subscriptions.insert(tab, sub);
                    Rc::make_mut(&mut self.content).terminals.insert(tab, view);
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
            // Local tabs reconnect by starting a fresh shell.
            TerminalEvent::ReconnectRequested => {
                let size = view.read(cx).size();
                self.start_local(tab, size, cx);
            }
        }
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
        // ⌘, (Settings) and ⌘K (host search) have no handler yet, so their
        // menu items stay disabled until Tasks 22/23 add the views.
        div()
            .track_focus(&self.focus)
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
                    // Sidebar placeholder; Task 22 adds `SidebarView`.
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(m::SIDEBAR_WIDTH))
                            .h_full()
                            .bg(theme.bg_sidebar)
                            .border_r_1()
                            .border_color(theme.border),
                    )
                    .child(PaneView::new(self.workbench.clone(), self.content.clone())),
            )
    }
}
