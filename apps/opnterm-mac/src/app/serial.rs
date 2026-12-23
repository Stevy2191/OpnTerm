// SPDX-License-Identifier: GPL-3.0-or-later
//! Serial consoles: opening a port in a tab, the bar over it, and noticing
//! a USB console cable when it is plugged in.

use super::*;
use opnterm_core::model::{Host, HostSettings, Inheritable};
use opnterm_core::order::OrderKey;
use opnterm_core::serial::{
    OnPlugged, PluggedSetting, PortInfo, PortWatch, SavedConsole, SerialControl, SerialDevice,
    SerialLine, on_plugged,
};
use opnterm_serial::{OpenError, SerialSession};
use opnterm_ui::serial::{
    OpenPort, SerialBar, SerialBarEvent, SerialCard, SerialCardEvent, SerialPorts,
};

/// How often the ports are looked at.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// Linux gives an adapter to its group a moment after it appears.
const TRIES: u32 = 3;
const TRY_AGAIN_AFTER: Duration = Duration::from_millis(400);

struct SerialTab {
    control: Option<tokio::sync::mpsc::Sender<SerialControl>>,
    bar: Entity<SerialBar>,
    device: SerialDevice,
    /// The adapter went away while it was open: plugged in again, it opens
    /// again.
    unplugged: bool,
    /// A speed chosen on the bar, kept when the port opens again.
    speed: Option<u32>,
    _bar_events: Subscription,
}

/// The window's serial consoles.
#[derive(Default)]
pub(super) struct Serial {
    watch: PortWatch,
    tabs: HashMap<TabId, SerialTab>,
    card: Option<(Entity<SerialCard>, Subscription)>,
    list: Option<(WeakEntity<SerialPorts>, Subscription)>,
    _look: Option<Task<()>>,
}

/// The ports `device` may use: "any adapter" skips the ones in use here.
fn free_ports(ports: Vec<PortInfo>, device: &SerialDevice, in_use: &[String]) -> Vec<PortInfo> {
    ports
        .into_iter()
        .filter(|p| *device != SerialDevice::AnyUsb || !in_use.contains(&p.path))
        .collect()
}

/// Opens what `device` means now. Blocks.
fn open_device(
    device: &SerialDevice,
    line: &SerialLine,
    in_use: &[String],
) -> Result<(String, SerialSession), String> {
    let ports = free_ports(opnterm_serial::list(), device, in_use);
    let path = match (device.find(&ports), device) {
        (Some(p), _) => p.path.clone(),
        // A name the list does not have (a link in /dev) may still open.
        (None, SerialDevice::Path(p)) => p.clone(),
        (None, _) => return Err(OpenError::NotFound.to_string()),
    };
    if in_use.contains(&path) {
        return Err("This port is open in another tab.".into());
    }
    let mut tried = 1;
    loop {
        match opnterm_serial::open(&path, line) {
            Ok(s) => return Ok((path, s)),
            Err(OpenError::NotAllowed) if tried < TRIES => {
                tried += 1;
                std::thread::sleep(TRY_AGAIN_AFTER);
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// An unsaved host for `port`.
fn console_on(port: &PortInfo, speed: u32, ws: WorkspaceId) -> Host {
    let default = SerialLine::default();
    Host {
        id: HostId::new(),
        workspace: ws,
        folder: None,
        name: format!("Console \u{b7} {}", port.short_name()),
        protocol: Protocol::Serial,
        address: String::new(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings {
            serial_device: match &port.usb {
                Some(u) => SerialDevice::Adapter(u.clone()),
                None => SerialDevice::Path(port.path.clone()),
            },
            // The usual speed stays inherited, so a folder can set it.
            serial_line: if speed == default.speed {
                Inheritable::Inherit
            } else {
                Inheritable::Value(SerialLine { speed, ..default })
            },
            ..HostSettings::default()
        },
    }
}

impl Shell {
    /// Looks at the ports once a second, off this thread.
    pub(super) fn watch_serial(&mut self, cx: &mut Context<Self>) {
        self.serial._look = Some(cx.spawn(async move |this, cx| {
            loop {
                let ports = cx
                    .background_executor()
                    .spawn(async { opnterm_serial::list() })
                    .await;
                if this
                    .update(cx, |shell, cx| shell.serial_look(ports, cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(LOOK_EVERY).await;
            }
        }));
    }

    fn serial_look(&mut self, ports: Vec<PortInfo>, cx: &mut Context<Self>) {
        if let Some((list, _)) = &self.serial.list {
            let ports = ports.clone();
            let _ = list.update(cx, |l, cx| l.set_ports(ports, cx));
        }
        // The card goes with its adapter.
        if let Some((card, _)) = &self.serial.card
            && !ports.contains(&card.read(cx).port)
        {
            self.serial.card = None;
            cx.notify();
        }
        // While everything is locked nothing opens: an adapter plugged in
        // then counts as new once a workspace is unlocked.
        if self.serial.watch.started() && !self.serial_ready(cx) {
            return;
        }
        for port in self.serial.watch.look(ports) {
            self.serial_plugged(port, cx);
        }
    }

    fn serial_ready(&self, cx: &App) -> bool {
        self.sidebar
            .read(cx)
            .current_workspace(cx)
            .is_some_and(|w| self.data.read(cx).snapshot(w).is_some())
    }

    fn serial_plugged(&mut self, port: PortInfo, cx: &mut Context<Self>) {
        // A tab that lost this adapter goes on.
        let back = self
            .serial
            .tabs
            .iter()
            .find(|(_, t)| t.unplugged && t.device.find(std::slice::from_ref(&port)).is_some())
            .map(|(t, _)| *t);
        if let Some(tab) = back {
            let size = self
                .content
                .terminals
                .get(&tab)
                .map_or(INITIAL_SIZE, |v| v.read(cx).size());
            self.start_remote_as(tab, size, true, cx);
            return;
        }
        let saved: Vec<SavedConsole<(WorkspaceId, HostId)>> = {
            let d = self.data.read(cx);
            d.workspaces()
                .iter()
                .filter_map(|w| Some((w.id, d.snapshot(w.id)?)))
                .flat_map(|(w, s)| {
                    s.hosts
                        .iter()
                        .filter(|h| h.protocol == Protocol::Serial)
                        .map(move |h| SavedConsole {
                            host: (w, h.id),
                            device: h.settings.serial_device.clone(),
                            auto_open: h.settings.serial_auto_open,
                        })
                })
                .collect()
        };
        let (setting, always): (PluggedSetting, Vec<String>) = {
            let s = AppSettings::get(cx);
            (s.serial_plugged, s.serial_always)
        };
        match on_plugged(&port, &saved, setting, &always) {
            OnPlugged::Nothing => {}
            OnPlugged::Open(host) => self.open_serial(host, &port, None, cx),
            OnPlugged::Ask(host) => self.ask_serial(host, port, cx),
        }
    }

    /// Opens the saved host, or an unsaved console on `port`.
    fn open_serial(
        &mut self,
        host: Option<(WorkspaceId, HostId)>,
        port: &PortInfo,
        speed: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        if let Some((ws, host)) = host {
            self.open_host(ws, host, cx);
            return;
        }
        let Some(ws) = self.sidebar.read(cx).current_workspace(cx) else {
            return;
        };
        let speed = speed.unwrap_or(SerialLine::default().speed);
        let h = console_on(port, speed, ws);
        let id = h.id;
        self.quick_hosts.insert(id, h);
        self.open_host(ws, id, cx);
    }

    fn ask_serial(
        &mut self,
        host: Option<(WorkspaceId, HostId)>,
        port: PortInfo,
        cx: &mut Context<Self>,
    ) {
        let name = host.and_then(|(w, h)| {
            let d = self.data.read(cx);
            let hosts = &d.snapshot(w)?.hosts;
            hosts.iter().find(|x| x.id == h).map(|x| x.name.clone())
        });
        let speed = SerialLine::default().speed;
        let card = cx.new(|_| SerialCard::new(port.clone(), name, speed));
        let sub = cx.subscribe(&card, move |this: &mut Shell, _, ev, cx| {
            this.serial.card = None;
            match ev {
                SerialCardEvent::Ignore => {}
                SerialCardEvent::Settings => this.serial_settings(host, &port, cx),
                SerialCardEvent::Open { always } => {
                    if *always && let Some(u) = &port.usb {
                        let key = u.key();
                        AppSettings::update_quietly(cx, |s| {
                            if !s.serial_always.contains(&key) {
                                s.serial_always.push(key);
                            }
                        });
                    }
                    this.open_serial(host, &port, None, cx);
                }
            }
            cx.notify();
        });
        self.serial.card = Some((card, sub));
        cx.notify();
    }

    /// The host editor: the saved host, or a new one for this adapter.
    fn serial_settings(
        &mut self,
        host: Option<(WorkspaceId, HostId)>,
        port: &PortInfo,
        cx: &mut Context<Self>,
    ) {
        let (data, modals) = (self.data.clone(), self.modals.clone());
        let view = match host {
            Some((w, h)) => {
                cx.new(|cx| opnterm_ui::HostEditor::new(data, modals, w, Some(h), None, cx))
            }
            None => {
                let Some(ws) = self.sidebar.read(cx).current_workspace(cx) else {
                    return;
                };
                let h = console_on(port, SerialLine::default().speed, ws);
                cx.new(|cx| opnterm_ui::HostEditor::from_quick(data, modals, ws, &h, cx))
            }
        };
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// "Open serial console": pick a port.
    pub(super) fn show_serial_ports(&mut self, cx: &mut Context<Self>) {
        if !self.serial_ready(cx) {
            return;
        }
        let ports = self.serial.watch.ports().to_vec();
        let view = cx.new(|cx| SerialPorts::new(ports, cx));
        let sub = cx.subscribe(&view, |this: &mut Shell, _, ev: &OpenPort, cx| {
            let ev = ev.clone();
            this.open_serial(None, &ev.port, Some(ev.speed), cx);
        });
        self.serial.list = Some((view.downgrade(), sub));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    pub(super) fn serial_card(&self) -> Option<Entity<SerialCard>> {
        self.serial.card.as_ref().map(|(c, _)| c.clone())
    }

    /// Opens the port of a serial host's tab; the rest goes the way of any
    /// other host tab.
    pub(super) fn start_serial(&mut self, tab: TabId, plan: ConnectPlan, cx: &mut Context<Self>) {
        let mut line = plan.settings.serial_line.value.clone();
        let device = plan.host.settings.serial_device.clone();
        let t = self.serial.tabs.entry(tab).or_insert_with(|| {
            let bar = cx.new(|_| SerialBar::new(line.clone()));
            let sub = cx.subscribe(&bar, move |this: &mut Shell, _, ev, cx| {
                this.serial_bar_event(tab, ev, cx);
            });
            SerialTab {
                control: None,
                bar,
                device: device.clone(),
                unplugged: false,
                speed: None,
                _bar_events: sub,
            }
        });
        t.device = device.clone();
        if let Some(s) = t.speed {
            line.speed = s;
        }
        let bar = t.bar.clone();
        Rc::make_mut(&mut self.content)
            .serial
            .insert(tab, bar.clone());
        let in_use: Vec<String> = self
            .serial
            .tabs
            .iter()
            .filter(|(id, t)| **id != tab && t.control.is_some())
            .map(|(_, t)| t.bar.read(cx).port.clone())
            .collect();
        let this = cx.weak_entity();
        let opening = line.clone();
        cx.global::<Runtime>()
            .spawn_bridged(
                cx,
                async move {
                    tokio::task::spawn_blocking(move || open_device(&device, &opening, &in_use))
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()))
                },
                move |result, cx| {
                    let _ = this.update(cx, |shell, cx| {
                        let result = result.map(|(path, s)| {
                            if let Some(t) = shell.serial.tabs.get_mut(&tab) {
                                t.control = Some(s.control);
                                t.unplugged = false;
                            }
                            bar.update(cx, |b, cx| {
                                b.line = line;
                                b.port = path;
                                b.open = true;
                                cx.notify();
                            });
                            Opened {
                                session: s.session,
                                new_known_host: None,
                                sudo_password: None,
                                forwards: None,
                                network: None,
                                connection: None,
                            }
                        });
                        shell.remote_ready(
                            tab,
                            plan,
                            result.map_err(ConnectError::Io),
                            Vec::new(),
                            cx,
                        );
                    });
                },
            )
            .detach();
    }

    fn serial_bar_event(&mut self, tab: TabId, ev: &SerialBarEvent, cx: &mut Context<Self>) {
        match ev {
            SerialBarEvent::Break => self.serial_say(tab, SerialControl::Break),
            SerialBarEvent::Speed(speed) => {
                let Some(t) = self.serial.tabs.get_mut(&tab) else {
                    return;
                };
                t.speed = Some(*speed);
                let line = t.bar.update(cx, |b, cx| {
                    b.line.speed = *speed;
                    cx.notify();
                    b.line.clone()
                });
                self.serial_say(tab, SerialControl::SetLine(line.clone()));
                // "Save as host" keeps the speed that works.
                if let Some(h) = self
                    .host_tabs
                    .get(&tab)
                    .and_then(|t| self.quick_hosts.get_mut(&t.host))
                {
                    h.settings.serial_line = Inheritable::Value(line);
                }
            }
            SerialBarEvent::Close => {
                if let Some(v) = self.content.terminals.get(&tab) {
                    v.read(cx).end_session();
                }
            }
            SerialBarEvent::Open => {
                let size = self
                    .content
                    .terminals
                    .get(&tab)
                    .map_or(INITIAL_SIZE, |v| v.read(cx).size());
                self.start_remote(tab, size, cx);
            }
        }
    }

    fn serial_say(&self, tab: TabId, what: SerialControl) {
        if let Some(c) = self.serial.tabs.get(&tab).and_then(|t| t.control.as_ref()) {
            // Full only when the port hangs: the click is then lost.
            let _ = c.try_send(what);
        }
    }

    /// A serial tab's session ended with `reason`.
    pub(super) fn serial_closed(&mut self, tab: TabId, reason: &str, cx: &mut Context<Self>) {
        let Some(t) = self.serial.tabs.get_mut(&tab) else {
            return;
        };
        if t.control.take().is_some() {
            t.unplugged = reason.contains(opnterm_serial::UNPLUGGED);
        }
        t.bar.update(cx, |b, cx| {
            b.open = false;
            cx.notify();
        });
    }

    pub(super) fn forget_closed_serial(&mut self, open: &HashSet<TabId>) {
        self.serial.tabs.retain(|t, _| open.contains(t));
        if self.content.serial.keys().any(|t| !open.contains(t)) {
            Rc::make_mut(&mut self.content)
                .serial
                .retain(|t, _| open.contains(t));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::serial::UsbId;

    fn port(path: &str) -> PortInfo {
        PortInfo {
            path: path.into(),
            usb: Some(UsbId {
                vid: 1,
                pid: 2,
                serial: None,
                label: "Cable".into(),
            }),
        }
    }

    #[test]
    fn any_adapter_takes_one_that_is_not_in_use() {
        let ports = vec![port("a"), port("b")];
        let used = ["a".to_string()];
        let any = free_ports(ports.clone(), &SerialDevice::AnyUsb, &used);
        assert_eq!(SerialDevice::AnyUsb.find(&any).unwrap().path, "b");
        // One named by its port is still found, to say that it is in use.
        let named = SerialDevice::Path("a".into());
        assert_eq!(free_ports(ports, &named, &used).len(), 2);
        let said = open_device(&named, &SerialLine::default(), &used).err();
        assert_eq!(said.as_deref(), Some("This port is open in another tab."));
    }

    #[test]
    fn an_unsaved_console_keeps_to_its_adapter() {
        let h = console_on(&port("/dev/cu.usbserial-A10K"), 9600, WorkspaceId::new());
        assert_eq!(h.name, "Console \u{b7} usbserial-A10K");
        assert!(matches!(h.settings.serial_device, SerialDevice::Adapter(_)));
        assert_eq!(h.settings.serial_line, Inheritable::Inherit);
        let fast = console_on(&port("x"), 115_200, WorkspaceId::new());
        assert!(matches!(&fast.settings.serial_line, Inheritable::Value(l) if l.speed == 115_200));
    }
}
