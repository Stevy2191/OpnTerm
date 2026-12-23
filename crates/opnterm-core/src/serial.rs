// SPDX-License-Identifier: GPL-3.0-or-later
//! Serial console settings: which port a host means and how the line is set.
//! No I/O; `opnterm-serial` opens the port.

use serde::{Deserialize, Serialize};

/// The speeds the pickers offer; any other can be typed.
pub const SPEEDS: [u32; 5] = [9600, 19200, 38400, 57600, 115_200];
/// Speeds outside this are typing mistakes, not a port's limit.
pub const SPEED_RANGE: std::ops::RangeInclusive<u32> = 50..=4_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataBits {
    Seven,
    #[default]
    Eight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Parity {
    #[default]
    None,
    Even,
    Odd,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopBits {
    #[default]
    One,
    Two,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowControl {
    #[default]
    None,
    /// RTS/CTS.
    Hardware,
    /// XON/XOFF.
    Software,
}

/// What the Enter key sends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnterSends {
    #[default]
    Cr,
    CrLf,
    Lf,
}

/// How the line is set. The default is what Cisco and most other network
/// gear use on their console port: 9600 8N1, no flow control.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SerialLine {
    pub speed: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow: FlowControl,
    pub enter: EnterSends,
    /// Show what is typed: for gear that does not send it back.
    pub local_echo: bool,
}

impl Default for SerialLine {
    fn default() -> Self {
        Self {
            speed: 9600,
            data_bits: DataBits::default(),
            parity: Parity::default(),
            stop_bits: StopBits::default(),
            flow: FlowControl::default(),
            enter: EnterSends::default(),
            local_echo: false,
        }
    }
}

impl SerialLine {
    /// "9600 · 8N1 · no flow control"
    pub fn text(&self) -> String {
        let bits = match self.data_bits {
            DataBits::Seven => 7,
            DataBits::Eight => 8,
        };
        let parity = match self.parity {
            Parity::None => 'N',
            Parity::Even => 'E',
            Parity::Odd => 'O',
        };
        let stop = match self.stop_bits {
            StopBits::One => 1,
            StopBits::Two => 2,
        };
        let flow = match self.flow {
            FlowControl::None => "no flow control",
            FlowControl::Hardware => "RTS/CTS",
            FlowControl::Software => "XON/XOFF",
        };
        format!("{} \u{b7} {bits}{parity}{stop} \u{b7} {flow}", self.speed)
    }

    /// `typed` as it goes out: each Enter (a CR from the terminal) becomes
    /// what this line sends for it.
    pub fn encode(&self, typed: &[u8]) -> Vec<u8> {
        let enter: &[u8] = match self.enter {
            EnterSends::Cr => return typed.to_vec(),
            EnterSends::CrLf => b"\r\n",
            EnterSends::Lf => b"\n",
        };
        let mut out = Vec::with_capacity(typed.len() + 8);
        for &b in typed {
            if b == b'\r' {
                out.extend_from_slice(enter);
            } else {
                out.push(b);
            }
        }
        out
    }
}

impl SerialLine {
    /// How long `bytes` take to go out at this speed.
    pub fn wire_time(&self, bytes: usize) -> std::time::Duration {
        let data = match self.data_bits {
            DataBits::Seven => 7,
            DataBits::Eight => 8,
        };
        let stop = match self.stop_bits {
            StopBits::One => 1,
            StopBits::Two => 2,
        };
        let bits = 1 + data + u64::from(self.parity != Parity::None) + stop;
        let micros = bytes as u64 * bits * 1_000_000 / u64::from(self.speed.max(1));
        std::time::Duration::from_micros(micros)
    }
}

/// A typed speed, or what is wrong with it.
pub fn parse_speed(text: &str) -> Result<u32, String> {
    text.trim()
        .parse()
        .ok()
        .filter(|s| SPEED_RANGE.contains(s))
        .ok_or_else(|| "Type a speed such as 9600 or 115200.".into())
}

/// Which port a serial host means. Its variants keep their capital in the
/// record: a save takes such a value whole ([`crate::json::overlay`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SerialDevice {
    /// The first USB serial adapter plugged in.
    #[default]
    AnyUsb,
    /// One adapter, whatever name its port gets.
    Adapter(UsbId),
    /// The port with this name (`/dev/cu.usbserial-A10K`, `COM3`).
    Path(String),
}

/// What tells one USB adapter from another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbId {
    pub vid: u16,
    pub pid: u16,
    /// Cheap adapters have none: then any adapter of that kind matches.
    #[serde(default)]
    pub serial: Option<String>,
    /// Its name when it was picked, to show while it is unplugged.
    #[serde(default)]
    pub label: String,
}

/// A serial port of this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    pub path: String,
    /// `None`: not a USB adapter (a built-in port, Bluetooth).
    pub usb: Option<UsbId>,
}

impl PortInfo {
    /// "FTDI USB-Serial · /dev/cu.usbserial-A10K"
    pub fn text(&self) -> String {
        match &self.usb {
            Some(u) if !u.label.is_empty() => format!("{} \u{b7} {}", u.label, self.path),
            _ => self.path.clone(),
        }
    }

    /// The same adapter, whatever it is called now.
    fn same(&self, other: &PortInfo) -> bool {
        let id = |p: &PortInfo| p.usb.as_ref().map(|u| (u.vid, u.pid, u.serial.clone()));
        id(self) == id(other)
    }

    /// This very port among `ports`: by its name, or by the adapter's own
    /// number under another name. Never one that is merely alike.
    pub fn find_again<'a>(&self, ports: &'a [PortInfo]) -> Option<&'a PortInfo> {
        let numbered = self.usb.as_ref().is_some_and(|u| u.serial.is_some());
        ports
            .iter()
            .find(|p| p.path == self.path && self.same(p))
            .or_else(|| ports.iter().find(|p| numbered && self.same(p)))
    }

    /// No other port of `ports` looks just like it.
    pub fn is_unlike(&self, ports: &[PortInfo]) -> bool {
        !ports.iter().any(|p| p.path != self.path && self.same(p))
    }

    /// "usbserial-A10K", "COM3": for a tab's name.
    pub fn short_name(&self) -> &str {
        let name = self.path.rsplit('/').next().unwrap_or(&self.path);
        name.strip_prefix("cu.").unwrap_or(name)
    }
}

impl SerialDevice {
    /// The port to open: the one `picked` (or used before) when it is
    /// there, else one this means that is not `in_use` here, else one that
    /// is.
    pub fn choose<'a>(
        &self,
        ports: &'a [PortInfo],
        picked: Option<&PortInfo>,
        in_use: &[String],
    ) -> Option<&'a PortInfo> {
        picked
            .and_then(|p| p.find_again(ports))
            .filter(|p| self.means(p))
            .or_else(|| {
                ports
                    .iter()
                    .find(|p| self.means(p) && !in_use.contains(&p.path))
            })
            .or_else(|| self.find(ports))
    }

    fn means(&self, port: &PortInfo) -> bool {
        self.find(std::slice::from_ref(port)).is_some()
    }

    /// The port among `ports` this means now, if it is plugged in.
    pub fn find<'a>(&self, ports: &'a [PortInfo]) -> Option<&'a PortInfo> {
        match self {
            SerialDevice::AnyUsb => ports.iter().find(|p| p.usb.is_some()),
            SerialDevice::Path(path) => ports.iter().find(|p| p.path == *path),
            SerialDevice::Adapter(id) => ports
                .iter()
                .find(|p| p.usb.as_ref().is_some_and(|u| id.same_adapter(u))),
        }
    }

    /// "Any USB serial adapter", "FTDI USB-Serial (A10K)", "COM3"
    pub fn text(&self) -> String {
        match self {
            SerialDevice::AnyUsb => "Any USB serial adapter".into(),
            SerialDevice::Path(p) => p.clone(),
            SerialDevice::Adapter(id) => {
                let label = if id.label.is_empty() {
                    "USB serial adapter"
                } else {
                    &id.label
                };
                match &id.serial {
                    Some(s) => format!("{label} ({s})"),
                    None => label.to_string(),
                }
            }
        }
    }
}

impl UsbId {
    pub fn same_adapter(&self, other: &UsbId) -> bool {
        (self.vid, self.pid) == (other.vid, other.pid)
            && (self.serial.is_none() || self.serial == other.serial)
    }
}

/// Settings > Terminal > "When a serial adapter is plugged in".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PluggedSetting {
    #[default]
    Ask,
    Open,
    Off,
}

impl PluggedSetting {
    pub const ALL: [PluggedSetting; 3] = [Self::Ask, Self::Open, Self::Off];

    pub fn key(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Open => "open",
            Self::Off => "off",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.key() == key)
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask",
            Self::Open => "Open it",
            Self::Off => "Do nothing",
        }
    }
}

impl UsbId {
    /// How the settings file names this adapter ("0403:6001:A10K").
    pub fn key(&self) -> String {
        format!(
            "{:04x}:{:04x}:{}",
            self.vid,
            self.pid,
            self.serial.as_deref().unwrap_or_default()
        )
    }
}

/// A saved serial host, as [`on_plugged`] needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedConsole<H> {
    pub host: H,
    pub device: SerialDevice,
    pub auto_open: bool,
}

/// What to do about an adapter that was just plugged in; the host is the
/// saved one to use, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnPlugged<H> {
    Nothing,
    Ask(Option<H>),
    Open(Option<H>),
}

/// `always`: the adapters set to open by themselves on this computer
/// ([`UsbId::key`]). "Do nothing" is for those too, and for a host that opens
/// by itself: its setting may have come from another computer.
pub fn on_plugged<H: Clone>(
    port: &PortInfo,
    saved: &[SavedConsole<H>],
    setting: PluggedSetting,
    always: &[String],
) -> OnPlugged<H> {
    let Some(usb) = &port.usb else {
        return OnPlugged::Nothing;
    };
    if setting == PluggedSetting::Off {
        return OnPlugged::Nothing;
    }
    // The host that names this adapter best.
    let best = |only_auto: bool| {
        saved
            .iter()
            .filter(|s| s.auto_open || !only_auto)
            .filter(|s| s.device.find(std::slice::from_ref(port)).is_some())
            .min_by_key(|s| match s.device {
                SerialDevice::Adapter(_) => 0,
                SerialDevice::Path(_) => 1,
                SerialDevice::AnyUsb => 2,
            })
            .map(|s| s.host.clone())
    };
    if let Some(host) = best(true) {
        return OnPlugged::Open(Some(host));
    }
    if always.contains(&usb.key()) {
        return OnPlugged::Open(best(false));
    }
    match setting {
        PluggedSetting::Ask => OnPlugged::Ask(best(false)),
        PluggedSetting::Open => OnPlugged::Open(best(false)),
        PluggedSetting::Off => OnPlugged::Nothing,
    }
}

/// Follows the ports of this computer from one look to the next.
#[derive(Clone, Debug, Default)]
pub struct PortWatch {
    known: Option<Vec<PortInfo>>,
}

impl PortWatch {
    /// Whether it looked before.
    pub fn started(&self) -> bool {
        self.known.is_some()
    }

    pub fn ports(&self) -> &[PortInfo] {
        self.known.as_deref().unwrap_or_default()
    }

    /// A look while everything is locked, when nothing opens: what is gone is
    /// forgotten, so that it is new when it is back; what is new waits.
    pub fn look_locked(&mut self, now: &[PortInfo]) {
        if let Some(known) = &mut self.known {
            known.retain(|k| now.iter().any(|p| p.path == k.path && p.same(k)));
        }
    }

    /// The USB adapters that are new since the last look. The first look
    /// finds none: those were there before.
    pub fn look(&mut self, now: Vec<PortInfo>) -> Vec<PortInfo> {
        let new = match &self.known {
            Some(before) => now
                .iter()
                .filter(|p| {
                    let known = |b: &PortInfo| b.path == p.path && b.same(p);
                    p.usb.is_some() && !before.iter().any(known)
                })
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        self.known = Some(now);
        new
    }
}

/// What the tab's bar asks of a running serial session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SerialControl {
    /// Holds the line in break for a moment: ROMMON, password recovery.
    Break,
    SetLine(SerialLine),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb(path: &str, serial: Option<&str>) -> PortInfo {
        PortInfo {
            path: path.into(),
            usb: Some(UsbId {
                vid: 0x0403,
                pid: 0x6001,
                serial: serial.map(Into::into),
                label: "FTDI USB-Serial".into(),
            }),
        }
    }

    #[test]
    fn the_default_line_suits_cisco() {
        let line = SerialLine::default();
        assert_eq!(line.text(), "9600 \u{b7} 8N1 \u{b7} no flow control");
        assert_eq!(line.encode(b"en\r"), b"en\r");
        let odd = SerialLine {
            speed: 115_200,
            data_bits: DataBits::Seven,
            parity: Parity::Even,
            stop_bits: StopBits::Two,
            flow: FlowControl::Hardware,
            ..line
        };
        assert_eq!(odd.text(), "115200 \u{b7} 7E2 \u{b7} RTS/CTS");
    }

    #[test]
    fn enter_sends_what_the_line_says() {
        let with = |enter| SerialLine {
            enter,
            ..SerialLine::default()
        };
        assert_eq!(with(EnterSends::CrLf).encode(b"a\rb\r"), b"a\r\nb\r\n");
        assert_eq!(with(EnterSends::Lf).encode(b"a\r"), b"a\n");
    }

    #[test]
    fn a_speed_is_a_sane_number() {
        assert_eq!(parse_speed(" 9600 "), Ok(9600));
        for bad in ["", "fast", "0", "-9600", "99999999"] {
            assert!(parse_speed(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_device_finds_its_port() {
        let built_in = PortInfo {
            path: "/dev/ttyS0".into(),
            usb: None,
        };
        let ports = [
            built_in,
            usb("/dev/ttyUSB0", Some("A1")),
            usb("/dev/ttyUSB1", Some("B2")),
        ];
        let path = |d: &SerialDevice| d.find(&ports).map(|p| p.path.as_str());
        // Never a built-in port by itself.
        assert_eq!(path(&SerialDevice::AnyUsb), Some("/dev/ttyUSB0"));
        // Plugged in again under another name: still the same adapter.
        let b2 = SerialDevice::Adapter(ports[2].usb.clone().unwrap());
        assert_eq!(path(&b2), Some("/dev/ttyUSB1"));
        assert_eq!(b2.text(), "FTDI USB-Serial (B2)");
        let gone = SerialDevice::Adapter(usb("x", Some("C3")).usb.unwrap());
        assert_eq!(path(&gone), None);
        // One without a serial number matches any of its kind.
        let cheap = SerialDevice::Adapter(usb("x", None).usb.unwrap());
        assert_eq!(path(&cheap), Some("/dev/ttyUSB0"));
        assert_eq!(
            path(&SerialDevice::Path("/dev/ttyS0".into())),
            Some("/dev/ttyS0")
        );
        assert_eq!(SerialDevice::AnyUsb.find(&ports[..1]), None);
    }

    #[test]
    fn a_ports_names() {
        let p = usb("/dev/cu.usbserial-A10K", None);
        assert_eq!(p.short_name(), "usbserial-A10K");
        assert_eq!(p.text(), "FTDI USB-Serial \u{b7} /dev/cu.usbserial-A10K");
        let com = PortInfo {
            path: "COM3".into(),
            usb: None,
        };
        assert_eq!((com.short_name(), com.text().as_str()), ("COM3", "COM3"));
    }

    #[test]
    fn a_line_from_a_newer_or_older_app_still_reads() {
        let l: SerialLine = serde_json::from_str(r#"{"speed":19200,"new_thing":1}"#).unwrap();
        assert_eq!(
            l,
            SerialLine {
                speed: 19200,
                ..SerialLine::default()
            }
        );
    }

    fn saved(host: u8, device: SerialDevice, auto_open: bool) -> SavedConsole<u8> {
        SavedConsole {
            host,
            device,
            auto_open,
        }
    }

    #[test]
    fn plugging_in_asks_opens_or_stays_quiet() {
        use PluggedSetting::*;
        let port = usb("/dev/ttyUSB0", Some("A1"));
        let this = SerialDevice::Adapter(port.usb.clone().unwrap());
        let any = saved(1, SerialDevice::AnyUsb, false);
        let exact = saved(2, this.clone(), false);
        let none: [SavedConsole<u8>; 0] = [];
        assert_eq!(on_plugged(&port, &none, Ask, &[]), OnPlugged::Ask(None));
        assert_eq!(on_plugged(&port, &none, Open, &[]), OnPlugged::Open(None));
        assert_eq!(on_plugged(&port, &none, Off, &[]), OnPlugged::Nothing);
        // The host for this very adapter wins over "any adapter".
        let both = [any.clone(), exact.clone()];
        assert_eq!(on_plugged(&port, &both, Ask, &[]), OnPlugged::Ask(Some(2)));
        // One that opens by itself does. "Do nothing" is for all of them: a
        // host's own setting may have come from another computer.
        let auto = [exact, saved(3, SerialDevice::AnyUsb, true)];
        assert_eq!(on_plugged(&port, &auto, Ask, &[]), OnPlugged::Open(Some(3)));
        assert_eq!(on_plugged(&port, &auto, Off, &[]), OnPlugged::Nothing);
        let always = [port.usb.as_ref().unwrap().key()];
        assert_eq!(
            on_plugged(&port, &[any], Ask, &always),
            OnPlugged::Open(Some(1))
        );
        let other = usb("/dev/ttyUSB1", Some("B2"));
        assert_eq!(
            on_plugged(&other, &none, Ask, &always),
            OnPlugged::Ask(None)
        );
        assert_eq!(on_plugged(&port, &none, Off, &always), OnPlugged::Nothing);
    }

    #[test]
    fn only_adapters_plugged_in_later_are_new() {
        let (a, b) = (
            usb("/dev/ttyUSB0", Some("A")),
            usb("/dev/ttyUSB1", Some("B")),
        );
        let built_in = PortInfo {
            path: "/dev/ttyS0".into(),
            usb: None,
        };
        let mut w = PortWatch::default();
        assert!(w.look(vec![a.clone()]).is_empty());
        assert_eq!(w.look(vec![a.clone(), b.clone(), built_in]), [b]);
        assert!(w.look(vec![]).is_empty());
        assert_eq!(w.look(vec![a.clone()]), [a]);
    }

    #[test]
    fn what_goes_while_locked_is_new_when_it_comes_back() {
        let (a, b) = (
            usb("/dev/ttyUSB0", Some("A")),
            usb("/dev/ttyUSB1", Some("B")),
        );
        let mut w = PortWatch::default();
        w.look(vec![a.clone()]);
        // Locked: A goes and comes back, B arrives.
        w.look_locked(&[]);
        w.look_locked(&[a.clone(), b.clone()]);
        assert_eq!(w.look(vec![a.clone(), b.clone()]), [a.clone(), b]);
        // Another name for the same adapter is not another adapter.
        let mut renamed = a;
        renamed.usb.as_mut().unwrap().label = "FT232R".into();
        let mut w = PortWatch::default();
        w.look(vec![usb("/dev/ttyUSB0", Some("A"))]);
        assert!(w.look(vec![renamed]).is_empty());
    }

    #[test]
    fn the_port_meant_is_the_one_that_opens() {
        let (one, two) = (usb("/dev/ttyUSB0", None), usb("/dev/ttyUSB1", None));
        let ports = [one.clone(), two.clone()];
        let kind = SerialDevice::Adapter(one.usb.clone().unwrap());
        let used = ["/dev/ttyUSB0".to_string()];
        let path = |p: Option<&PortInfo>| p.map(|p| p.path.clone());
        let (first, second) = (Some(one.path.clone()), Some(two.path.clone()));
        // Two that cannot be told apart: the one that was picked.
        assert_eq!(path(kind.choose(&ports, Some(&two), &[])), second);
        // None picked: one that is free, else the one in use (to say so).
        assert_eq!(path(kind.choose(&ports, None, &[])), first);
        assert_eq!(path(kind.choose(&ports, None, &used)), second);
        assert_eq!(path(kind.choose(&ports[..1], None, &used)), first);
        let any = SerialDevice::AnyUsb;
        assert_eq!(path(any.choose(&ports, Some(&two), &[])), second);
        assert_eq!(path(any.choose(&ports, None, &used)), second);
        // The picked one is gone: what the host means.
        assert_eq!(path(any.choose(&ports[..1], Some(&two), &[])), first);
    }

    #[test]
    fn the_same_adapter_is_found_again() {
        let a = usb("/dev/ttyUSB0", Some("A"));
        let moved = usb("/dev/ttyUSB3", Some("A"));
        let b = usb("/dev/ttyUSB0", Some("B"));
        assert_eq!(a.find_again(&[b.clone(), moved.clone()]), Some(&moved));
        assert_eq!(a.find_again(&[b]), None);
        // Two with one number between them: by the port's name first.
        let twin = usb("/dev/ttyUSB1", Some("A"));
        assert_eq!(twin.find_again(&[a, twin.clone()]), Some(&twin));
        // Without a number only the name tells.
        let cheap = usb("/dev/ttyUSB0", None);
        assert_eq!(cheap.find_again(&[usb("/dev/ttyUSB1", None)]), None);
        assert_eq!(cheap.find_again(std::slice::from_ref(&cheap)), Some(&cheap));
    }

    #[test]
    fn time_on_the_wire() {
        let l = SerialLine::default();
        assert_eq!(l.wire_time(96).as_millis(), 100);
        let l = SerialLine {
            stop_bits: StopBits::Two,
            parity: Parity::Even,
            ..l
        };
        assert_eq!(l.wire_time(96).as_millis(), 120);
    }

    #[test]
    fn a_plugged_setting_reads_back_and_a_strange_one_asks() {
        for s in PluggedSetting::ALL {
            assert_eq!(PluggedSetting::from_key(s.key()), s);
        }
        assert_eq!(PluggedSetting::from_key("?"), PluggedSetting::Ask);
    }
}
