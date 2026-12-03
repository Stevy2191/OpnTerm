// SPDX-License-Identifier: GPL-3.0-or-later
//! Host names looked up through the network: A and AAAA queries to the
//! network's own name servers, sent inside the tunnel. A name like
//! `nas.lan` then never reaches the resolver of the network the computer
//! is on (a café's, a hotel's). With no name servers set, the computer's
//! own resolver is used, and [`Resolved::via`] says so for the app to show.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use hickory_proto::op::{Message, MessageType, OpCode, Query, ResponseCode};
use hickory_proto::rr::{Name, RData, RecordType};

use crate::device::{Tunnel, WgError};

/// How long each name server gets to answer.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(2);
/// The DNS port.
const DNS_PORT: u16 = 53;
/// The most addresses kept from one answer.
const MAX_ADDRS: usize = 16;

/// Where an answer came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// It was an address already; nothing was looked up.
    Address,
    /// The network's name servers, through the tunnel.
    Network,
    /// The computer's own resolver: the network has no name servers.
    System,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// IPv4 addresses first.
    pub addrs: Vec<IpAddr>,
    pub via: Via,
}

fn dns_err(name: &str, why: impl Into<String>) -> WgError {
    WgError::Dns {
        name: name.chars().filter(|c| !c.is_control()).take(253).collect(),
        why: why.into(),
    }
}

fn random_id() -> u16 {
    let mut b = [0u8; 2];
    // A failing generator only makes the id guessable inside the tunnel.
    let _ = getrandom::fill(&mut b);
    u16::from_le_bytes(b)
}

fn query(id: u16, name: &Name, kind: RecordType) -> Option<Vec<u8>> {
    let mut m = Message::new(id, MessageType::Query, OpCode::Query);
    m.metadata.recursion_desired = true;
    m.add_query(Query::query(name.clone(), kind));
    m.to_vec().ok()
}

/// What one server said about one query.
enum Answer {
    Addrs(Vec<IpAddr>),
    NoSuchName,
    Failed(ResponseCode),
}

/// Reads a reply to query `id` for `name` and `kind`; `None` if it is not
/// one (another id, another question, not a reply).
fn read_reply(bytes: &[u8], id: u16, name: &Name, kind: RecordType) -> Option<Answer> {
    let m = Message::from_vec(bytes).ok()?;
    let q = m.queries.first()?;
    if m.metadata.id != id
        || m.metadata.message_type != MessageType::Response
        || q.query_type() != kind
        // Names compare without regard to case.
        || q.name() != name
    {
        return None;
    }
    Some(match m.metadata.response_code {
        ResponseCode::NoError => Answer::Addrs(
            m.answers
                .iter()
                .filter_map(|r| match &r.data {
                    RData::A(a) if kind == RecordType::A => Some(IpAddr::V4(a.0)),
                    RData::AAAA(a) if kind == RecordType::AAAA => Some(IpAddr::V6(a.0)),
                    _ => None,
                })
                .take(MAX_ADDRS)
                .collect(),
        ),
        ResponseCode::NXDomain => Answer::NoSuchName,
        other => Answer::Failed(other),
    })
}

impl Tunnel {
    /// Looks up `name`'s addresses: through the network's name servers if
    /// it has any, else with the computer's resolver. An address is
    /// returned as it is.
    pub async fn lookup(&self, name: &str) -> Result<Resolved, WgError> {
        let name = name.trim();
        if let Ok(ip) = name.trim_start_matches('[').trim_end_matches(']').parse() {
            return Ok(Resolved {
                addrs: vec![ip],
                via: Via::Address,
            });
        }
        if self.dns.is_empty() {
            return system_lookup(name).await;
        }
        let fqdn = if name.ends_with('.') {
            name.to_string()
        } else {
            format!("{name}.")
        };
        let parsed = Name::from_ascii(&fqdn)
            .ok()
            .filter(|n| name.len() <= 253 && !n.is_root());
        let Some(dns_name) = parsed else {
            return Err(dns_err(name, "it is not a host name"));
        };
        // A name server outside the allowed addresses is never asked; with
        // none left, say so now rather than after a handshake.
        let servers: Vec<IpAddr> = self
            .dns
            .iter()
            .copied()
            .filter(|s| self.allows(*s))
            .collect();
        if servers.is_empty() {
            return Err(dns_err(
                name,
                format!(
                    "the network's name server {} is not in its allowed addresses (AllowedIPs)",
                    self.dns[0]
                ),
            ));
        }
        self.wait_up().await?;
        let socket = self.bind_udp(None)?;
        for server in servers {
            match ask(&socket, server, &dns_name).await {
                Ok(addrs) if !addrs.is_empty() => {
                    return Ok(Resolved {
                        addrs,
                        via: Via::Network,
                    });
                }
                Ok(_) => return Err(dns_err(name, "it has no address")),
                Err(Some(e)) => return Err(dns_err(name, e)),
                // No answer: try the next server.
                Err(None) => {}
            }
        }
        Err(dns_err(name, "the network's name servers did not answer"))
    }
}

/// Asks one server for A and AAAA. `Err(None)`: no answer in time.
async fn ask(
    socket: &crate::udp::WgUdp,
    server: IpAddr,
    name: &Name,
) -> Result<Vec<IpAddr>, Option<String>> {
    let to = SocketAddr::new(server, DNS_PORT);
    let kinds = [RecordType::A, RecordType::AAAA];
    let ids = [random_id(), random_id()];
    for (id, kind) in ids.iter().zip(kinds) {
        let q = query(*id, name, kind).ok_or_else(|| Some("cannot write the query".to_string()))?;
        socket
            .send_to(&q, to)
            .await
            .map_err(|e| Some(e.to_string()))?;
    }
    let mut answers: [Option<Answer>; 2] = [None, None];
    let collect = async {
        let mut buf = vec![0u8; 4096];
        while answers.iter().any(Option::is_none) {
            let Ok((n, from)) = socket.recv_from(&mut buf).await else {
                return;
            };
            if from != to {
                continue;
            }
            for (i, kind) in kinds.into_iter().enumerate() {
                if answers[i].is_none()
                    && let Some(a) = read_reply(&buf[..n], ids[i], name, kind)
                {
                    answers[i] = Some(a);
                }
            }
        }
    };
    let _ = tokio::time::timeout(QUERY_TIMEOUT, collect).await;
    let mut addrs = Vec::new();
    let mut heard = false;
    for a in answers.into_iter().flatten() {
        heard = true;
        match a {
            Answer::Addrs(found) => addrs.extend(found),
            Answer::NoSuchName => return Err(Some("no such host".into())),
            Answer::Failed(code) => {
                return Err(Some(format!("the name server answered {code}")));
            }
        }
    }
    if heard { Ok(addrs) } else { Err(None) }
}

async fn system_lookup(name: &str) -> Result<Resolved, WgError> {
    let found = tokio::net::lookup_host((name, 0))
        .await
        .map_err(|e| dns_err(name, e.to_string()))?;
    let mut addrs: Vec<IpAddr> = Vec::new();
    for a in found {
        if !addrs.contains(&a.ip()) {
            addrs.push(a.ip());
        }
    }
    addrs.sort_by_key(|a| a.is_ipv6());
    addrs.truncate(MAX_ADDRS);
    if addrs.is_empty() {
        return Err(dns_err(name, "it has no address"));
    }
    Ok(Resolved {
        addrs,
        via: Via::System,
    })
}
