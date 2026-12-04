// SPDX-License-Identifier: GPL-3.0-or-later
//! A small SNMP agent that answers from a recorded walk, for tests (the
//! server's and the browser's): Get, GetNext and GetBulk over v2c or v3
//! (one user, SHA authentication and AES privacy as the client does).
//! Built with the `agent` feature only; never part of the apps or the
//! server.

use std::collections::BTreeMap;
use std::ops::Bound;
use std::time::Instant;

use tokio::net::UdpSocket;

use super::ber::*;
use super::message::{self, Keys, Pdu, UsmParams};
use super::usm::{self, AuthProto, PrivProto};
use super::{Oid, Value, Walk};

/// A v3 user the agent knows.
pub struct User {
    pub name: String,
    pub auth: Option<(AuthProto, String)>,
    pub privacy: Option<(PrivProto, String)>,
}

pub struct Agent {
    rows: BTreeMap<Oid, Value>,
    community: Option<String>,
    user: Option<(User, Keys)>,
    engine_id: Vec<u8>,
    started: Instant,
    salt: u64,
}

const STATS: [u32; 9] = [1, 3, 6, 1, 6, 3, 15, 1, 1];

impl Agent {
    /// An agent for `walk`: v2c with `community`, and/or v3 with `user`.
    pub fn new(walk: Walk, community: Option<String>, user: Option<User>) -> Agent {
        let engine_id = b"\x80\x00\x1f\x88\x04opnterm-test".to_vec();
        let user = user.map(|u| {
            let mut keys = Keys::default();
            if let Some((p, pw)) = &u.auth {
                keys.auth = Some((*p, usm::localize(*p, pw.as_bytes(), &engine_id)));
                if let Some((pp, ppw)) = &u.privacy {
                    keys.privacy = Some((*pp, usm::localize(*p, ppw.as_bytes(), &engine_id)));
                }
            }
            (u, keys)
        });
        Agent {
            rows: walk.into_iter().collect(),
            community,
            user,
            engine_id,
            started: Instant::now(),
            salt: 1,
        }
    }

    /// Answers requests on `sock` until the task is dropped.
    pub async fn serve(mut self, sock: UdpSocket) {
        let mut buf = vec![0u8; 65_535];
        loop {
            let Ok((n, from)) = sock.recv_from(&mut buf).await else {
                continue;
            };
            if let Some(answer) = self.answer(&buf[..n]) {
                let _ = sock.send_to(&answer, from).await;
            }
        }
    }

    fn respond(&self, req: &Pdu) -> Pdu {
        let mut binds = Vec::new();
        match req.tag {
            GET_REQUEST => {
                for (o, _) in &req.binds {
                    binds.push((
                        o.clone(),
                        self.rows.get(o).cloned().unwrap_or(Value::NoSuch),
                    ));
                }
            }
            GET_NEXT_REQUEST => {
                for (o, _) in &req.binds {
                    binds.push(self.next_after(o));
                }
            }
            GET_BULK_REQUEST => {
                let reps = req.b.clamp(0, 100) as usize;
                for (o, _) in &req.binds {
                    let mut at = o.clone();
                    for _ in 0..reps {
                        let (n, v) = self.next_after(&at);
                        let end = v == Value::End;
                        at = n.clone();
                        binds.push((n, v));
                        if end {
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
        Pdu {
            tag: GET_RESPONSE,
            request_id: req.request_id,
            a: 0,
            b: 0,
            binds,
        }
    }

    fn next_after(&self, o: &Oid) -> (Oid, Value) {
        self.rows
            .range::<Oid, _>((Bound::Excluded(o), Bound::Unbounded))
            .next()
            .map(|(k, v)| (k.clone(), v.clone()))
            .unwrap_or_else(|| (o.clone(), Value::End))
    }

    /// The answer to one message, if any.
    pub fn answer(&mut self, b: &[u8]) -> Option<Vec<u8>> {
        match message::version(b)? {
            message::V2C => {
                let (community, pdu) = message::parse_v2c(b)?;
                // A wrong community gets no answer, as real agents do.
                if self.community.as_deref().map(str::as_bytes) != Some(community.as_slice()) {
                    return None;
                }
                Some(message::v2c(&community, &self.respond(&pdu)))
            }
            message::V3 => self.answer_v3(b),
            _ => None,
        }
    }

    fn usm_now(&self, user: &[u8]) -> UsmParams {
        UsmParams {
            engine_id: self.engine_id.clone(),
            boots: 1,
            time: self.started.elapsed().as_secs() as u32,
            user: user.to_vec(),
            ..Default::default()
        }
    }

    fn report(&self, msg_id: i32, request_id: i32, stat: u32, user: &[u8]) -> Vec<u8> {
        let mut o = STATS.to_vec();
        o.extend([stat, 0]);
        let pdu = Pdu {
            tag: REPORT,
            request_id,
            a: 0,
            b: 0,
            binds: vec![(o, Value::Counter(1))],
        };
        message::v3(
            msg_id,
            false,
            &self.usm_now(user),
            &Keys::default(),
            message::scoped(&self.engine_id, &pdu),
            [0; 8],
        )
    }

    fn answer_v3(&mut self, b: &[u8]) -> Option<Vec<u8>> {
        let r = message::parse_v3(b)?;
        if r.usm.engine_id.is_empty() {
            // Discovery.
            let pdu = r.open(b, &Keys::default()).ok()?;
            return Some(self.report(r.msg_id, pdu.request_id, 4, &[]));
        }
        let Some((user, keys)) = &self.user else {
            return Some(self.report(r.msg_id, 0, 3, &r.usm.user));
        };
        if user.name.as_bytes() != r.usm.user.as_slice() {
            return Some(self.report(r.msg_id, 0, 3, &r.usm.user));
        }
        if r.flags & 0x03 != keys.flags() {
            return Some(self.report(r.msg_id, 0, 1, &r.usm.user));
        }
        let pdu = match r.open(b, keys) {
            Ok(p) => p,
            Err(message::OpenError::WrongDigest) => {
                return Some(self.report(r.msg_id, 0, 5, &r.usm.user));
            }
            Err(_) => return Some(self.report(r.msg_id, 0, 6, &r.usm.user)),
        };
        let now = self.started.elapsed().as_secs() as u32;
        if r.usm.boots != 1 || r.usm.time.abs_diff(now) > 150 {
            return Some(self.report(r.msg_id, pdu.request_id, 2, &r.usm.user));
        }
        let keys = keys.clone();
        let user_name = r.usm.user.clone();
        let resp = self.respond(&pdu);
        self.salt = self.salt.wrapping_add(1);
        Some(message::v3(
            r.msg_id,
            false,
            &self.usm_now(&user_name),
            &keys,
            message::scoped(&self.engine_id, &resp),
            self.salt.to_be_bytes(),
        ))
    }
}
