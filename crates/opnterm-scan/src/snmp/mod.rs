// SPDX-License-Identifier: GPL-3.0-or-later
//! SNMP walks of managed switches, for the topology: the neighbours they
//! learned over LLDP and CDP and their forwarding tables
//! ([`crate::topology`]).
//!
//! - v2c with a community string, or v3 with a user, SHA authentication
//!   and AES privacy ([`usm`]). The engine is discovered first, as RFC
//!   3414 says, and the keys are made for it.
//! - Tables are read with GetBulk, in order; a walk stops at the end of
//!   its subtree, at an OID that does not grow, or at [`MAX_ROWS`].
//! - Everything read is untrusted: the BER reader ([`ber`]) is bounded,
//!   and v3 answers whose signature does not check are dropped.
//! - Secrets are never logged and never part of an error.

pub mod ber;
pub mod message;
pub mod usm;

#[cfg(feature = "agent")]
pub mod agent;

use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use zeroize::Zeroizing;

use message::{Keys, Pdu, UsmParams};
use usm::{AuthProto, PrivProto};

/// An OID's arcs.
pub type Oid = Vec<u32>;

/// A walk: each OID and its value, in order.
pub type Walk = Vec<(Oid, Value)>;

/// The SNMP port.
pub const PORT: u16 = 161;
/// The most rows one walk reads.
pub const MAX_ROWS: usize = 50_000;
/// Rows asked for in each GetBulk.
const REPETITIONS: i64 = 30;

/// A value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    Oid(Oid),
    Ip([u8; 4]),
    Counter(u64),
    Gauge(u64),
    Ticks(u64),
    Counter64(u64),
    Null,
    /// noSuchObject or noSuchInstance.
    NoSuch,
    /// endOfMibView.
    End,
}

impl Value {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Counter(n) | Value::Gauge(n) | Value::Ticks(n) | Value::Counter64(n) => {
                i64::try_from(*n).ok()
            }
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }

    /// Printable text (lossy), trimmed of NULs and spaces.
    pub fn as_text(&self) -> Option<String> {
        let b = self.as_bytes()?;
        let s = String::from_utf8_lossy(b);
        let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
        Some(s.to_string())
    }
}

/// How OpnTerm signs in to a switch.
#[derive(Clone)]
pub enum Security {
    V2c {
        community: Zeroizing<String>,
    },
    V3 {
        user: String,
        /// None: noAuthNoPriv.
        auth: Option<(AuthProto, Zeroizing<String>)>,
        /// Needs `auth`.
        privacy: Option<(PrivProto, Zeroizing<String>)>,
    },
}

impl fmt::Debug for Security {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the secrets.
        match self {
            Security::V2c { .. } => f.write_str("V2c"),
            Security::V3 {
                user,
                auth,
                privacy,
            } => write!(
                f,
                "V3 {{ user: {user:?}, auth: {:?}, privacy: {:?} }}",
                auth.as_ref().map(|a| a.0),
                privacy.as_ref().map(|p| p.0)
            ),
        }
    }
}

/// Why a walk failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Nothing came back (or only answers whose signature did not check).
    NoAnswer,
    /// The switch said no: why, in words.
    Refused(String),
    /// An answer that could not be read.
    Malformed,
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoAnswer => f.write_str(
                "the switch did not answer SNMP: check its address and port, that SNMP is on, \
                 and the community or the SNMPv3 user and passwords",
            ),
            Error::Refused(why) => write!(f, "the switch refused: {why}"),
            Error::Malformed => f.write_str("the switch's answer could not be read"),
            Error::Io(e) => write!(f, "could not send to the switch: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// The words for an error status in a response.
fn error_status(n: i64) -> String {
    match n {
        1 => "the answer would be too big".into(),
        2 => "no such name".into(),
        5 => "a general error".into(),
        6 => "no access to what was asked (check the community's or user's view)".into(),
        16 => "authorization error".into(),
        n => format!("error status {n}"),
    }
}

/// usmStats counters a Report names.
const USM_STATS: [u32; 9] = [1, 3, 6, 1, 6, 3, 15, 1, 1];

fn report_words(binds: &[(Oid, Value)]) -> (Option<u32>, String) {
    let which = binds.first().and_then(|(o, _)| {
        o.strip_prefix(&USM_STATS[..])
            .and_then(|r| r.first().copied())
    });
    let words = match which {
        Some(1) => "the switch does not allow this security level for the user",
        Some(2) => "the switch's clock is out of step",
        Some(3) => "the switch does not know this SNMPv3 user",
        Some(4) => "unknown engine",
        Some(5) => "the authentication password is wrong",
        Some(6) => "the privacy password is wrong",
        _ => "a report the switch sent",
    };
    (which, words.to_string())
}

/// The engine a v3 client talks to, and its keys there.
struct Engine {
    id: Vec<u8>,
    boots: u32,
    time: u32,
    at: Instant,
    keys: Keys,
}

impl Engine {
    fn time_now(&self) -> u32 {
        self.time
            .saturating_add(self.at.elapsed().as_secs().min(u32::MAX as u64) as u32)
    }
}

/// A conversation with one switch.
pub struct Client {
    sock: UdpSocket,
    peer: SocketAddr,
    security: Security,
    timeout: Duration,
    retries: u32,
    next_id: i32,
    engine: Option<Engine>,
    salt: u64,
}

impl Client {
    /// Opens a client to `peer`: for v3, finds the switch's engine and
    /// makes the keys for it.
    pub async fn connect(
        peer: SocketAddr,
        security: Security,
        timeout: Duration,
    ) -> Result<Client, Error> {
        let bind: SocketAddr = if peer.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let sock = UdpSocket::bind(bind)
            .await
            .map_err(|e| Error::Io(e.to_string()))?;
        let seed = crate::names::request_id();
        let mut c = Client {
            sock,
            peer,
            security,
            timeout,
            retries: 2,
            next_id: (seed & 0x3fff_ffff) as i32 + 1,
            engine: None,
            salt: (u64::from(seed) << 32) ^ u64::from(crate::names::request_id().rotate_left(7)),
        };
        if matches!(c.security, Security::V3 { .. }) {
            c.discover().await?;
        }
        Ok(c)
    }

    fn id(&mut self) -> i32 {
        self.next_id = self.next_id.wrapping_add(1) & 0x7fff_ffff;
        self.next_id
    }

    /// RFC 3414 4: an unauthenticated request with an empty engine ID
    /// draws a report that carries the engine's ID, boots and time.
    async fn discover(&mut self) -> Result<(), Error> {
        let id = self.id();
        let pdu = Pdu {
            tag: ber::GET_REQUEST,
            request_id: id,
            a: 0,
            b: 0,
            binds: Vec::new(),
        };
        let msg = message::v3(
            id,
            true,
            &UsmParams::default(),
            &Keys::default(),
            message::scoped(&[], &pdu),
            [0; 8],
        );
        let raw = self
            .exchange(&msg, |b| {
                let r = message::parse_v3(b)?;
                (r.msg_id == id && !r.usm.engine_id.is_empty()).then_some(r)
            })
            .await?;
        let Security::V3 { auth, privacy, .. } = &self.security else {
            return Err(Error::Malformed);
        };
        let engine_id = raw.usm.engine_id.clone();
        let mut keys = Keys::default();
        if let Some((proto, pw)) = auth {
            keys.auth = Some((*proto, usm::localize(*proto, pw.as_bytes(), &engine_id)));
            if let Some((pp, ppw)) = privacy {
                // The privacy key is made with the authentication hash.
                keys.privacy = Some((*pp, usm::localize(*proto, ppw.as_bytes(), &engine_id)));
            }
        }
        self.engine = Some(Engine {
            id: engine_id,
            boots: raw.usm.boots,
            time: raw.usm.time,
            at: Instant::now(),
            keys,
        });
        Ok(())
    }

    /// Sends `msg` (again after each timeout) until `accept` takes an
    /// answer.
    async fn exchange<T>(
        &self,
        msg: &[u8],
        accept: impl Fn(&[u8]) -> Option<T>,
    ) -> Result<T, Error> {
        let mut buf = vec![0u8; 65_535];
        for _ in 0..=self.retries {
            self.sock
                .send_to(msg, self.peer)
                .await
                .map_err(|e| Error::Io(e.to_string()))?;
            let deadline = tokio::time::Instant::now() + self.timeout;
            loop {
                let got = tokio::time::timeout_at(deadline, self.sock.recv_from(&mut buf)).await;
                let Ok(Ok((n, from))) = got else {
                    break;
                };
                if from.ip() != self.peer.ip() {
                    continue;
                }
                if let Some(t) = accept(&buf[..n]) {
                    return Ok(t);
                }
            }
        }
        Err(Error::NoAnswer)
    }

    /// One request and its response PDU.
    pub async fn request(
        &mut self,
        tag: u8,
        a: i64,
        b: i64,
        oids: &[&[u32]],
    ) -> Result<Pdu, Error> {
        // v3: once more after the switch says the clock moved.
        for _ in 0..2 {
            let id = self.id();
            let pdu = Pdu {
                tag,
                request_id: id,
                a,
                b,
                binds: oids.iter().map(|o| (o.to_vec(), Value::Null)).collect(),
            };
            let got = match &self.security {
                Security::V2c { community } => {
                    let msg = message::v2c(community.as_bytes(), &pdu);
                    self.exchange(&msg, |b| {
                        let (_, p) = message::parse_v2c(b)?;
                        (p.request_id == id).then_some(p)
                    })
                    .await?
                }
                Security::V3 { user, .. } => {
                    self.salt = self.salt.wrapping_add(1);
                    let e = self.engine.as_ref().ok_or(Error::Malformed)?;
                    let usm = UsmParams {
                        engine_id: e.id.clone(),
                        boots: e.boots,
                        time: e.time_now(),
                        user: user.as_bytes().to_vec(),
                        ..Default::default()
                    };
                    let msg = message::v3(
                        id,
                        true,
                        &usm,
                        &e.keys,
                        message::scoped(&e.id, &pdu),
                        self.salt.to_be_bytes(),
                    );
                    let keys = e.keys.clone();
                    let (r, p) = self
                        .exchange(&msg, |b| {
                            let r = message::parse_v3(b)?;
                            if r.msg_id != id {
                                return None;
                            }
                            // A report may come unsigned (wrong user or
                            // key); an answer must check.
                            match r.open(b, &keys) {
                                Ok(p) => Some((r, p)),
                                Err(_) => {
                                    let plain = r.open(b, &Keys::default()).ok()?;
                                    (plain.tag == ber::REPORT).then_some((r, plain))
                                }
                            }
                        })
                        .await?;
                    if p.tag == ber::REPORT {
                        let (which, words) = report_words(&p.binds);
                        if which == Some(2) {
                            if let Some(e) = self.engine.as_mut() {
                                e.boots = r.usm.boots;
                                e.time = r.usm.time;
                                e.at = Instant::now();
                            }
                            continue;
                        }
                        return Err(Error::Refused(words));
                    }
                    p
                }
            };
            if got.tag != ber::GET_RESPONSE {
                return Err(Error::Malformed);
            }
            if got.a != 0 {
                return Err(Error::Refused(error_status(got.a)));
            }
            return Ok(got);
        }
        Err(Error::Refused("the switch's clock is out of step".into()))
    }

    /// Every row under `root`, in order.
    pub async fn walk(&mut self, root: &[u32]) -> Result<Walk, Error> {
        self.walk_at_most(root, MAX_ROWS).await
    }

    /// The first `max` rows under `root` (at most [`MAX_ROWS`]), in order.
    pub async fn walk_at_most(&mut self, root: &[u32], max: usize) -> Result<Walk, Error> {
        let max = max.min(MAX_ROWS);
        let mut out: Walk = Vec::new();
        let mut from: Oid = root.to_vec();
        loop {
            let p = self
                .request(ber::GET_BULK_REQUEST, 0, REPETITIONS, &[&from])
                .await?;
            if p.binds.is_empty() {
                return Ok(out);
            }
            for (o, v) in p.binds {
                if v == Value::End || !o.starts_with(root) || o <= from {
                    return Ok(out);
                }
                from = o.clone();
                out.push((o, v));
                if out.len() >= max {
                    return Ok(out);
                }
            }
        }
    }
}

/// Reads `snmpwalk -On` output (recorded walks, for tests and the test
/// agent): `.1.3.6.1.2.1.1.5.0 = STRING: "sw1"`. Strings span one line.
pub fn parse_walk_text(text: &str) -> Walk {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((o, rest)) = line.split_once(" = ") else {
            continue;
        };
        let Some(o) = parse_oid(o) else {
            continue;
        };
        let (kind, v) = rest.split_once(": ").unwrap_or((rest, ""));
        let v = v.trim();
        let value = match kind.trim() {
            "STRING" => Value::Bytes(unquote(v).into_bytes()),
            "\"\"" => Value::Bytes(Vec::new()),
            "Hex-STRING" => Value::Bytes(
                v.split_whitespace()
                    .filter_map(|h| u8::from_str_radix(h, 16).ok())
                    .collect(),
            ),
            "INTEGER" => {
                // `up(1)` or `5`.
                let n = v
                    .rsplit_once('(')
                    .map(|(_, n)| n.trim_end_matches(')'))
                    .unwrap_or(v);
                match n.parse() {
                    Ok(n) => Value::Int(n),
                    Err(_) => continue,
                }
            }
            "OID" => match parse_oid(v) {
                Some(o) => Value::Oid(o),
                None => continue,
            },
            "IpAddress" => match v.parse::<Ipv4Addr>() {
                Ok(a) => Value::Ip(a.octets()),
                Err(_) => continue,
            },
            "Counter32" => Value::Counter(v.parse().unwrap_or(0)),
            "Gauge32" => Value::Gauge(v.parse().unwrap_or(0)),
            "Counter64" => Value::Counter64(v.parse().unwrap_or(0)),
            "Timeticks" => Value::Ticks(
                v.trim_start_matches('(')
                    .split(')')
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0),
            ),
            _ => continue,
        };
        out.push((o, value));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn parse_oid(s: &str) -> Option<Oid> {
    let s = s.trim().trim_start_matches('.');
    let o: Option<Oid> = s.split('.').map(|a| a.parse().ok()).collect();
    o.filter(|o| o.len() >= 2)
}

fn unquote(v: &str) -> String {
    let v = v.strip_prefix('"').unwrap_or(v);
    let v = v.strip_suffix('"').unwrap_or(v);
    v.replace("\\\"", "\"").replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_walks_are_read() {
        let w = parse_walk_text(
            r#"
# a comment
.1.3.6.1.2.1.1.5.0 = STRING: "sw-core"
.1.3.6.1.2.1.1.3.0 = Timeticks: (12345) 0:02:03.45
.1.3.6.1.2.1.17.7.1.2.2.1.2.1.0.17.34.51.68.85 = INTEGER: 5
.1.0.8802.1.1.2.1.4.1.1.5.0.1.1 = Hex-STRING: 00 11 22 33 44 55
.1.3.6.1.2.1.2.2.1.8.1 = INTEGER: up(1)
.1.3.6.1.4.1.9.9.23.1.2.1.1.4.1.1 = Hex-STRING: 0A 00 00 02
.1.3.6.1.2.1.1.2.0 = OID: .1.3.6.1.4.1.9.1.1
.1.3.6.1.2.1.4.20.1.1.10.0.0.1 = IpAddress: 10.0.0.1
.1.3.6.1.2.1.1.4.0 = ""
"#,
        );
        assert_eq!(w.len(), 9);
        // Sorted.
        assert_eq!(w[0].0, vec![1, 0, 8802, 1, 1, 2, 1, 4, 1, 1, 5, 0, 1, 1]);
        assert_eq!(w[0].1, Value::Bytes(vec![0, 0x11, 0x22, 0x33, 0x44, 0x55]));
        let get = |o: &[u32]| w.iter().find(|(x, _)| x == o).map(|(_, v)| v.clone());
        assert_eq!(
            get(&[1, 3, 6, 1, 2, 1, 1, 5, 0])
                .unwrap()
                .as_text()
                .unwrap(),
            "sw-core"
        );
        assert_eq!(get(&[1, 3, 6, 1, 2, 1, 1, 3, 0]), Some(Value::Ticks(12345)));
        assert_eq!(get(&[1, 3, 6, 1, 2, 1, 2, 2, 1, 8, 1]), Some(Value::Int(1)));
        assert_eq!(
            get(&[1, 3, 6, 1, 2, 1, 1, 4, 0]),
            Some(Value::Bytes(vec![]))
        );
    }

    #[test]
    fn security_never_prints_secrets() {
        let s = Security::V3 {
            user: "ops".into(),
            auth: Some((AuthProto::Sha256, Zeroizing::new("hunter22hunter".into()))),
            privacy: Some((PrivProto::Aes128, Zeroizing::new("sekrit-priv-pw".into()))),
        };
        let d = format!("{s:?}");
        assert!(!d.contains("hunter") && !d.contains("sekrit"), "{d}");
        let s = Security::V2c {
            community: Zeroizing::new("c0mmunity".into()),
        };
        assert!(!format!("{s:?}").contains("c0mm"));
    }
}
