// SPDX-License-Identifier: GPL-3.0-or-later
//! The top of the Discovery page: the network box, the status line, the
//! Options panel, the away notice and the Export menu.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, MouseButton, ParentElement, StatefulInteractiveElement,
    Styled, Subscription, Window, anchored, deferred, div, prelude::FluentBuilder, px,
};
use opnterm_core::discovery_store::NetworkRow;
use opnterm_core::words::{THIS_COMPUTER, THIS_COMPUTER_TITLE};
use opnterm_discovery::discovery::{DiscoveredDevice, SavedTargets};
use opnterm_scan::{Community, Device, Interface, ScanEvent};
use opnterm_state::account::ago_text;
use opnterm_state::inventory::{ScanSummary, network_label};
use opnterm_state::page;

use super::{DiscoveryView, Menu, RunKind, ScanState, small};
use crate::dialogs::Dismissed;
use crate::scan::ScanHandle;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, disabled, dropdown, error_text,
    field, modal_footer, modal_panel, segment, segments, tooltip,
};

/// Said when no router answered the question.
pub(super) const ROUTER_SILENT: &str =
    "The router did not answer. Check that SNMP is on there and the community string is right.";

/// What is known of a network this computer is on right now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct HereNet {
    /// Its router's MAC address, when the neighbour table has it.
    pub gateway_mac: Option<String>,
    /// The Wi-Fi network's name, when it is one.
    pub wifi: Option<String>,
}

/// What a row of the network box is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ItemKind {
    /// A network this computer is on (and its id, when remembered).
    Here(Option<i64>),
    /// A remembered network this computer is not on (its id in the store).
    Remembered(i64),
    /// A saved list of targets (its name).
    Saved(String),
}

/// One row of the network box's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BoxItem {
    pub kind: ItemKind,
    /// Put into the box when picked.
    pub target: String,
    /// The left words.
    pub title: String,
    /// The muted words after it.
    pub note: String,
}

/// The status line, in order of use: looking, identifying, done, stopped.
/// `found`: devices listed as answering; `identified`: how many of them
/// have been looked at in full; `now`: Unix milliseconds, for how long ago
/// the scan finished.
pub(super) fn status_line(
    state: &ScanState,
    found: usize,
    identified: usize,
    summary: Option<&ScanSummary>,
    now: i64,
) -> String {
    let devices = |n: usize| match n {
        1 => "1 device".to_string(),
        n => format!("{n} devices"),
    };
    if state.running && state.asking {
        return "Asking the router and devices (SNMP)".into();
    }
    if state.running && !state.naming {
        // With more ports than connections the addresses are looked at
        // slowly: the ports tried say how far along it is.
        let by_ports = match state.ports {
            Some((done, total)) if total > 0 => state.total * done.min(total) / total,
            _ => 0,
        };
        let n = state.checked.max(by_ports).min(state.total);
        return format!("Looking for devices: {n} of {} addresses", state.total);
    }
    if state.running {
        return format!("Identifying {} of {found} devices", identified.min(found));
    }
    if state.stopped {
        return format!("Stopped. {} so far", devices(found));
    }
    if state.took.is_none() {
        return String::new();
    }
    let mut parts = vec![devices(found)];
    if let Some(s) = summary.filter(|s| !s.first_scan) {
        for (n, word) in [(s.new, "new"), (s.changed, "changed"), (s.gone, "gone")] {
            if n > 0 {
                parts.push(format!("{n} {word}"));
            }
        }
    }
    // "just now" under a minute, then "N min ago", "N h ago", "N days ago".
    let then = state.finished_ms.unwrap_or(now);
    parts.push(format!("scanned {}", ago_text(now / 1000, then / 1000)));
    parts.join(", ")
}

/// The rows of the network box's list: this computer's networks, then
/// remembered networks (newest first), then saved lists. A remembered
/// network this computer is on is the one row of that network, found by
/// its subnet and its router (`here`, by subnet; or `current`, the id of the
/// network the last scan was saved to): two sites with the same subnet stay
/// two rows. `now`: Unix milliseconds.
pub(super) fn box_items(
    interfaces: &[Interface],
    remembered: &[NetworkRow],
    saved: &[SavedTargets],
    now: i64,
    here: &HashMap<String, HereNet>,
    current: Option<i64>,
) -> Vec<BoxItem> {
    let mut rows: Vec<&NetworkRow> = remembered.iter().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.last_seen));
    let mut out = Vec::new();
    let mut listed: Vec<String> = Vec::new();
    let mut here_ids: Vec<i64> = Vec::new();
    for i in interfaces {
        let subnet = i.network.to_string();
        if listed.contains(&subnet) {
            continue;
        }
        let info = here.get(&subnet);
        let mac = info.and_then(|h| h.gateway_mac.as_deref());
        // The same subnet and the same router (or the network the last scan
        // was saved to): never the subnet alone.
        let row = rows.iter().find(|r| {
            r.subnet == subnet
                && (Some(r.id) == current
                    || mac.is_some_and(|m| {
                        r.gateway_mac
                            .as_deref()
                            .is_some_and(|g| g.eq_ignore_ascii_case(m))
                    }))
        });
        let name = row
            .map(|r| network_label(r))
            .filter(|n| *n != subnet)
            .or_else(|| info.and_then(|h| h.wifi.clone()))
            .unwrap_or_else(|| i.name.clone());
        out.push(BoxItem {
            kind: ItemKind::Here(row.map(|r| r.id)),
            title: subnet.clone(),
            note: format!("{name}, {THIS_COMPUTER} is on it"),
            target: subnet.clone(),
        });
        here_ids.extend(row.map(|r| r.id));
        listed.push(subnet);
    }
    for r in rows.iter().filter(|r| !here_ids.contains(&r.id)) {
        let ago = format!("scanned {}", ago_text(now / 1000, r.last_seen / 1000));
        let label = network_label(r);
        out.push(BoxItem {
            kind: ItemKind::Remembered(r.id),
            target: r.subnet.clone(),
            title: r.subnet.clone(),
            note: if label == r.subnet {
                ago
            } else {
                format!("{label}, {ago}")
            },
        });
    }
    for s in saved {
        out.push(BoxItem {
            kind: ItemKind::Saved(s.name.clone()),
            target: s.targets.clone(),
            title: s.name.clone(),
            note: s.targets.clone(),
        });
    }
    out
}

/// Takes what a question to the router found out into the device it is
/// about: names, MAC address, what it says it is, how long it has been
/// running, whether it routes. Ports, ping and last-seen times stay as
/// they were (the question checked none of them), and only what is empty is
/// filled.
pub(super) fn merge_asked(view: &mut DiscoveryView, d: Device) {
    if let Some(&i) = view.index.get(&d.addr) {
        merge_asked_into(&mut view.devices[i], d);
    }
}

fn merge_asked_into(old: &mut DiscoveredDevice, d: Device) {
    let new = opnterm_discovery::discovery::from_scan(d, old.last_seen, &[]);
    for n in new.names {
        if !old.names.contains(&n) {
            old.names.push(n);
        }
    }
    if old.name.is_none() {
        old.name = new.name;
    }
    if old.mac.is_none() && new.mac.is_some() {
        old.mac = new.mac;
        old.mac_source = new.mac_source;
        old.vendor = new.vendor;
    }
    if old.sys_descr.is_none() {
        old.sys_descr = new.sys_descr;
    }
    if old.uptime_s.is_none() {
        old.uptime_s = new.uptime_s;
    }
    old.gateway |= new.gateway;
    old.forwards |= new.forwards;
    old.refresh_guess();
}

/// What a question to the router makes of one event. It has no outcome for
/// settling, remembering or timing a scan: those are a scan's alone.
#[derive(Debug, Default, PartialEq)]
pub(super) struct AskStep {
    /// Devices whose SNMP details are merged into the listed ones.
    pub merge: Vec<Device>,
    /// Whether a router answered, when this event says.
    pub router_answered: Option<bool>,
    /// The question is over.
    pub finished: bool,
}

/// What an event of a question to the router does; events a scan sends and
/// a question does not use do nothing.
pub(super) fn ask_step(ev: ScanEvent) -> AskStep {
    match ev {
        ScanEvent::Updated(d) => AskStep {
            merge: vec![*d],
            ..AskStep::default()
        },
        ScanEvent::Asked { router_answered } => AskStep {
            router_answered: Some(router_answered),
            ..AskStep::default()
        },
        ScanEvent::Finished { devices, .. } => AskStep {
            merge: devices,
            finished: true,
            ..AskStep::default()
        },
        _ => AskStep::default(),
    }
}

/// Whether the question asks this device: one answering that has no MAC
/// address yet, or a router.
pub(super) fn worth_asking(d: &DiscoveredDevice) -> bool {
    d.answering && (d.mac.is_none() || d.gateway || d.forwards)
}

type Ask = Box<dyn Fn(String, &mut App)>;

/// Asks for the SNMP community the router is asked with.
struct CommunityDialog {
    field: Entity<TextField>,
    on_ask: Ask,
    error: Option<String>,
    _sub: Subscription,
}

impl EventEmitter<Dismissed> for CommunityDialog {}

impl Focusable for CommunityDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl CommunityDialog {
    fn new(on_ask: impl Fn(String, &mut App) + 'static, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new("public", cx).mono().masked());
        let sub = cx.subscribe(&field, |this: &mut Self, _, ev, cx| match ev {
            TextFieldEvent::Submit => this.ask(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {}
        });
        CommunityDialog {
            field,
            on_ask: Box::new(on_ask),
            error: None,
            _sub: sub,
        }
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let community = self.field.read(cx).text().trim().to_string();
        if community.is_empty() {
            self.error = Some("Enter the SNMP community.".into());
            cx.notify();
            return;
        }
        (self.on_ask)(community, cx);
        cx.emit(Dismissed);
    }
}

impl gpui::Render for CommunityDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        backdrop().child(
            modal_panel(380.0, &theme)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("Ask the router (SNMP)"),
                        )
                        .child(field("SNMP community", self.field.clone(), &theme))
                        .child(caption(
                            "Sent unencrypted on the network. Kept until OpnTerm locks or quits.",
                            &theme,
                        ))
                        .children(self.error.clone().map(|e| error_text(e, &theme))),
                )
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(
                            button("community-cancel", "Cancel", ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        )
                        .child(
                            button("community-ask", "Ask", ButtonKind::Primary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.ask(cx))),
                        ),
                ),
        )
    }
}

impl DiscoveryView {
    /// Devices answering that have no MAC address yet.
    fn missing_macs(&self) -> usize {
        self.devices
            .iter()
            .filter(|d| d.answering && d.mac.is_none() && d.addr.is_some_and(|a| !a.is_loopback()))
            .count()
    }

    /// "Ask the router (SNMP)": asks for the community when there is none.
    pub(super) fn ask_router(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        if self.community.read(cx).text().trim().is_empty() {
            let view = cx.weak_entity();
            let dialog = cx.new(|cx| {
                CommunityDialog::new(
                    move |community, cx| {
                        let _ = view.update(cx, |v, cx| {
                            v.community.update(cx, |f, cx| f.set_text(&community, cx));
                            v.ask_router_now(cx);
                        });
                    },
                    cx,
                )
            });
            self.modals.update(cx, |m, cx| m.show(dialog, cx));
        } else {
            self.ask_router_now(cx);
        }
    }

    /// Asks the router and the devices listed over SNMP, nothing else.
    fn ask_router_now(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let community = self.community.read(cx).text().trim().to_string();
        let devices: Vec<Device> = self
            .devices
            .iter()
            .filter(|d| worth_asking(d))
            .filter_map(|d| d.addr.map(Device::new))
            .collect();
        let Some(scanner) = self.scanner(cx) else {
            return;
        };
        self.rescan = None;
        self.router_note = None;
        self.run_kind = RunKind::Ask;
        self.state.running = true;
        self.state.asking = true;
        self.state.stopped = false;
        self.scan_id += 1;
        let id = self.scan_id;
        let this = cx.weak_entity();
        let inner = scanner.0.ask_snmp(
            devices,
            Community(community),
            cx,
            Box::new(move |ev, cx| {
                let _ = this.update(cx, |v: &mut DiscoveryView, cx| {
                    if v.scan_id == id && v.running.is_some() {
                        v.on_event(ev, cx)
                    }
                });
            }),
        );
        self.running = Some(ScanHandle::new(move || drop(inner)));
        cx.notify();
    }

    /// Puts a row of the network box's list into the box.
    fn pick_target(&mut self, target: &str, cx: &mut Context<Self>) {
        self.targets.update(cx, |f, cx| f.set_text(target, cx));
        self.net_open = false;
        self.net_menu = None;
        self.setup_error = None;
        self.refresh_summary(cx);
        cx.notify();
    }

    /// The top row: the network, Scan, Options, the status, the filter,
    /// Columns and Export.
    pub(super) fn render_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let running = self.running.is_some();
        let found = self.devices.iter().filter(|d| d.answering).count();
        let text = status_line(
            &self.state,
            found,
            self.state.identified.len(),
            self.scan_summary.as_ref(),
            opnterm_state::now_ms(),
        );
        let mut status = div()
            .id("disc-status")
            .flex_1()
            .min_w(px(80.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_color(theme.text_muted)
            .child(text);
        // Why the scan was not remembered.
        if let Some(why) = self.not_remembered.clone().filter(|_| !running) {
            status = status.tooltip(tooltip(why));
        }
        let scan = if running {
            button("disc-stop", "Stop", ButtonKind::Secondary, theme)
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        } else {
            let label = if self.state.took.is_some() || self.state.stopped {
                "Scan again"
            } else {
                "Scan"
            };
            button("disc-start", label, ButtonKind::Primary, theme)
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        };
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap(px(10.0))
            .child(div().w(px(280.0)).child(self.render_net(theme, cx)))
            .child(scan)
            .child(self.render_options_button(theme, cx))
            .child(status)
            .children(
                super::shown_count(
                    self.rows.len(),
                    self.devices.len(),
                    !self.filter.read(cx).text().trim().is_empty() || self.kind_filter.is_some(),
                )
                .map(|t| {
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_color(theme.text_muted)
                        .child(t)
                }),
            )
            .child(
                div()
                    .w(px(220.0))
                    .min_w(px(90.0))
                    .flex_shrink(1.0)
                    .child(self.filter.clone()),
            )
            .child(self.render_columns_button(theme, cx))
            .child(div().w(px(112.0)).child(self.render_export(theme, cx)))
    }

    /// Export as a spreadsheet or as full details.
    fn render_export(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let item = |label: &'static str, json: bool| {
            let this = cx.entity().downgrade();
            DropdownItem::new(label, false, move |_, _, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.menu = None;
                    v.export(json, cx);
                });
            })
        };
        let (t, d) = (cx.entity().downgrade(), cx.entity().downgrade());
        dropdown(
            "disc-export",
            "Export",
            self.menu == Some(Menu::Export),
            !self.rows.is_empty(),
            vec![
                item("Spreadsheet (CSV)", false),
                item("Full details (JSON)", true),
            ],
            move |_, _, cx| {
                let _ = t.update(cx, |v, cx| {
                    v.menu = (v.menu != Some(Menu::Export)).then_some(Menu::Export);
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = d.update(cx, |v, cx| {
                    if v.menu == Some(Menu::Export) {
                        v.menu = None;
                        cx.notify();
                    }
                });
            },
            theme,
        )
    }

    /// The network box: type any network, or pick one from the list.
    fn render_net(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let running = self.running.is_some();
        let mut wrap = div()
            .id("disc-net")
            .relative()
            .child(self.targets.clone())
            .child(
                div()
                    .absolute()
                    .right(px(10.0))
                    .top(px(8.0))
                    .text_color(theme.text_muted)
                    .child("\u{25be}"),
            )
            // The field keeps clicks to itself, so the press is caught here,
            // before it, and handled after the field has taken it.
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                if this.running.is_some() || this.net_open {
                    return;
                }
                let fresh = !this.targets.focus_handle(cx).is_focused(window);
                cx.defer_in(window, move |this, window, cx| {
                    this.net_open = true;
                    this.read_here(cx);
                    this.targets.update(cx, |f, cx| {
                        f.focus(window, cx);
                        if fresh {
                            f.select_all(cx);
                        }
                    });
                    cx.notify();
                });
            }));
        if !self.net_open || running {
            return div().child(wrap);
        }
        let now = self.targets_text(cx);
        let items = box_items(
            &self.interfaces,
            &self.known_nets,
            &self.prefs.saved_targets,
            opnterm_state::now_ms(),
            &self.here,
            self.network.as_ref().map(|(n, ..)| n.id),
        );
        let mut list = div()
            .id("disc-net-list")
            .occlude()
            .flex()
            .flex_col()
            .w(px(400.0))
            .max_h(px(360.0))
            .overflow_y_scroll()
            .p(px(4.0))
            .rounded(px(8.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_color(theme.text)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.net_open = false;
                this.net_menu = None;
                cx.notify();
            }));
        if items.is_empty() {
            list = list.child(
                caption(
                    format!("{THIS_COMPUTER_TITLE} has no network connection."),
                    theme,
                )
                .px(px(8.0))
                .py(px(7.0)),
            );
        }
        for (i, item) in items.into_iter().enumerate() {
            let selected = item.target == now;
            list = list.child(self.render_net_item(i, item, selected, theme, cx));
        }
        list = list.child(
            caption(
                "Or type any network, range or address, then press Return.",
                theme,
            )
            .px(px(8.0))
            .py(px(7.0)),
        );
        wrap = wrap.child(
            div()
                .absolute()
                .top(px(38.0))
                .left_0()
                .child(deferred(anchored().snap_to_window().child(list)).with_priority(1)),
        );
        div().child(wrap)
    }
}

impl DiscoveryView {
    /// One row of the network box's list. Remembered networks and saved
    /// lists have a "..." that swaps the row's note for their choices.
    fn render_net_item(
        &self,
        i: usize,
        item: BoxItem,
        selected: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let menu_open = self.net_menu == Some(i);
        let has_menu = match &item.kind {
            ItemKind::Here(id) => id.is_some(),
            _ => true,
        };
        let remembered_id = match &item.kind {
            ItemKind::Here(Some(id)) | ItemKind::Remembered(id) => Some(*id),
            _ => None,
        };
        let swallow = |d: gpui::Stateful<gpui::Div>| {
            d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let mut row = div()
            .id(("disc-net-item", i))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .when(selected, |d| d.bg(theme.accent_soft))
            .hover(|s| s.bg(theme.bg_input))
            .child(
                div()
                    .w(px(124.0))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(item.title.clone()),
            );
        if menu_open {
            let mut choices = div().flex().flex_row().gap(px(6.0)).flex_1().justify_end();
            if let Some(id) = remembered_id {
                let current = self
                    .known_nets
                    .iter()
                    .find(|n| n.id == id)
                    .and_then(|n| n.name.clone())
                    .unwrap_or_default();
                let label = self
                    .known_nets
                    .iter()
                    .find(|n| n.id == id)
                    .map(network_label)
                    .unwrap_or_else(|| item.title.clone());
                choices = choices
                    .child(swallow(
                        small(("disc-net-rename", i), "Rename\u{2026}", theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.net_open = false;
                                this.net_menu = None;
                                this.rename_network(id, current.clone(), cx);
                            }),
                        ),
                    ))
                    .child(swallow(
                        small(("disc-net-forget", i), "Forget\u{2026}", theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.net_open = false;
                                this.net_menu = None;
                                this.confirm_forget(Some((id, label.clone())), cx);
                            }),
                        ),
                    ));
            } else if let ItemKind::Saved(name) = &item.kind {
                let name = name.clone();
                choices = choices.child(swallow(
                    small(("disc-net-forget", i), "Forget list", theme).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.net_menu = None;
                            this.set_prefs(cx, |p| p.forget_targets(&name));
                            cx.notify();
                        },
                    )),
                ));
            }
            row = row.child(choices);
        } else {
            row = row.child(
                caption(item.note.clone(), theme)
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis(),
            );
        }
        if has_menu {
            row = row.child(swallow(
                div()
                    .id(("disc-net-more", i))
                    .flex_shrink_0()
                    .px(px(6.0))
                    .rounded(px(4.0))
                    .text_color(theme.text_muted)
                    .hover(|s| s.bg(theme.bg).text_color(theme.text))
                    .child("\u{2026}")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.net_menu = (this.net_menu != Some(i)).then_some(i);
                        cx.notify();
                    })),
            ));
        }
        let target = item.target;
        row.on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.pick_target(&target, cx);
        }))
    }

    /// Says what to expect of a network this computer is not on, and
    /// offers to ask the router for the MAC addresses it knows.
    pub(super) fn render_away(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let scanned = self.state.took.is_some() || self.running.is_some();
        if !self.away || !scanned {
            return None;
        }
        let running = self.running.is_some();
        let missing = self.missing_macs();
        let row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap(px(12.0))
            .text_size(px(12.5))
            .text_color(theme.text_muted);
        let row = if running || missing == 0 {
            row.child(page::away_text(THIS_COMPUTER_TITLE, 0))
        } else {
            row.child(page::away_text(THIS_COMPUTER_TITLE, missing))
                .child(
                    button(
                        "disc-ask-router",
                        "Ask the router (SNMP)",
                        ButtonKind::Secondary,
                        theme,
                    )
                    .h(px(26.0))
                    .px(px(10.0))
                    .text_size(px(12.0))
                    .on_click(cx.listener(|this, _, _, cx| this.ask_router(cx))),
                )
        };
        Some(
            row.children(
                self.router_note
                    .clone()
                    .map(|n| div().text_color(theme.warning).child(n)),
            ),
        )
    }

    /// What needs saying under the top row: a mistake in the setup, a
    /// network that cannot be reached, and what the scan noticed.
    pub(super) fn render_messages(&self, theme: &Theme) -> Option<gpui::Div> {
        let problem = self
            .summary
            .clone()
            .filter(|(_, problem)| *problem)
            .map(|(text, _)| text);
        if self.setup_error.is_none() && problem.is_none() && self.notes.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap(px(4.0))
                .children(self.setup_error.clone().map(|e| error_text(e, theme)))
                .children(problem.map(|p| error_text(p, theme)))
                .children(self.notes.iter().map(|n| {
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.warning)
                        .child(n.clone())
                })),
        )
    }

    pub(super) fn close_options(&mut self, cx: &mut Context<Self>) {
        self.options_open = false;
        cx.notify();
    }

    /// "Options…" and, when open, its panel over the page: the table keeps
    /// its room.
    fn render_options_button(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let open = self.options_open;
        let button = button(
            "disc-options",
            "Options\u{2026}",
            ButtonKind::Secondary,
            theme,
        )
        .when(open, |b| b.border_color(theme.accent))
        // The press lands outside the panel and closes it: remember that it
        // was open, or the click would open it again.
        .capture_any_mouse_down(cx.listener(|this, _, _, _| {
            this.options_pressed_open = this.options_open;
        }))
        .on_click(cx.listener(|this, _, _, cx| {
            this.options_open = !this.options_pressed_open;
            cx.notify();
        }));
        let wrap = div().relative().flex_shrink_0().child(button);
        if !open {
            return wrap;
        }
        wrap.child(
            div().absolute().top(px(38.0)).left_0().child(
                deferred(
                    anchored()
                        .snap_to_window()
                        .child(self.render_options(theme, cx)),
                )
                .with_priority(1),
            ),
        )
    }

    /// The Options panel: which ports, SNMP, how many checks at once, and
    /// what to keep.
    fn render_options(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let running = self.running.is_some();
        let own = self.prefs.ports == opnterm_state::discovery::PortPreset::Custom;
        let mut presets = segments(theme);
        for (i, p) in opnterm_state::discovery::PortPreset::ALL
            .into_iter()
            .enumerate()
        {
            presets = presets.child(
                segment(
                    ("disc-ports", i),
                    p.label(),
                    self.prefs.ports == p,
                    true,
                    theme,
                )
                .tooltip(tooltip(p.tip()))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_ports(p, cx))),
            );
        }
        let clear = small("disc-clear", "Clear the list", theme).tooltip(tooltip(
            "Empty the table. Remembered networks and your names, types and notes stay.",
        ));
        let clear = if running || self.devices.is_empty() {
            disabled(clear)
        } else {
            clear.on_click(cx.listener(|this, _, _, cx| {
                this.close_options(cx);
                this.clear(cx);
            }))
        };
        let forget_all = small("disc-forget-all", "Forget all networks\u{2026}", theme)
            .tooltip(tooltip("Forget every remembered network and its devices"));
        let forget_all = if self.remembered.unwrap_or(0) == 0 {
            disabled(forget_all)
        } else {
            forget_all.on_click(cx.listener(|this, _, _, cx| {
                this.close_options(cx);
                this.confirm_forget(None, cx);
            }))
        };
        div()
            .id("disc-options-panel")
            .occlude()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .w(px(400.0))
            .p(px(14.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg_panel)
            .shadow_lg()
            .text_color(theme.text)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_options(cx)))
            .child(field("What to look for on each device", presets, theme))
            .when(own, |d| {
                d.child(field("Ports", self.custom_ports.clone(), theme))
            })
            .child(
                checkbox(
                    "disc-snmp",
                    self.snmp,
                    true,
                    "Ask routers, switches and printers (SNMP)",
                    theme,
                )
                .tooltip(tooltip(
                    "SNMP v2c sends the community in clear text to each device found, and to \
                     this computer's gateway for a network behind a router. It gives names, and \
                     MAC addresses across routers.",
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.snmp = !this.snmp;
                    cx.notify();
                })),
            )
            .when(self.snmp, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(field("SNMP community", self.community.clone(), theme))
                        .child(caption(
                            "Sent unencrypted on the network. Kept until OpnTerm locks or quits.",
                            theme,
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(18.0))
                    .child(field("Checks at once", self.parallel.clone(), theme).w(px(110.0)))
                    .child(
                        checkbox(
                            "disc-keep",
                            self.prefs.keep_results,
                            !running,
                            "Keep earlier results",
                            theme,
                        )
                        .h(px(32.0))
                        .tooltip(tooltip(
                            "On: each scan adds to the devices already listed. Off: each scan \
                             starts with an empty table.",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_prefs(cx, |p| p.keep_results = !p.keep_results);
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        small("disc-save-list", "Save this list\u{2026}", theme).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.close_options(cx);
                                this.save_list(cx);
                            }),
                        ),
                    )
                    .child(clear)
                    .child(forget_all),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn iface(name: &str, a: [u8; 4], prefix: u8) -> Interface {
        let addr = Ipv4Addr::from(a);
        Interface {
            name: name.into(),
            addr,
            network: opnterm_scan::Network::new(addr, prefix).unwrap(),
        }
    }

    fn row(id: i64, subnet: &str, name: Option<&str>, last_seen: i64) -> NetworkRow {
        NetworkRow {
            id,
            subnet: subnet.into(),
            gateway_mac: None,
            wifi: None,
            name: name.map(str::to_string),
            first_seen: 0,
            last_seen,
            devices: 3,
        }
    }

    fn running(total: usize, checked: usize) -> ScanState {
        ScanState {
            running: true,
            total,
            checked,
            ..ScanState::default()
        }
    }

    #[test]
    fn looking_counts_the_addresses_checked() {
        assert_eq!(
            status_line(&running(254, 120), 5, 0, None, 0),
            "Looking for devices: 120 of 254 addresses"
        );
    }

    #[test]
    fn many_ports_keep_the_count_moving() {
        // 3 of 10 ports tried on 254 addresses: about 76 looked at.
        let mut s = running(254, 0);
        s.ports = Some((3, 10));
        assert_eq!(
            status_line(&s, 0, 0, None, 0),
            "Looking for devices: 76 of 254 addresses"
        );
        // The addresses checked count when they are ahead.
        s.checked = 200;
        assert_eq!(
            status_line(&s, 0, 0, None, 0),
            "Looking for devices: 200 of 254 addresses"
        );
    }

    #[test]
    fn identifying_counts_the_devices() {
        let mut s = running(254, 254);
        s.naming = true;
        assert_eq!(
            status_line(&s, 17, 12, None, 0),
            "Identifying 12 of 17 devices"
        );
    }

    #[test]
    fn a_finished_scan_says_what_changed() {
        let s = ScanState {
            total: 254,
            took: Some(std::time::Duration::from_secs(4)),
            finished_ms: Some(0),
            ..ScanState::default()
        };
        let sum = ScanSummary {
            new: 3,
            changed: 0,
            gone: 1,
            first_scan: false,
        };
        assert_eq!(
            status_line(&s, 17, 17, Some(&sum), 0),
            "17 devices, 3 new, 1 gone, scanned just now"
        );
        assert_eq!(
            status_line(&s, 17, 17, None, 0),
            "17 devices, scanned just now"
        );
        assert_eq!(status_line(&s, 1, 1, None, 0), "1 device, scanned just now");
        let first = ScanSummary {
            new: 17,
            first_scan: true,
            ..ScanSummary::default()
        };
        assert_eq!(
            status_line(&s, 17, 17, Some(&first), 0),
            "17 devices, scanned just now"
        );
    }

    #[test]
    fn the_age_of_the_scan_is_said_and_moves_on() {
        let s = ScanState {
            took: Some(std::time::Duration::from_secs(4)),
            finished_ms: Some(1_000_000),
            ..ScanState::default()
        };
        let at = |later_ms: i64| status_line(&s, 3, 3, None, 1_000_000 + later_ms);
        assert_eq!(at(0), "3 devices, scanned just now");
        assert_eq!(at(59_000), "3 devices, scanned just now");
        assert_eq!(at(60_000), "3 devices, scanned 1 min ago");
        assert_eq!(at(5 * 60_000), "3 devices, scanned 5 min ago");
        assert_eq!(at(2 * 3_600_000), "3 devices, scanned 2 h ago");
        assert_eq!(at(3 * 86_400_000), "3 devices, scanned 3 days ago");
    }

    #[test]
    fn a_stopped_scan_says_so() {
        let s = ScanState {
            stopped: true,
            total: 254,
            ..ScanState::default()
        };
        assert_eq!(status_line(&s, 9, 0, None, 0), "Stopped. 9 devices so far");
        assert_eq!(status_line(&s, 1, 0, None, 0), "Stopped. 1 device so far");
    }

    #[test]
    fn nothing_is_said_before_the_first_scan() {
        assert_eq!(status_line(&ScanState::default(), 0, 0, None, 0), "");
    }

    #[test]
    fn asking_the_router_is_said() {
        let s = ScanState {
            running: true,
            asking: true,
            ..ScanState::default()
        };
        assert_eq!(
            status_line(&s, 17, 0, None, 0),
            "Asking the router and devices (SNMP)"
        );
    }

    fn gw(list: &[(&str, &str)]) -> HashMap<String, HereNet> {
        list.iter()
            .map(|(s, m)| {
                (
                    s.to_string(),
                    HereNet {
                        gateway_mac: Some(m.to_string()),
                        wifi: None,
                    },
                )
            })
            .collect()
    }

    fn row_via(id: i64, mac: &str, name: &str, last_seen: i64) -> NetworkRow {
        let mut r = row(id, "192.168.1.0/24", Some(name), last_seen);
        r.gateway_mac = Some(mac.into());
        r
    }

    #[test]
    fn the_same_subnet_at_two_sites_is_two_rows() {
        let ifaces = [iface("en0", [192, 168, 1, 20], 24)];
        let home = row_via(1, "aa:aa:aa:00:00:01", "Home", 100);
        // The office was scanned more recently.
        let office = row_via(2, "bb:bb:bb:00:00:02", "Office", 200);
        let rows = [home, office];
        let items = box_items(
            &ifaces,
            &rows,
            &[],
            1_000,
            &gw(&[("192.168.1.0/24", "aa:aa:aa:00:00:01")]),
            None,
        );
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!(items[0].kind, ItemKind::Here(Some(1)));
        assert_eq!(items[0].note, format!("Home, {THIS_COMPUTER} is on it"));
        assert_eq!(items[1].kind, ItemKind::Remembered(2));
        assert!(items[1].note.starts_with("Office, scanned"));
        // At the office the other way round.
        let items = box_items(
            &ifaces,
            &rows,
            &[],
            1_000,
            &gw(&[("192.168.1.0/24", "bb:bb:bb:00:00:02")]),
            None,
        );
        assert_eq!(items[0].kind, ItemKind::Here(Some(2)));
        assert_eq!(items[1].kind, ItemKind::Remembered(1));
        // On a network with another router: neither is this one.
        let items = box_items(
            &ifaces,
            &rows,
            &[],
            1_000,
            &gw(&[("192.168.1.0/24", "cc:cc:cc:00:00:03")]),
            None,
        );
        assert_eq!(items[0].kind, ItemKind::Here(None));
        assert_eq!(items.len(), 3);
    }

    #[test]
    fn the_list_goes_here_then_remembered_then_saved() {
        let ifaces = [iface("en0", [192, 168, 1, 20], 24)];
        let mut here = row(1, "192.168.1.0/24", Some("Home"), 900_000_000);
        here.wifi = Some("Cafe".into());
        let away = row(2, "10.1.1.0/24", None, 1_000_000_000 - 3 * 86_400_000);
        let saved = [SavedTargets {
            name: "Lab".into(),
            targets: "10.2.0.1-20".into(),
        }];
        let now = 1_000_000_000;
        let items = box_items(
            &ifaces,
            &[away.clone(), here],
            &saved,
            now,
            &gw(&[]),
            Some(1),
        );
        assert_eq!(items.len(), 3, "{items:?}");
        assert_eq!(items[0].kind, ItemKind::Here(Some(1)));
        assert_eq!(items[0].target, "192.168.1.0/24");
        assert_eq!(items[0].note, format!("Home, {THIS_COMPUTER} is on it"));
        assert_eq!(items[1].kind, ItemKind::Remembered(2));
        assert_eq!(items[1].target, "10.1.1.0/24");
        assert_eq!(items[1].note, "scanned 3 days ago");
        assert_eq!(items[2].kind, ItemKind::Saved("Lab".into()));
        assert_eq!(items[2].target, "10.2.0.1-20");
        assert_eq!(items[2].title, "Lab");
    }

    #[test]
    fn a_network_this_computer_is_on_is_listed_once() {
        let ifaces = [iface("en0", [192, 168, 1, 20], 24)];
        let items = box_items(
            &ifaces,
            &[row(1, "192.168.1.0/24", None, 0)],
            &[],
            1_000_000,
            &gw(&[]),
            Some(1),
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, ItemKind::Here(Some(1)));
        assert_eq!(items[0].note, format!("en0, {THIS_COMPUTER} is on it"));
    }

    #[test]
    fn the_most_recent_remembered_network_comes_first() {
        let items = box_items(
            &[],
            &[
                row(1, "10.0.0.0/24", None, 10),
                row(2, "10.0.1.0/24", None, 20),
            ],
            &[],
            30,
            &gw(&[]),
            None,
        );
        let ids: Vec<_> = items.iter().map(|i| i.kind.clone()).collect();
        assert_eq!(ids, [ItemKind::Remembered(2), ItemKind::Remembered(1)]);
    }

    #[test]
    fn an_answer_from_the_router_changes_only_what_it_says() {
        let addr = Ipv4Addr::new(10, 0, 0, 7);
        let mut old = opnterm_discovery::discovery::from_scan(Device::new(addr), 5, &[]);
        old.ping = true;
        old.open_ports = vec![22, 80];
        old.last_seen = 5;
        let mut asked = Device::new(addr);
        asked.mac = Some("a4:83:e7:01:02:03".parse().unwrap());
        asked.sys_descr = Some("Switch".into());
        asked.uptime_s = Some(90);
        asked.forwards = true;
        merge_asked_into(&mut old, asked.clone());
        assert_eq!(old.mac.as_deref(), Some("a4:83:e7:01:02:03"));
        assert_eq!(old.sys_descr.as_deref(), Some("Switch"));
        assert_eq!(old.uptime_s, Some(90));
        assert!(old.forwards);
        // Not checked by the question: left alone.
        assert!(old.ping);
        assert_eq!(old.open_ports, [22, 80]);
        assert_eq!(old.last_seen, 5);
    }

    #[test]
    fn a_question_to_the_router_only_merges() {
        let d = || Device::new(Ipv4Addr::new(10, 0, 0, 1));
        assert_eq!(ask_step(ScanEvent::Updated(Box::new(d()))).merge.len(), 1);
        let done = ask_step(ScanEvent::Finished {
            devices: vec![d(), d()],
            ping_available: true,
            refusals_ignored: false,
        });
        assert_eq!(done.merge.len(), 2);
        assert!(done.finished);
        let asked = ask_step(ScanEvent::Asked {
            router_answered: false,
        });
        assert_eq!(asked.router_answered, Some(false));
        // Scan events do nothing at all: nothing settles, remembers or is
        // timed (the step has no such outcome).
        for ev in [
            ScanEvent::Progress { done: 1, total: 2 },
            ScanEvent::Checked(vec![]),
            ScanEvent::Ports { done: 1, total: 2 },
            ScanEvent::Answered(Box::new(d())),
            ScanEvent::Found { devices: vec![d()] },
        ] {
            assert_eq!(ask_step(ev), AskStep::default());
        }
    }

    #[test]
    fn only_devices_missing_something_are_asked() {
        let mut known = opnterm_discovery::discovery::from_scan(
            Device::new(Ipv4Addr::new(10, 0, 0, 2)),
            0,
            &[],
        );
        known.answering = true;
        known.mac = Some("a4:83:e7:01:02:03".into());
        let mut bare = known.clone();
        bare.mac = None;
        let mut router = known.clone();
        router.gateway = true;
        assert!(!worth_asking(&known));
        assert!(worth_asking(&bare));
        assert!(worth_asking(&router));
    }
}
