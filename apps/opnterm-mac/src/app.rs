// SPDX-License-Identifier: GPL-3.0-or-later
//! Application start-up and the main window's root view.

use gpui::{
    App, AppContext, Application, Bounds, Context, Entity, FocusHandle, Global, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, Subscription, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use opnterm_skin::{Builtin, builtin};
use opnterm_state::{LOCAL_TAB_TITLE, SplitDir, TabKind, Workbench};
use opnterm_ui::theme::metrics as m;
use opnterm_ui::{
    CloseTab, NewLocalTab, NextTab, PaneView, PreviousTab, Quit, SplitDown, SplitRight, Theme,
    TitleBar, ToggleLightSkin,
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

/// The main window's root view: title bar, sidebar placeholder, panes.
struct Shell {
    workbench: Entity<Workbench>,
    focus: FocusHandle,
    _observe: Subscription,
}

impl Shell {
    fn new(cx: &mut Context<Self>) -> Self {
        let workbench = cx.new(|_| {
            let mut w = Workbench::new();
            w.open(TabKind::Local, LOCAL_TAB_TITLE.to_string());
            w
        });
        let observe = cx.observe(&workbench, |_, _, cx| cx.notify());
        Shell {
            workbench,
            focus: cx.focus_handle(),
            _observe: observe,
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .child(PaneView::new(self.workbench.clone())),
            )
    }
}
