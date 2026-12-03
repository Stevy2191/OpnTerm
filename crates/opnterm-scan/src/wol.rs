// SPDX-License-Identifier: GPL-3.0-or-later
//! Wake-on-LAN: the "magic packet" (6 bytes of 0xff, then the MAC address
//! 16 times), sent as a UDP broadcast to port 9 on the device's subnet.
//! No admin rights are needed; the device's network card must have
//! Wake-on-LAN turned on.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};

use crate::{Interface, MacAddr, mask};

/// The UDP port magic packets go to ("discard").
pub const WOL_PORT: u16 = 9;

/// Length of a magic packet.
pub const PACKET_LEN: usize = 102;

/// The magic packet that wakes the card with address `mac`.
pub fn magic_packet(mac: MacAddr) -> [u8; PACKET_LEN] {
    let mut p = [0xffu8; PACKET_LEN];
    for chunk in p[6..].as_chunks_mut::<6>().0 {
        chunk.copy_from_slice(&mac.0);
    }
    p
}

/// Where to send the packet for a device at `addr`: the broadcast address
/// of the directly attached interface subnet it is on (`192.168.1.255`
/// for a /24). `None` when it is on no such subnet: a magic packet does
/// not cross routers, and the limited broadcast would go to whatever
/// network the system picks.
pub fn broadcast_for(addr: Ipv4Addr, ifaces: &[Interface]) -> Option<Ipv4Addr> {
    ifaces
        .iter()
        .find(|i| i.network.contains(addr) && i.network.prefix() < 31)
        .map(|i| Ipv4Addr::from(u32::from(i.network.base()) | !mask(i.network.prefix())))
}

/// Sends the magic packet for `mac` to `broadcast`, port 9.
pub async fn wake(mac: MacAddr, broadcast: Ipv4Addr) -> io::Result<()> {
    let sock = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    sock.set_broadcast(true)?;
    sock.send_to(&magic_packet(mac), SocketAddr::from((broadcast, WOL_PORT)))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Network;

    #[test]
    fn packet_is_sync_then_mac_sixteen_times() {
        let mac = MacAddr([0xa4, 0x83, 0xe7, 0x01, 0x02, 0x03]);
        let p = magic_packet(mac);
        assert_eq!(p.len(), 102);
        assert_eq!(&p[..6], &[0xff; 6]);
        for i in 0..16 {
            let at = 6 + i * 6;
            assert_eq!(&p[at..at + 6], &mac.0, "repeat {i}");
        }
    }

    #[test]
    fn broadcast_of_the_devices_subnet() {
        let iface = |addr: [u8; 4], prefix| Interface {
            name: "en0".into(),
            addr: Ipv4Addr::from(addr),
            network: Network::new(Ipv4Addr::from(addr), prefix).unwrap(),
        };
        let ifaces = [iface([192, 168, 1, 10], 24), iface([10, 1, 0, 5], 22)];
        assert_eq!(
            broadcast_for(Ipv4Addr::new(192, 168, 1, 77), &ifaces),
            Some(Ipv4Addr::new(192, 168, 1, 255))
        );
        assert_eq!(
            broadcast_for(Ipv4Addr::new(10, 1, 2, 9), &ifaces),
            Some(Ipv4Addr::new(10, 1, 3, 255))
        );
        // Not on a directly attached subnet: refused.
        assert_eq!(broadcast_for(Ipv4Addr::new(172, 16, 0, 1), &ifaces), None);
    }
}
