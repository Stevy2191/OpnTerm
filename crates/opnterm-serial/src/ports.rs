// SPDX-License-Identifier: GPL-3.0-or-later
//! The serial ports of this computer.

use opnterm_core::serial::{PortInfo, UsbId};
use serialport::{SerialPortInfo, SerialPortType};

/// The ports worth offering, USB adapters first. Empty when they cannot be
/// listed: the caller then says that none were found.
pub fn list() -> Vec<PortInfo> {
    try_list().unwrap_or_default()
}

/// The same; `None` when they could not be listed this time, which does not
/// mean that they are gone.
pub fn try_list() -> Option<Vec<PortInfo>> {
    Some(tidy(serialport::available_ports().ok()?, is_real))
}

/// Linux names 32 built-in ports whether they exist or not; the ones without
/// hardware have type 0.
fn is_real(path: &str) -> bool {
    let Some(name) = path.strip_prefix("/dev/").filter(|n| n.starts_with("ttyS")) else {
        return true;
    };
    std::fs::read_to_string(format!("/sys/class/tty/{name}/type")).map_or(true, |t| t.trim() != "0")
}

fn tidy(found: Vec<SerialPortInfo>, is_real: impl Fn(&str) -> bool) -> Vec<PortInfo> {
    let mut ports: Vec<PortInfo> = found
        .into_iter()
        .filter(|p| {
            // macOS lists each port twice; opening `tty.*` waits for a
            // carrier a console cable never gives. Its own debug ports and
            // Bluetooth are no console cables.
            !p.port_name.starts_with("/dev/tty.")
                && !p.port_name.contains("debug-console")
                && !p.port_name.contains("wlan-debug")
                && !p.port_name.contains("Bluetooth-Incoming")
                && p.port_type != SerialPortType::BluetoothPort
                && is_real(&p.port_name)
        })
        .map(|p| PortInfo {
            usb: match p.port_type {
                SerialPortType::UsbPort(u) => Some(UsbId {
                    vid: u.vid,
                    pid: u.pid,
                    serial: u.serial_number.filter(|s| !s.trim().is_empty()),
                    label: label(u.manufacturer.as_deref(), u.product.as_deref()),
                }),
                _ => None,
            },
            path: p.port_name,
        })
        .collect();
    ports.sort_by(|a, b| {
        (a.usb.is_none(), number(&a.path), &a.path).cmp(&(
            b.usb.is_none(),
            number(&b.path),
            &b.path,
        ))
    });
    ports
}

/// `COM10` comes after `COM9`.
fn number(path: &str) -> usize {
    path.len()
}

/// "FTDI FT232R USB UART": the maker once, also when the product names it.
fn label(maker: Option<&str>, product: Option<&str>) -> String {
    let clean = |s: Option<&str>| s.unwrap_or_default().trim().to_string();
    let (maker, product) = (clean(maker), clean(product));
    // Windows puts the port in the name ("USB Serial Port (COM3)").
    let product = match product.rfind(" (COM") {
        Some(i) => product[..i].to_string(),
        None => product,
    };
    if product.is_empty() {
        maker
    } else if maker.is_empty() || product.to_lowercase().contains(&maker.to_lowercase()) {
        product
    } else {
        format!("{maker} {product}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serialport::UsbPortInfo;

    fn port(name: &str, usb: Option<(&str, &str, Option<&str>)>) -> SerialPortInfo {
        SerialPortInfo {
            port_name: name.into(),
            port_type: match usb {
                Some((maker, product, serial)) => SerialPortType::UsbPort(UsbPortInfo {
                    vid: 0x0403,
                    pid: 0x6001,
                    serial_number: serial.map(Into::into),
                    manufacturer: Some(maker.into()),
                    product: Some(product.into()),
                }),
                None => SerialPortType::Unknown,
            },
        }
    }

    #[test]
    fn a_mac_shows_each_adapter_once_and_no_ports_of_its_own() {
        let ports = tidy(
            vec![
                port("/dev/cu.Bluetooth-Incoming-Port", None),
                port("/dev/cu.debug-console", None),
                port(
                    "/dev/tty.usbserial-A10K",
                    Some(("FTDI", "FT232R", Some("A10K"))),
                ),
                port(
                    "/dev/cu.usbserial-A10K",
                    Some(("FTDI", "FT232R", Some("A10K"))),
                ),
            ],
            |_| true,
        );
        let paths: Vec<_> = ports.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(paths, ["/dev/cu.usbserial-A10K"]);
        assert_eq!(ports[0].usb.as_ref().unwrap().label, "FTDI FT232R");
    }

    #[test]
    fn adapters_come_first_and_ports_without_hardware_are_left_out() {
        let ports = tidy(
            vec![
                port("/dev/ttyS0", None),
                port("/dev/ttyS1", None),
                port("/dev/ttyUSB10", Some(("", "CP2102", Some(" ")))),
                port("/dev/ttyUSB9", Some(("", "CP2102", None))),
            ],
            |p| p != "/dev/ttyS1",
        );
        let paths: Vec<_> = ports.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(paths, ["/dev/ttyUSB9", "/dev/ttyUSB10", "/dev/ttyS0"]);
        // A blank serial number is none.
        assert_eq!(ports[1].usb.as_ref().unwrap().serial, None);
    }

    #[test]
    fn a_label_names_the_maker_once_and_never_the_port() {
        assert_eq!(
            label(Some("FTDI"), Some("USB Serial Port (COM3)")),
            "FTDI USB Serial Port"
        );
        assert_eq!(
            label(Some("Prolific"), Some("Prolific USB-to-Serial")),
            "Prolific USB-to-Serial"
        );
        assert_eq!(label(None, None), "");
    }
}
