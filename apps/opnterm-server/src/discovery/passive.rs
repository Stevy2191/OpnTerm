// SPDX-License-Identifier: AGPL-3.0-or-later
//! Passive listening between scans (host networking only): Bonjour
//! announcements on 224.0.0.251:5353, and with `OPNTERM_DISCOVERY_CAPTURE`
//! the ARP and DHCP the `opnterm-capture` helper hears. What is heard is
//! gathered here and written every [`FLUSH`] to the remembered devices at
//! those addresses or MACs ([`super::store::mark_heard`]); a device never
//! scanned is not added.

use crate::api::State;
use crate::capture::Line;
use opnterm_proto::discovery::Device;
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

const FLUSH: Duration = Duration::from_secs(30);
/// Sightings gathered between writes; more are dropped until the next.
const MAX_PENDING: usize = 4096;
const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;
/// Names and services kept per device.
const MAX_ITEMS: usize = 16;

/// Something heard about one device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sighting {
    pub ip: Option<Ipv4Addr>,
    pub mac: Option<String>,
    /// "Bonjour", "ARP" or "DHCP".
    pub source: &'static str,
    /// (source, name).
    pub names: Vec<(String, String)>,
    pub host_names: Vec<String>,
    pub services: Vec<String>,
    pub dhcp_hostname: Option<String>,
    pub dhcp_vendor: Option<String>,
}

fn add<T: PartialEq>(list: &mut Vec<T>, x: T) -> bool {
    if list.contains(&x) || list.len() >= MAX_ITEMS {
        return false;
    }
    list.push(x);
    true
}

impl Sighting {
    /// Adds what was heard to a device's details. Returns whether anything
    /// changed.
    pub fn apply(&self, d: &mut Device) -> bool {
        let mut changed = add(&mut d.heard, self.source.to_string());
        for n in &self.names {
            changed |= add(&mut d.names, n.clone());
        }
        for h in &self.host_names {
            changed |= add(&mut d.host_names, h.clone());
        }
        for s in &self.services {
            changed |= add(&mut d.services, s.clone());
        }
        if self.dhcp_hostname.is_some() && d.dhcp_hostname != self.dhcp_hostname {
            d.dhcp_hostname = self.dhcp_hostname.clone();
            changed = true;
        }
        if self.dhcp_vendor.is_some() && d.dhcp_vendor != self.dhcp_vendor {
            d.dhcp_vendor = self.dhcp_vendor.clone();
            changed = true;
        }
        if d.name.is_none()
            && let Some((_, n)) = d.names.first()
        {
            d.name = Some(n.clone());
            changed = true;
        }
        changed
    }

    /// From a line of the capture helper.
    pub fn from_line(l: Line) -> Option<Sighting> {
        match l {
            Line::Ready => None,
            Line::Arp { mac, ip } => Some(Sighting {
                ip: Some(ip),
                mac: Some(mac),
                source: "ARP",
                ..Default::default()
            }),
            Line::Dhcp {
                mac,
                ip,
                hostname,
                vendor,
            } => Some(Sighting {
                ip,
                mac: Some(mac),
                source: "DHCP",
                dhcp_hostname: hostname,
                dhcp_vendor: vendor,
                ..Default::default()
            }),
        }
    }

    /// From a Bonjour answer sent from `from`.
    pub fn from_mdns(r: opnterm_scan::names::mdns::Reply, from: Ipv4Addr) -> Option<Sighting> {
        let mut s = Sighting {
            ip: Some(from),
            source: "Bonjour",
            ..Default::default()
        };
        for (_, name) in r.friendly.into_iter().chain(r.instances) {
            add(&mut s.names, ("Bonjour".to_string(), name));
        }
        for h in r.hosts {
            add(&mut s.host_names, h);
        }
        for t in r.service_types {
            add(&mut s.services, t);
        }
        (!s.names.is_empty() || !s.host_names.is_empty() || !s.services.is_empty()).then_some(s)
    }
}

/// Sightings waiting to be written.
#[derive(Default)]
pub struct Heard {
    pending: Mutex<Vec<Sighting>>,
}

impl Heard {
    pub fn push(&self, s: Sighting) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if p.len() < MAX_PENDING && !p.contains(&s) {
            p.push(s);
        }
    }

    fn take(&self) -> Vec<Sighting> {
        std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Starts the Bonjour listener, the capture helper (when asked for) and
/// the writer.
pub fn spawn(state: State) {
    match mdns_socket() {
        Ok(sock) => {
            state.discovery.listening.store(true, Ordering::Relaxed);
            tokio::spawn(listen_mdns(state.clone(), sock));
        }
        Err(e) => tracing::warn!("discovery: the Bonjour listener could not start: {e}"),
    }
    if state.discovery.config.capture {
        tokio::spawn(run_capture(state.clone()));
    }
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(FLUSH);
        loop {
            tick.tick().await;
            let heard = state.discovery.passive.take();
            if heard.is_empty() {
                continue;
            }
            let now = super::scan::now_ms();
            match state
                .db
                .call(move |c| super::store::mark_heard(c, &heard, now))
                .await
            {
                Ok(_) => {}
                Err(e) => tracing::warn!("discovery: could not save what was heard: {e}"),
            }
        }
    });
}

/// A socket on 5353 shared with any other Bonjour program on the machine,
/// in the group on every interface.
fn mdns_socket() -> std::io::Result<tokio::net::UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    #[cfg(unix)]
    s.set_reuse_port(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT)).into())?;
    let mut joined = 0;
    for i in opnterm_scan::interfaces() {
        if s.join_multicast_v4(&MDNS_GROUP, &i.addr).is_ok() {
            joined += 1;
        }
    }
    if joined == 0 {
        s.join_multicast_v4(&MDNS_GROUP, &Ipv4Addr::UNSPECIFIED)?;
    }
    tokio::net::UdpSocket::from_std(s.into())
}

async fn listen_mdns(state: State, sock: tokio::net::UdpSocket) {
    let mut buf = vec![0u8; 9000];
    loop {
        let (n, from) = match sock.recv_from(&mut buf).await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!("discovery: the Bonjour listener stopped: {e}");
                state.discovery.listening.store(false, Ordering::Relaxed);
                return;
            }
        };
        let SocketAddr::V4(from) = from else { continue };
        if let Some(s) = opnterm_scan::names::mdns::parse_reply(&buf[..n], *from.ip())
            .and_then(|r| Sighting::from_mdns(r, *from.ip()))
        {
            state.discovery.passive.push(s);
        }
    }
}

/// Runs the capture helper next to the server's own program and reads
/// its lines. Capture shows as on from its first line (the socket is
/// open) until it ends; it is not started again.
async fn run_capture(state: State) {
    use tokio::io::AsyncBufReadExt;
    let Some(helper) = std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name("opnterm-capture"))
    else {
        return;
    };
    let mut child = match tokio::process::Command::new(&helper)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("discovery: the capture helper could not start: {e}");
            return;
        }
    };
    let Some(out) = child.stdout.take() else {
        return;
    };
    let mut lines = tokio::io::BufReader::new(out).lines();
    let mut kinds: HashMap<&'static str, u64> = HashMap::new();
    while let Ok(Some(l)) = lines.next_line().await {
        let Ok(line) = serde_json::from_str::<Line>(&l) else {
            continue;
        };
        if line == Line::Ready {
            state.discovery.capture.store(true, Ordering::Relaxed);
            tracing::info!("discovery: passive ARP and DHCP capture is running");
            continue;
        }
        if let Some(s) = Sighting::from_line(line) {
            *kinds.entry(s.source).or_default() += 1;
            state.discovery.passive.push(s);
        }
    }
    state.discovery.capture.store(false, Ordering::Relaxed);
    let mut why = String::new();
    if let Some(mut err) = child.stderr.take() {
        use tokio::io::AsyncReadExt;
        let mut b = Vec::new();
        let _ = (&mut err).take(1024).read_to_end(&mut b).await;
        why = String::from_utf8_lossy(&b).trim().to_string();
    }
    let _ = child.wait().await;
    tracing::warn!(
        "discovery: the passive capture stopped{}",
        if why.is_empty() {
            String::new()
        } else {
            format!(": {why}")
        }
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_heard_is_added_once() {
        let mut d = Device::default();
        let s = Sighting {
            ip: Some(Ipv4Addr::new(10, 0, 0, 2)),
            source: "Bonjour",
            names: vec![("Bonjour".into(), "Office printer".into())],
            services: vec!["_ipp._tcp".into()],
            ..Default::default()
        };
        assert!(s.apply(&mut d));
        assert_eq!(d.heard, vec!["Bonjour".to_string()]);
        assert_eq!(d.name.as_deref(), Some("Office printer"));
        assert!(!s.apply(&mut d));
        let dhcp = Sighting::from_line(Line::Dhcp {
            mac: "a4:83:e7:01:02:03".into(),
            ip: None,
            hostname: Some("laptop".into()),
            vendor: Some("MSFT 5.0".into()),
        })
        .unwrap();
        assert!(dhcp.apply(&mut d));
        assert_eq!(d.heard, vec!["Bonjour".to_string(), "DHCP".into()]);
        assert_eq!(d.dhcp_hostname.as_deref(), Some("laptop"));
        assert_eq!(Sighting::from_line(Line::Ready), None);
    }
}
