// SPDX-License-Identifier: GPL-3.0-or-later
//! "Scan network": pick a subnet (from this Mac's interfaces or typed),
//! see whether it is reachable, scan it, tick the devices to add and add
//! them as hosts in the chosen folder. Devices are listed when the sweep
//! ends and their names fill in as they arrive. The app installs a
//! [`NetworkScanner`] that runs the scan on its async runtime; rows, names
//! and texts live in `opnterm-state` (`scan_import`).

use std::net::Ipv4Addr;
use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use opnterm_core::ids::{FolderId, WorkspaceId};
use opnterm_core::model::Protocol;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::words::THIS_COMPUTER_TITLE;
use opnterm_scan::{
    Community, Device, Interface, ScanEvent, ScanOptions, Targets, interfaces, reach,
};
use opnterm_state::{
    AppData, FoundDevice, ScanRow, add_label, added_text, answered_text, found_text,
    hosts_from_rows, maybe_saved_text, names_text, scan_rows, update_row,
};

use crate::dialogs::Dismissed;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, checkbox, disabled, error_text, field, modal_footer, modal_panel,
    pill, segment, segments,
};

/// Called with each event of a running scan.
pub type ScanEvents = Box<dyn FnMut(ScanEvent, &mut App)>;

/// Stops a running scan when dropped.
pub struct ScanHandle(Option<Box<dyn FnOnce()>>);

impl ScanHandle {
    pub fn new(cancel: impl FnOnce() + 'static) -> Self {
        ScanHandle(Some(Box::new(cancel)))
    }
}

impl Drop for ScanHandle {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            cancel();
        }
    }
}

/// Runs scans on the app's async runtime (the UI crate has none).
pub trait NetworkScanner {
    fn start(
        &self,
        targets: Vec<Ipv4Addr>,
        opts: ScanOptions,
        cx: &mut App,
        on_event: ScanEvents,
    ) -> ScanHandle;
}

/// The installed [`NetworkScanner`], as a GPUI global.
#[derive(Clone)]
pub struct ScannerHandle(pub Rc<dyn NetworkScanner>);

impl Global for ScannerHandle {}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Setup,
    Scanning { done: usize, total: usize },
    Results,
    Done(String),
}

pub struct ScanDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    target: Option<FolderId>,
    target_name: String,
    interfaces: Vec<Interface>,
    subnet: Entity<TextField>,
    /// Ask SNMP devices for their names, for this scan only.
    snmp: bool,
    community: Entity<TextField>,
    step: Step,
    rows: Vec<ScanRow>,
    /// Names are still being looked up for the listed devices.
    naming: bool,
    /// Counts scans, so events still queued from a stopped one are ignored.
    scan_id: u64,
    /// Notes about how the scan ran (no ping, refusals ignored).
    notes: Vec<String>,
    error: Option<String>,
    running: Option<ScanHandle>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for ScanDialog {}

impl Focusable for ScanDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.step {
            Step::Setup => self.subnet.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl ScanDialog {
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        target: Option<FolderId>,
        target_name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let interfaces = interfaces();
        // Start with the first interface's subnet (usually Wi-Fi or Ethernet).
        let initial = interfaces
            .iter()
            .find(|i| i.network.prefix() >= 16)
            .map(|i| i.network.to_string())
            .unwrap_or_default();
        let subnet = cx.new(|cx| {
            TextField::new(&initial, cx)
                .mono()
                .placeholder("192.168.1.0/24 or 10.0.9.10-50")
        });
        let community = cx.new(|cx| TextField::new("", cx).mono().masked().placeholder("public"));
        let subs = vec![
            cx.subscribe(&community, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.start(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {}
            }),
            cx.subscribe(&subnet, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.start(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {
                    this.error = None;
                    cx.notify();
                }
            }),
        ];
        ScanDialog {
            data,
            workspace,
            target,
            target_name,
            interfaces,
            subnet,
            snmp: false,
            community,
            step: Step::Setup,
            rows: Vec::new(),
            naming: false,
            scan_id: 0,
            notes: Vec::new(),
            error: None,
            running: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn targets(&self, cx: &App) -> Result<Targets, String> {
        Targets::parse(self.subnet.read(cx).text())
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.step != Step::Setup {
            return;
        }
        let addrs = match self.targets(cx).and_then(|t| t.addresses()) {
            Ok(a) => a,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let Some(scanner) = cx.try_global::<ScannerHandle>().cloned() else {
            self.error = Some("Scanning is not available in this build.".into());
            cx.notify();
            return;
        };
        let total = addrs.len();
        let community = self.community.read(cx).text().trim().to_string();
        let opts = ScanOptions {
            snmp: self.snmp.then(|| {
                Community(if community.is_empty() {
                    "public".into()
                } else {
                    community
                })
            }),
            ..ScanOptions::default()
        };
        self.error = None;
        self.rows.clear();
        self.notes.clear();
        self.naming = false;
        self.step = Step::Scanning { done: 0, total };
        self.scan_id += 1;
        let id = self.scan_id;
        let this = cx.weak_entity();
        let handle = scanner.0.start(
            addrs,
            opts,
            cx,
            Box::new(move |ev, cx| {
                let _ = this.update(cx, |d: &mut ScanDialog, cx| {
                    if d.scan_id == id {
                        d.on_event(ev, cx)
                    }
                });
            }),
        );
        self.running = Some(handle);
        cx.notify();
    }

    fn on_event(&mut self, ev: ScanEvent, cx: &mut Context<Self>) {
        // Events count while scanning, and while names fill in the list.
        match self.step {
            Step::Scanning { .. } => {}
            Step::Results if self.running.is_some() => {}
            _ => return,
        }
        match ev {
            ScanEvent::Progress { done, total } => {
                if matches!(self.step, Step::Scanning { .. }) {
                    self.step = Step::Scanning { done, total };
                }
            }
            ScanEvent::Found { devices } => {
                let data = self.data.clone();
                // Matched against nothing when the workspace was locked.
                let empty = WorkspaceSnapshot::default();
                let snap = data.read(cx).snapshot(self.workspace).unwrap_or(&empty);
                self.rows = scan_rows(devices.into_iter().map(found_device).collect(), snap);
                self.naming = true;
                self.step = Step::Results;
            }
            ScanEvent::Updated(device) => {
                let data = self.data.clone();
                // Matched against nothing when the workspace was locked.
                let empty = WorkspaceSnapshot::default();
                let snap = data.read(cx).snapshot(self.workspace).unwrap_or(&empty);
                let device = found_device(*device);
                if let Some(row) = self.rows.iter_mut().find(|r| r.device.addr == device.addr) {
                    update_row(row, device, snap);
                }
            }
            ScanEvent::Finished {
                devices,
                ping_available,
                refusals_ignored,
            } => {
                self.running = None;
                self.naming = false;
                let data = self.data.clone();
                // Matched against nothing when the workspace was locked.
                let empty = WorkspaceSnapshot::default();
                let snap = data.read(cx).snapshot(self.workspace).unwrap_or(&empty);
                if self.rows.is_empty() {
                    self.rows = scan_rows(devices.into_iter().map(found_device).collect(), snap);
                } else {
                    for d in devices {
                        let d = found_device(d);
                        if let Some(row) = self.rows.iter_mut().find(|r| r.device.addr == d.addr) {
                            update_row(row, d, snap);
                        }
                    }
                }
                self.notes.clear();
                if !ping_available {
                    self.notes.push(
                        "Ping is not available here, so only ports were checked. Devices \
                         that answer nothing but ping were not found."
                            .into(),
                    );
                }
                if refusals_ignored {
                    self.notes.push(
                        "Almost every address refused connections, which usually means a \
                         firewall answers for them. Only devices with an open port or that \
                         answered ping are listed."
                            .into(),
                    );
                }
                self.step = Step::Results;
            }
        }
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.running = None;
        self.naming = false;
        self.step = Step::Setup;
        cx.notify();
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let Some(snap) = self.data.read(cx).snapshot(self.workspace).cloned() else {
            self.error = Some("The workspace is locked.".into());
            cx.notify();
            return;
        };
        let hosts = hosts_from_rows(&self.rows, self.workspace, self.target, &snap);
        if hosts.is_empty() {
            return;
        }
        let ws = self.workspace;
        let r = self.data.update(cx, |d, cx| {
            let r = d.save_hosts(ws, &hosts);
            cx.notify();
            r
        });
        match r {
            Ok(()) => {
                // Names still coming in are not waited for.
                self.running = None;
                self.naming = false;
                self.step = Step::Done(added_text(hosts.len(), &self.target_name));
            }
            Err(e) => self.error = Some(format!("Could not save the hosts: {e}")),
        }
        cx.notify();
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        match self.step {
            Step::Setup => self.start(cx),
            Step::Scanning { .. } => {}
            Step::Results => self.add(cx),
            Step::Done(_) => cx.emit(Dismissed),
        }
    }

    fn render_setup(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut body = div().flex().flex_col().gap(px(14.0)).child(
            div()
                .text_color(theme.text_muted)
                .child("Find devices on a network and add them as hosts."),
        );
        let current = self.subnet.read(cx).text().trim().to_string();
        if self.interfaces.is_empty() {
            body = body.child(div().text_color(theme.warning).child(format!(
                "{THIS_COMPUTER_TITLE} has no network connection. You can still type a subnet."
            )));
        } else {
            let mut list = segments(theme).flex_wrap();
            for (i, iface) in self.interfaces.iter().enumerate() {
                let net = iface.network.to_string();
                let selected = current == net;
                list = list.child(
                    segment(("iface", i), iface.label(), selected, true, theme)
                        .flex_none()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.subnet.update(cx, |f, cx| f.set_text(&net, cx));
                            this.error = None;
                            cx.notify();
                        })),
                );
            }
            body = body.child(field(
                format!("{THIS_COMPUTER_TITLE}\u{2019}s networks"),
                list,
                theme,
            ));
        }
        body = body.child(field("Subnet or range", self.subnet.clone(), theme));
        body = body.child(
            checkbox(
                "scan-snmp",
                self.snmp,
                true,
                div().child("Also ask SNMP devices (switches, printers) for their names"),
                theme,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.snmp = !this.snmp;
                cx.notify();
            })),
        );
        if self.snmp {
            body = body
                .child(field(
                    "SNMP community (for this scan only)",
                    self.community.clone(),
                    theme,
                ))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .child("SNMP v2c sends the community in clear text to each device found."),
                );
        }
        // What would be scanned, and whether it can be reached.
        match self.targets(cx) {
            Ok(t) => {
                let r = reach(t.first(), &self.interfaces);
                let count = match t.count() {
                    1 => "1 address".to_string(),
                    n => format!("{n} addresses"),
                };
                let color = if r.reachable() {
                    theme.text_muted
                } else {
                    theme.danger
                };
                body = body.child(
                    div()
                        .text_color(color)
                        .child(format!("{count}. {}", r.describe(&t.to_string()))),
                );
            }
            Err(_) if current.is_empty() => {}
            Err(e) => body = body.child(div().text_color(theme.text_muted).child(e)),
        }
        body
    }

    fn render_scanning(&self, done: usize, total: usize, theme: &Theme) -> gpui::Div {
        let frac = if total == 0 {
            1.0
        } else {
            done as f32 / total as f32
        };
        let text = format!("Checked {done} of {total} addresses\u{2026}");
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().text_color(theme.text_muted).child(text))
            .child(
                div()
                    .h(px(6.0))
                    .w_full()
                    .rounded(px(3.0))
                    .bg(theme.bg_input)
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(frac.clamp(0.0, 1.0)))
                            .rounded(px(3.0))
                            .bg(theme.accent),
                    ),
            )
    }

    fn render_results(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut body = div().flex().flex_col().gap(px(10.0)).child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(found_text(&self.rows)),
                )
                .when(self.naming, |d| {
                    d.child(
                        div()
                            .text_color(theme.text_muted)
                            .child("Looking up names\u{2026}"),
                    )
                })
                .when(!self.rows.is_empty(), |d| {
                    let link = |id: &'static str, label: &'static str| {
                        div()
                            .id(id)
                            .text_color(theme.accent)
                            .cursor_pointer()
                            .child(label)
                    };
                    d.child(link("select-all", "Select all").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.rows.iter_mut().for_each(|r| r.selected = true);
                            cx.notify();
                        },
                    )))
                    .child(
                        link("select-none", "None").on_click(cx.listener(|this, _, _, cx| {
                            this.rows.iter_mut().for_each(|r| r.selected = false);
                            cx.notify();
                        })),
                    )
                }),
        );
        for n in &self.notes {
            body = body.child(div().text_color(theme.warning).child(n.clone()));
        }
        if self.rows.is_empty() {
            return body.child(div().text_color(theme.text_muted).child(
                "Check the subnet, or try a device you know is on: some devices answer \
                 neither ping nor the ports OpnTerm tries.",
            ));
        }
        let mut list = div()
            .id("scan-results")
            .flex()
            .flex_col()
            .max_h(px(320.0))
            .overflow_y_scroll()
            .rounded(px(9.0))
            .border_1()
            .border_color(theme.border);
        for (i, row) in self.rows.iter().enumerate() {
            let label = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .child(
                    div()
                        .w(px(118.0))
                        .flex_shrink_0()
                        .font_family(theme.mono_font.clone())
                        .child(row.device.addr.to_string()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(
                                    row.device.name.clone().unwrap_or_else(|| "\u{2014}".into()),
                                ),
                        )
                        .children(names_text(&row.device).map(|t| {
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.5))
                                .text_color(theme.text_muted)
                                .child(t)
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .min_w_0()
                                .text_size(px(11.5))
                                .text_color(theme.text_muted)
                                .child(div().flex_none().child(answered_text(&row.device)))
                                .child(div().flex_none().child("\u{b7}"))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(theme.mono_font.clone())
                                        .child(
                                            row.device
                                                .mac
                                                .clone()
                                                .unwrap_or_else(|| "\u{2014}".into()),
                                        ),
                                )
                                .children(row.device.vendor.iter().chain(&row.device.model).map(
                                    |v| {
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(format!("\u{b7} {v}"))
                                    },
                                )),
                        ),
                );
            let protocol = {
                let mut seg = segments(theme).flex_none();
                for (j, (p, name)) in [(Protocol::Ssh, "SSH"), (Protocol::Telnet, "Telnet")]
                    .into_iter()
                    .enumerate()
                {
                    seg = seg.child(
                        segment(("proto", i * 2 + j), name, row.protocol == p, true, theme)
                            .h(px(22.0))
                            .px(px(8.0))
                            .text_size(px(11.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rows[i].protocol = p;
                                cx.notify();
                            })),
                    );
                }
                seg
            };
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(7.0))
                    .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                    .child(
                        checkbox(("scan-row", i), row.selected, true, label, theme)
                            .flex_1()
                            .min_w_0()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.rows[i].selected = !this.rows[i].selected;
                                cx.notify();
                            })),
                    )
                    .children(
                        row.existing
                            .clone()
                            .map(|name| pill(format!("saved as {name}"), theme.text_muted, theme)),
                    )
                    .children(maybe_saved_text(row).map(|t| pill(t, theme.text_muted, theme)))
                    .child(protocol),
            );
        }
        body.child(list)
    }
}

impl Render for ScanDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let heading = format!("Scan network into \u{201c}{}\u{201d}", self.target_name);
        let step = self.step.clone();
        let content = match &step {
            Step::Setup => self.render_setup(&theme, cx),
            Step::Scanning { done, total } => self.render_scanning(*done, *total, &theme),
            Step::Results => self.render_results(&theme, cx),
            Step::Done(text) => div().text_color(theme.success).child(text.clone()),
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(20.0))
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(SharedString::from(heading)),
            )
            .child(content);
        body = body.children(self.error.clone().map(|e| error_text(e, &theme)));

        let cancel = button(
            "scan-cancel",
            s.get("cancel", false).to_string(),
            ButtonKind::Secondary,
            &theme,
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed)));
        let mut footer = modal_footer(&theme);
        match &step {
            Step::Setup => {
                let ok = button("scan-start", "Scan", ButtonKind::Primary, &theme);
                let ready = self
                    .targets(cx)
                    .is_ok_and(|t| reach(t.first(), &self.interfaces).reachable());
                footer = footer.child(div().flex_1()).child(cancel).child(if ready {
                    ok.on_click(cx.listener(|this, _, _, cx| this.start(cx)))
                } else {
                    disabled(ok)
                });
            }
            Step::Scanning { .. } => {
                footer = footer.child(div().flex_1()).child(
                    button("scan-stop", "Stop", ButtonKind::Secondary, &theme)
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                );
            }
            Step::Results => {
                let ok = button(
                    "scan-add",
                    add_label(&self.rows),
                    ButtonKind::Primary,
                    &theme,
                );
                let any = self.rows.iter().any(|r| r.selected);
                footer = footer
                    .child(
                        button("scan-again", "Scan again", ButtonKind::Ghost, &theme)
                            .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                    )
                    .child(div().flex_1())
                    .child(cancel)
                    .child(if any {
                        ok.on_click(cx.listener(|this, _, _, cx| this.add(cx)))
                    } else {
                        disabled(ok)
                    });
            }
            Step::Done(_) => {
                footer = footer.child(div().flex_1()).child(
                    button("scan-close", "Close", ButtonKind::Primary, &theme)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                );
            }
        }
        backdrop().child(
            modal_panel(640.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    // The subnet field handles its own Enter / Escape.
                    if !this.focus.is_focused(window) {
                        return;
                    }
                    match e.keystroke.key.as_str() {
                        "enter" => this.next(cx),
                        "escape" => cx.emit(Dismissed),
                        _ => {}
                    }
                }))
                .child(body)
                .child(footer),
        )
    }
}

/// The dialog's view of a device the scanner found.
fn found_device(d: Device) -> FoundDevice {
    FoundDevice {
        addr: d.addr,
        name: d.best_name().map(str::to_string),
        model: d.upnp.as_ref().and_then(|u| u.model()),
        host_names: d.host_names(),
        names: d
            .names
            .into_iter()
            .map(|(source, name)| (source.label().to_string(), name))
            .collect(),
        ping: d.ping,
        open_ports: d.open_ports,
        mac: d.mac.map(|m| m.to_string()),
        vendor: d.vendor.map(|v| v.to_string()),
        arp_only: d.arp_only,
    }
}
