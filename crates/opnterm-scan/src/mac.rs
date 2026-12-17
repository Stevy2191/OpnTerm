// SPDX-License-Identifier: GPL-3.0-or-later
//! MAC addresses and the manufacturer they name.

use std::fmt;
use std::str::FromStr;

/// A 48-bit Ethernet (MAC) address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MacAddr(pub [u8; 6]);

impl MacAddr {
    /// All zeros: what the system shows for an entry it has no answer for.
    pub fn is_zero(&self) -> bool {
        self.0 == [0; 6]
    }

    /// The group bit (multicast and broadcast): never one device.
    pub fn is_multicast(&self) -> bool {
        self.0[0] & 0x01 != 0
    }

    /// The locally administered bit: set for the randomised ("private")
    /// addresses phones and laptops use, so the first three bytes name no
    /// manufacturer.
    pub fn is_private(&self) -> bool {
        self.0[0] & 0x02 != 0
    }

    /// A single device's address: not zero and not a group address.
    pub fn is_unicast(&self) -> bool {
        !self.is_zero() && !self.is_multicast()
    }

    /// The address as a number (the first byte highest).
    pub fn to_u64(self) -> u64 {
        self.0.iter().fold(0, |n, b| n << 8 | u64::from(*b))
    }

    /// From the bytes of a link-layer address, when it is 6 bytes long.
    pub fn from_slice(b: &[u8]) -> Option<MacAddr> {
        <[u8; 6]>::try_from(b).ok().map(MacAddr)
    }
}

impl fmt::Display for MacAddr {
    /// `a4:83:e7:01:02:03`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = self.0;
        write!(
            f,
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5]
        )
    }
}

impl FromStr for MacAddr {
    type Err = ();

    /// Six hex groups split by `:` or `-`, each one or two digits (macOS
    /// `arp` drops leading zeros: `a4:83:e7:1:2:3`).
    fn from_str(s: &str) -> Result<MacAddr, ()> {
        let mut out = [0u8; 6];
        let mut parts = s.trim().split([':', '-']);
        for b in &mut out {
            let p = parts.next().ok_or(())?;
            if p.is_empty() || p.len() > 2 {
                return Err(());
            }
            *b = u8::from_str_radix(p, 16).map_err(|_| ())?;
        }
        match parts.next() {
            None => Ok(MacAddr(out)),
            Some(_) => Err(()),
        }
    }
}

/// Where a device's MAC address came from (#54). The order is the
/// priority: a better source replaces what a worse one gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MacSource {
    /// This computer's neighbour table (a directly attached subnet).
    Neighbour,
    /// The device's own SNMP: the interface that has the scanned address.
    DeviceSnmp,
    /// A router's ARP table, read over SNMP.
    RouterArp,
    /// The device's NetBIOS node status (Windows PCs, Samba).
    NetBios,
    /// The device's UPnP description.
    Upnp,
    /// The device's UPnP `<serialNumber>`, when it is a MAC.
    UpnpSerial,
    /// A TXT record in its mDNS (Bonjour) announcements: `macaddress=`,
    /// `mac=`, AirPlay's `deviceid=` or `_device-info`'s `id=`.
    Mdns,
    /// A HomeKit accessory's `id=`: in MAC format, but often a random ID
    /// and not the real address, so the least trusted.
    HomeKit,
}

impl MacSource {
    /// For the details pane: "from the router's ARP table".
    pub fn label(self) -> &'static str {
        match self {
            MacSource::Neighbour => "from this computer's neighbour table",
            MacSource::DeviceSnmp => "from the device (SNMP)",
            MacSource::RouterArp => "from the router's ARP table",
            MacSource::NetBios => "from the device (NetBIOS)",
            MacSource::Upnp => "from the device (UPnP)",
            MacSource::UpnpSerial => "from the device (UPnP serial number)",
            MacSource::Mdns => "from the device (Bonjour)",
            MacSource::HomeKit => "from the device (HomeKit ID, may not be the real address)",
        }
    }
}

/// Who made a device, from its MAC address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Vendor {
    /// A randomised address (see [`MacAddr::is_private`]): no manufacturer.
    Private,
    /// The organisation the IEEE assigned the address block to.
    Known(String),
}

impl fmt::Display for Vendor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Vendor::Private => f.write_str("Private address"),
            Vendor::Known(name) => f.write_str(name),
        }
    }
}

/// The manufacturer for `mac` from the built-in IEEE registry (no
/// network); with no entry, "Private address" for a randomised one.
pub fn vendor_of(mac: MacAddr) -> Option<Vendor> {
    match crate::oui::lookup(mac) {
        Some(name) => Some(Vendor::Known(name.to_string())),
        None if mac.is_private() => Some(Vendor::Private),
        None => None,
    }
}
