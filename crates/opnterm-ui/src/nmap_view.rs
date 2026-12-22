// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page: pick a ready-made scan or tick options, see the command
//! they make, and run it. The window opens the terminal it runs in
//! ([`NmapEvent::Run`]); nothing here starts a scan or reads its results.

use std::collections::HashMap;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels,
    Point, Render, StatefulInteractiveElement, Styled, Subscription, Task, Window, anchored,
    deferred, div, px,
};
use opnterm_core::ids::HostId;
use opnterm_core::model::Protocol;
use opnterm_core::nmap::{
    Group, LIBRARY, OPTIONS, Opt, Probe, SPEEDS, SavedScan, ShellKind, ValueKind, install_command,
    option, script_warning,
};
use opnterm_state::nmap_form::{NmapForm, RunFrom};
use opnterm_state::{AppData, connect_plan};

use crate::dialogs::{ConfirmDialog, NameDialog};
use crate::modal::ModalLayer;
use crate::settings::AppSettings;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, button, caption, checkbox, disabled, dropdown, error_text, field,
    pill,
};

const LIBRARY_W: f32 = 230.0;
/// The narrowest the options get before they go under the library.
const OPTIONS_MIN: f32 = 320.0;

/// What each word in nmap's answer means.
const ANSWERS: [(&str, &str); 4] = [
    ("open", "Something answered on that port."),
    ("closed", "The device answered, but nothing uses that port."),
    ("filtered", "A firewall seems to block that port."),
    (
        "open|filtered",
        "Nothing replied, so the port may be open or a firewall may be dropping the packet. \
         Common with UDP: many services only answer a question they understand.",
    ),
];

pub enum NmapEvent {
    /// Run was pressed: type `command` into a new terminal there.
    Run { from: RunFrom, command: String },
}

#[derive(Clone, PartialEq, Eq)]
enum Menu {
    From,
    Speed,
}

/// A saved scan's right-click menu: its name and place.
type SavedMenu = (String, Point<Pixels>);

pub struct NmapView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    focus: FocusHandle,
    form: NmapForm,
    /// Finds this computer's nmap, again at each Run.
    local_program: fn() -> String,
    targets: Entity<TextField>,
    command: Entity<TextField>,
    extra: Entity<TextField>,
    /// The boxes of the options that take a value, by option.
    values: HashMap<&'static str, Entity<TextField>>,
    /// The search in "Run from".
    host_filter: Entity<TextField>,
    menu: Option<Menu>,
    saved_menu: Option<SavedMenu>,
    more: bool,
    answers: bool,
    /// nmap could not run there: the computer's name, and why.
    missing: Option<(String, Probe)>,
    copied: bool,
    _copied: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<NmapEvent> for NmapView {}

impl Focusable for NmapView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// What "This computer" is called here.
pub fn this_computer() -> &'static str {
    if cfg!(target_os = "macos") {
        "This Mac"
    } else {
        "This computer"
    }
}

fn placeholder(o: &Opt) -> &'static str {
    match (o.id, o.value) {
        (_, ValueKind::Ports) => "161 or 80,443 or 1-1000",
        (_, ValueKind::ScriptList) => "ssl-cert, http-title",
        ("top_ports", _) => "100",
        ("max_retries", _) => "2",
        ("host_timeout", _) => "5m",
        ("script_args", _) => "name=value",
        _ => "",
    }
}

/// An SSH host to run from.
struct Place {
    from: RunFrom,
    name: String,
    address: String,
}

impl NmapView {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        shell: ShellKind,
        local_program: fn() -> String,
        cx: &mut Context<Self>,
    ) -> Self {
        let targets = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("An address, name or network: 192.168.1.10")
        });
        let command = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("The command shows here")
        });
        let extra = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("Any other nmap flags")
        });
        let host_filter = cx.new(|cx| TextField::new("", cx).placeholder("Search hosts"));
        let mut subs = vec![
            cx.subscribe(&targets, |this: &mut Self, f, ev, cx| match ev {
                TextFieldEvent::Submit => this.run(cx),
                TextFieldEvent::Cancel => {}
                TextFieldEvent::Changed => {
                    this.form.set_targets(f.read(cx).text().to_string());
                    this.changed(cx);
                }
            }),
            cx.subscribe(&command, |this: &mut Self, f, ev, cx| match ev {
                TextFieldEvent::Submit => this.run(cx),
                TextFieldEvent::Cancel => {}
                TextFieldEvent::Changed => {
                    this.form.edit_command(f.read(cx).text().to_string());
                    cx.notify();
                }
            }),
            cx.subscribe(&extra, |this: &mut Self, f, ev, cx| match ev {
                TextFieldEvent::Submit => this.run(cx),
                TextFieldEvent::Cancel => {}
                TextFieldEvent::Changed => {
                    this.form.set_extra(f.read(cx).text().to_string());
                    this.changed(cx);
                }
            }),
            cx.subscribe(&host_filter, |this: &mut Self, _, ev, cx| {
                if let TextFieldEvent::Cancel = ev {
                    this.menu = None;
                }
                cx.notify();
            }),
            // Hosts come, go and are renamed.
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        let mut values = HashMap::new();
        for o in OPTIONS {
            if matches!(o.value, ValueKind::None | ValueKind::Speed) {
                continue;
            }
            let f = cx.new(|cx| TextField::new("", cx).mono().placeholder(placeholder(o)));
            subs.push(cx.subscribe(&f, |this: &mut Self, f, ev, cx| match ev {
                TextFieldEvent::Submit => this.run(cx),
                TextFieldEvent::Cancel => {}
                TextFieldEvent::Changed => {
                    // Typing a value turns its option on.
                    let text = f.read(cx).text().to_string();
                    this.form.set(o.id, &text);
                    this.changed(cx);
                }
            }));
            values.insert(o.id, f);
        }
        let mut view = NmapView {
            data,
            modals,
            focus: cx.focus_handle(),
            form: NmapForm::new(shell, local_program(), !cfg!(windows)),
            local_program,
            targets,
            command,
            extra,
            values,
            host_filter,
            menu: None,
            saved_menu: None,
            more: false,
            answers: false,
            missing: None,
            copied: false,
            _copied: None,
            _subs: subs,
        };
        // Something to start from: the scan asked for most.
        view.form.pick(&LIBRARY[0]);
        view.fill_fields(cx);
        view
    }

    /// Fills in what to scan (a device or host's "Scan with nmap").
    pub fn set_target(&mut self, target: String, cx: &mut Context<Self>) {
        self.targets.update(cx, |f, cx| f.set_text(&target, cx));
        self.form.aim_at(target);
        self.fill_fields(cx);
    }

    /// Says that nmap could not run on `name`.
    pub fn show_missing(&mut self, name: String, probe: Probe, cx: &mut Context<Self>) {
        self.missing = (probe != Probe::Found).then_some((name, probe));
        cx.notify();
    }

    /// After a choice: the command line follows.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let shown = self.form.shown();
        self.command.update(cx, |f, cx| f.set_text(&shown, cx));
        cx.notify();
    }

    /// Puts the chosen scan's values in their boxes.
    fn fill_fields(&mut self, cx: &mut Context<Self>) {
        for (id, f) in &self.values {
            let text = self.form.scan().value(id).unwrap_or("").to_string();
            f.update(cx, |f, cx| f.set_text(&text, cx));
        }
        let extra = self.form.scan().extra.clone();
        self.extra.update(cx, |f, cx| f.set_text(&extra, cx));
        self.changed(cx);
    }

    fn toggle(&mut self, o: &'static Opt, cx: &mut Context<Self>) {
        if self.form.scan().has(o.id) {
            self.form.clear(o.id);
        } else {
            let value = self
                .values
                .get(o.id)
                .map(|f| f.read(cx).text().to_string())
                .unwrap_or_default();
            self.form.set(o.id, &value);
        }
        self.changed(cx);
    }

    /// The open workspace's SSH hosts, by name.
    fn places(&self, cx: &App) -> Vec<Place> {
        let data = self.data.read(cx);
        let open = AppSettings::get(cx).sidebar_workspace;
        let ws = data
            .workspaces()
            .iter()
            .find(|w| Some(w.id) == open)
            .or_else(|| data.workspaces().first());
        let Some((ws, snap)) = ws.and_then(|w| Some((w, data.snapshot(w.id)?))) else {
            return Vec::new();
        };
        let mut out: Vec<Place> = snap
            .hosts
            .iter()
            .filter(|h| h.protocol == Protocol::Ssh)
            .map(|h| Place {
                from: RunFrom::Host {
                    workspace: ws.id,
                    host: h.id,
                    root: connect_plan(h, snap, ws).username_hint.as_deref() == Some("root"),
                },
                name: h.name.clone(),
                address: h.address.clone(),
            })
            .collect();
        out.sort_by_key(|p| p.name.to_lowercase());
        out
    }

    /// The chosen place's name; `None` when its host is gone or locked.
    fn place_name(&self, cx: &App) -> Option<String> {
        let RunFrom::Host {
            workspace, host, ..
        } = self.form.from
        else {
            return Some(this_computer().into());
        };
        let find = |id: HostId| {
            let data = self.data.read(cx);
            let h = data
                .snapshot(workspace)?
                .hosts
                .iter()
                .find(|h| h.id == id)?;
            (h.protocol == Protocol::Ssh).then(|| h.name.clone())
        };
        find(host)
    }

    /// The command, or why Run waits.
    fn ready(&self, cx: &App) -> Result<String, String> {
        if self.place_name(cx).is_none() {
            return Err("That host is not available.".into());
        }
        self.form.command()
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        if self.form.from == RunFrom::ThisComputer {
            self.form.set_local_program((self.local_program)());
            self.changed(cx);
        }
        if let Ok(command) = self.ready(cx) {
            self.missing = None;
            cx.emit(NmapEvent::Run {
                from: self.form.from,
                command,
            });
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let body = self.form.to_save();
        let title = if self.form.keeps_address() {
            "Save to library. This scan keeps the address in it."
        } else {
            "Save to library"
        };
        let this = cx.weak_entity();
        let dialog = cx.new(|cx| {
            NameDialog::new(
                title,
                "Save",
                "",
                move |name, cx| {
                    let mut prefs = AppSettings::get(cx).nmap;
                    prefs.save(&name, body.clone())?;
                    AppSettings::update_quietly(cx, |s| s.nmap = prefs);
                    let _ = this.update(cx, |_, cx| cx.notify());
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(dialog, cx));
    }

    fn rename_saved(&mut self, from: String, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let initial = from.clone();
        let dialog = cx.new(|cx| {
            NameDialog::new(
                "Rename saved scan",
                "Rename",
                &initial,
                move |to, cx| {
                    let mut prefs = AppSettings::get(cx).nmap;
                    prefs.rename(&from, &to)?;
                    AppSettings::update_quietly(cx, |s| s.nmap = prefs);
                    let _ = this.update(cx, |_, cx| cx.notify());
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(dialog, cx));
    }

    fn delete_saved(&mut self, name: String, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let dialog = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Delete \u{201c}{name}\u{201d}?"),
                "It is only saved on this computer.",
                "Delete",
                move |cx| {
                    AppSettings::update_quietly(cx, |s| s.nmap.remove(&name));
                    let _ = this.update(cx, |_, cx| cx.notify());
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(dialog, cx));
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = true;
        self._copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |v, cx| {
                v.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    // --- Drawing ------------------------------------------------------

    fn render_from(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.menu == Some(Menu::From);
        let name = self
            .place_name(cx)
            .unwrap_or_else(|| "Host not available".into());
        let select = div()
            .id("nmap-from")
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(34.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(if open { theme.accent } else { theme.border })
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(name),
            )
            .child(div().text_color(theme.text_muted).child("\u{25be}"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.menu = (this.menu != Some(Menu::From)).then_some(Menu::From);
                if this.menu.is_some() {
                    this.host_filter.update(cx, |f, cx| {
                        f.set_text("", cx);
                        f.focus(window, cx);
                    });
                }
                cx.notify();
            }));
        let mut wrap = div().relative().min_w_0().child(select);
        if open {
            let filter = self.host_filter.read(cx).text().trim().to_lowercase();
            let mut places = vec![Place {
                from: RunFrom::ThisComputer,
                name: this_computer().into(),
                address: String::new(),
            }];
            places.extend(self.places(cx));
            places.retain(|p| {
                p.name.to_lowercase().contains(&filter)
                    || p.address.to_lowercase().contains(&filter)
            });
            let mut list = div()
                .id("nmap-from-list")
                .flex()
                .flex_col()
                .max_h(px(300.0))
                .overflow_y_scroll();
            if places.is_empty() {
                list = list.child(caption("No SSH host matches.", theme).p(px(8.0)));
            }
            for (i, p) in places.into_iter().enumerate() {
                let from = p.from;
                list = list.child(
                    div()
                        .id(("nmap-from-item", i))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(5.0))
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .when(from == self.form.from, |d| d.bg(theme.accent_soft))
                        .hover(|s| s.bg(theme.bg_input))
                        .child(p.name)
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.text_muted)
                                .child(p.address),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.form.from = from;
                            this.menu = None;
                            this.missing = None;
                            this.changed(cx);
                        })),
                );
            }
            let panel = div()
                .occlude()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .w(px(300.0))
                .p(px(6.0))
                .rounded(px(8.0))
                .bg(theme.bg_panel)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .text_color(theme.text)
                .child(self.host_filter.clone())
                .child(list)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }));
            wrap = wrap.child(
                div()
                    .absolute()
                    .top(px(38.0))
                    .left_0()
                    .child(deferred(anchored().snap_to_window().child(panel)).with_priority(1)),
            );
        }
        wrap.into_any_element()
    }

    fn panel(theme: &Theme) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .p(px(12.0))
            .rounded(theme.radius)
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
    }

    fn heading(text: &'static str, theme: &Theme) -> gpui::Div {
        div()
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text_muted)
            .child(text.to_uppercase())
    }

    fn render_library(
        &self,
        saved: &[SavedScan],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = |id: (&'static str, usize), name: String, on: bool| {
            div()
                .id(id)
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .when(on, |d| d.bg(theme.accent_soft))
                .hover(|s| s.bg(theme.bg_input))
                .child(name)
        };
        let typed = self.form.is_typed();
        let mut list = Self::panel(theme)
            .w(px(LIBRARY_W))
            .max_w_full()
            .gap(px(2.0))
            .child(Self::heading("Library", theme).mb(px(4.0)));
        for (i, e) in LIBRARY.iter().enumerate() {
            let on = !typed && *self.form.scan() == (e.scan)();
            list = list.child(
                row(("nmap-entry", i), e.name.into(), on).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.form.pick(e);
                        this.fill_fields(cx);
                    },
                )),
            );
        }
        list = list.child(
            Self::heading("My saved scans", theme)
                .mt(px(10.0))
                .mb(px(4.0)),
        );
        if saved.is_empty() {
            list = list.child(caption("Save to library keeps a scan here.", theme).px(px(8.0)));
        }
        for (i, s) in saved.iter().enumerate() {
            let (scan, name) = (s.clone(), s.name.clone());
            list = list.child(
                row(("nmap-saved", i), s.name.clone(), false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.form.pick_saved(&scan);
                        this.fill_fields(cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            this.saved_menu = Some((name.clone(), e.position));
                            cx.notify();
                        }),
                    ),
            );
        }
        list.into_any_element()
    }

    fn render_option(&self, o: &'static Opt, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let free = !self.form.is_typed();
        let on = self.form.scan().has(o.id);
        let label = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(o.label)
            .child(
                div()
                    .font_family(theme.mono_font.clone())
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(o.flag),
            )
            .when(o.admin, |d| {
                d.child(pill("Needs admin rights", theme.text_muted, theme))
            });
        let head: AnyElement = if o.value == ValueKind::Speed {
            label.into_any_element()
        } else {
            let row = checkbox(("nmap-opt", place(o)), on, free, label, theme);
            if free {
                row.on_click(cx.listener(move |this, _, _, cx| this.toggle(o, cx)))
                    .into_any_element()
            } else {
                row.into_any_element()
            }
        };
        let mut out =
            div().flex().flex_col().gap(px(4.0)).child(head).child(
                caption(o.words, theme).when(o.value != ValueKind::Speed, |d| d.pl(px(23.0))),
            );
        if let Some(f) = self.values.get(o.id) {
            out = out.child(
                div()
                    .pl(px(23.0))
                    .max_w(px(360.0))
                    .when(!free, disabled)
                    .child(f.clone()),
            );
        }
        if o.value == ValueKind::Speed {
            let now = self.form.scan().value(o.id).unwrap_or("3").to_string();
            let words = |n: &str| {
                SPEEDS
                    .iter()
                    .find(|(k, _)| *k == n)
                    .map_or("Normal", |(_, w)| *w)
            };
            let this = cx.entity();
            let items = SPEEDS
                .iter()
                .map(|(n, w)| {
                    let this = this.clone();
                    DropdownItem::new(*w, *n == now, move |_, _, cx| {
                        this.update(cx, |v, cx| {
                            v.menu = None;
                            if *n == "3" {
                                v.form.clear("speed");
                            } else {
                                v.form.set("speed", n);
                            }
                            v.changed(cx);
                        })
                    })
                })
                .collect();
            let away = cx.entity();
            out = out.child(div().w(px(160.0)).child(dropdown(
                "nmap-speed",
                words(&now),
                self.menu == Some(Menu::Speed),
                free,
                items,
                cx.listener(|this, _, _, cx| {
                    this.menu = (this.menu != Some(Menu::Speed)).then_some(Menu::Speed);
                    cx.notify();
                }),
                move |_, cx| {
                    away.update(cx, |v, cx| {
                        v.menu = None;
                        cx.notify();
                    })
                },
                theme,
            )));
        }
        out.into_any_element()
    }

    fn render_options(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut panel = Self::panel(theme)
            .flex_1()
            .min_w(px(OPTIONS_MIN))
            .gap(px(12.0))
            .child(Self::heading("Options", theme));
        // The order a person asks in: TCP or UDP, which ports, then the rest.
        for id in [
            "tcp",
            "udp",
            "ports",
            "version",
            "skip_ping",
            "speed",
            "scripts",
        ] {
            if let Some(o) = option(id) {
                panel = panel.child(self.render_option(o, theme, cx));
            }
        }
        panel = panel.child(
            div().flex().child(
                button(
                    "nmap-more",
                    if self.more {
                        "Fewer options"
                    } else {
                        "More options\u{2026}"
                    },
                    ButtonKind::Secondary,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.more = !this.more;
                    cx.notify();
                })),
            ),
        );
        if self.more {
            for g in Group::MORE {
                panel = panel.child(Self::heading(g.title(), theme).mt(px(6.0)));
                for o in OPTIONS.iter().filter(|o| o.group == g) {
                    panel = panel.child(self.render_option(o, theme, cx));
                }
            }
            panel = panel.child(field("Extra flags", self.extra.clone(), theme).mt(px(6.0)));
        }
        panel.into_any_element()
    }

    fn render_command(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ready = self.ready(cx);
        let shown = self.form.shown();
        let mut panel =
            Self::panel(theme)
                .gap(px(8.0))
                .child(field("Command", self.command.clone(), theme));
        let warn = |text: &'static str| {
            div()
                .text_size(px(12.0))
                .text_color(theme.warning)
                .child(text)
        };
        if let Some(text) = script_warning(&shown) {
            panel = panel.child(warn(text));
        }
        if self.form.windows_admin_note() {
            panel = panel.child(warn(
                "This needs Npcap, and OpnTerm may have to be started as administrator.",
            ));
        }
        if self.form.ignores_target() {
            panel = panel.child(warn(
                "The edited command has its own target: the Target box does not change it.",
            ));
        }
        let run = button("nmap-run", "Run", ButtonKind::Primary, theme);
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(if ready.is_ok() {
                run.on_click(cx.listener(|this, _, _, cx| this.run(cx)))
            } else {
                disabled(run)
            })
            .child(
                button(
                    "nmap-copy",
                    if self.copied { "Copied" } else { "Copy" },
                    ButtonKind::Secondary,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.copy(shown.clone(), cx))),
            )
            .child(
                button("nmap-save", "Save to library", ButtonKind::Secondary, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            );
        if self.form.is_typed() {
            row = row
                .child(
                    button("nmap-back", "Back to options", ButtonKind::Secondary, theme).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.form.back_to_options();
                            this.fill_fields(cx);
                        }),
                    ),
                )
                .child(caption("Edited by hand: the options are off.", theme));
        }
        // Beside the buttons, so they stay put when it goes.
        if let Err(why) = ready {
            row = row.child(if self.form.targets.trim().is_empty() {
                caption(why, theme)
            } else {
                error_text(why, theme)
            });
        }
        panel.child(row).into_any_element()
    }

    fn render_missing(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (name, probe) = self.missing.as_ref()?;
        let mut panel = Self::panel(theme)
            .gap(px(8.0))
            .border_color(theme.warning)
            .child(missing_text(name, *probe));
        if let Probe::Missing(os) = probe {
            panel = panel.child(match install_command(*os) {
                Some(c) => div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(caption("To install it, run:", theme))
                    .child(div().font_family(theme.mono_font.clone()).child(c))
                    .child(
                        button("nmap-copy-install", "Copy", ButtonKind::Secondary, theme)
                            .on_click(cx.listener(move |this, _, _, cx| this.copy(c.into(), cx))),
                    ),
                None => caption("Get it from https://nmap.org/download", theme),
            });
        }
        Some(panel.into_any_element())
    }

    fn render_answers(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut out = div().flex().flex_col().gap(px(6.0)).child(
            div().flex().child(
                button(
                    "nmap-answers",
                    if self.answers {
                        "\u{25be} Reading the answer"
                    } else {
                        "\u{25b8} Reading the answer"
                    },
                    ButtonKind::Ghost,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.answers = !this.answers;
                    cx.notify();
                })),
            ),
        );
        if self.answers {
            for (word, means) in ANSWERS {
                out = out.child(
                    div()
                        .flex()
                        .gap(px(12.0))
                        .px(px(4.0))
                        .child(
                            div()
                                .w(px(110.0))
                                .flex_shrink_0()
                                .font_family(theme.mono_font.clone())
                                .child(word),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme.text_muted)
                                .child(means),
                        ),
                );
            }
        }
        out.into_any_element()
    }

    fn render_saved_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (name, position) = self.saved_menu.clone()?;
        let item = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(|s| s.bg(theme.accent_soft))
                .child(text)
        };
        let old = name.clone();
        let list = div()
            .id("nmap-saved-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(140.0))
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_color(theme.text)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.saved_menu = None;
                cx.notify();
            }))
            .child(
                item("nmap-saved-rename", "Rename\u{2026}").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.saved_menu = None;
                        this.rename_saved(old.clone(), cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                item("nmap-saved-delete", "Delete\u{2026}").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.saved_menu = None;
                        this.delete_saved(name.clone(), cx);
                        cx.notify();
                    },
                )),
            );
        Some(
            deferred(anchored().position(position).snap_to_window().child(list))
                .with_priority(1)
                .into_any_element(),
        )
    }
}

/// Where `o` stands in the table, for element ids.
fn place(o: &Opt) -> usize {
    OPTIONS.iter().position(|x| x.id == o.id).unwrap_or(0)
}

/// Why nmap could not run on `name`.
pub fn missing_text(name: &str, probe: Probe) -> String {
    match probe {
        Probe::NoShell => {
            format!("{name} has no normal command line, so nmap cannot run there.")
        }
        _ => format!("nmap is not installed on {name}."),
    }
}

impl Render for NmapView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let saved = AppSettings::get(cx).nmap.saved;
        div()
            .id("nmap-page")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .p(px(16.0))
            .gap(px(12.0))
            .text_color(theme.text)
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(div().w(px(LIBRARY_W)).child(field(
                        "Run from",
                        self.render_from(&theme, cx),
                        &theme,
                    )))
                    .child(div().flex_1().min_w(px(OPTIONS_MIN)).child(field(
                        "Target",
                        self.targets.clone(),
                        &theme,
                    ))),
            )
            .child(div().flex_shrink_0().child(self.render_command(&theme, cx)))
            .children(
                self.render_missing(&theme, cx)
                    .map(|p| div().flex_shrink_0().child(p)),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .flex_wrap()
                    .items_start()
                    .gap(px(12.0))
                    .child(self.render_library(&saved, &theme, cx))
                    .child(self.render_options(&theme, cx)),
            )
            .child(div().flex_shrink_0().child(self.render_answers(&theme, cx)))
            .children(self.render_saved_menu(&theme, cx))
    }
}
