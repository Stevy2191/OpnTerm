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

/// A typed speed, or what is wrong with it.
pub fn parse_speed(text: &str) -> Result<u32, String> {
    text.trim()
        .parse()
        .ok()
        .filter(|s| SPEED_RANGE.contains(s))
        .ok_or_else(|| "Type a speed such as 9600 or 115200.".into())
}

/// Which port a serial host means.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

    /// "usbserial-A10K", "COM3": for a tab's name.
    pub fn short_name(&self) -> &str {
        let name = self.path.rsplit('/').next().unwrap_or(&self.path);
        name.strip_prefix("cu.").unwrap_or(name)
    }
}

impl SerialDevice {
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
}
