// SPDX-License-Identifier: GPL-3.0-or-later
//! SNMP messages: PDUs, v2c (a community string) and v3 (RFC 3412's
//! header and RFC 3414's security parameters, signed and encrypted with
//! [`super::usm`]). Shared by the client and the test agent.

use super::ber::*;
use super::usm::{self, AuthProto, PrivProto};
use super::{Oid, Value};
use zeroize::Zeroizing;

pub const V2C: i64 = 1;
pub const V3: i64 = 3;
/// msgFlags.
pub const FLAG_AUTH: u8 = 0x01;
pub const FLAG_PRIV: u8 = 0x02;
pub const FLAG_REPORTABLE: u8 = 0x04;
/// The user-based security model.
const USM: i64 = 3;
/// The largest message either side takes.
pub const MAX_SIZE: i64 = 65507;

/// A PDU. `a` and `b` are the error status and index, or for GetBulk the
/// non-repeaters and max-repetitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pdu {
    pub tag: u8,
    pub request_id: i32,
    pub a: i64,
    pub b: i64,
    pub binds: Vec<(Oid, Value)>,
}

pub fn encode_value(v: &Value) -> Vec<u8> {
    match v {
        Value::Int(i) => int(*i),
        Value::Bytes(b) => tlv(OCTET_STRING, b),
        Value::Oid(o) => oid(o),
        Value::Ip(a) => tlv(IP_ADDRESS, a),
        Value::Counter(n) => unsigned(COUNTER32, *n),
        Value::Gauge(n) => unsigned(GAUGE32, *n),
        Value::Ticks(n) => unsigned(TIME_TICKS, *n),
        Value::Counter64(n) => unsigned(COUNTER64, *n),
        Value::Null => tlv(NULL, &[]),
        Value::NoSuch => tlv(NO_SUCH_OBJECT, &[]),
        Value::End => tlv(END_OF_MIB_VIEW, &[]),
    }
}

fn decode_value(tag: u8, c: &[u8]) -> Option<Value> {
    Some(match tag {
        INTEGER => Value::Int(decode_int(c)?),
        OCTET_STRING => Value::Bytes(c.to_vec()),
        OID => Value::Oid(decode_oid(c)?),
        IP_ADDRESS => Value::Ip(c.try_into().ok()?),
        COUNTER32 => Value::Counter(decode_unsigned(c)?),
        GAUGE32 => Value::Gauge(decode_unsigned(c)?),
        TIME_TICKS => Value::Ticks(decode_unsigned(c)?),
        COUNTER64 => Value::Counter64(decode_unsigned(c)?),
        NULL => Value::Null,
        NO_SUCH_OBJECT | NO_SUCH_INSTANCE => Value::NoSuch,
        END_OF_MIB_VIEW => Value::End,
        // Opaque and the like: kept as bytes.
        _ => Value::Bytes(c.to_vec()),
    })
}

pub fn encode_pdu(p: &Pdu) -> Vec<u8> {
    let mut binds = Vec::new();
    for (o, v) in &p.binds {
        binds.extend(tlv(SEQUENCE, &[oid(o), encode_value(v)].concat()));
    }
    tlv(
        p.tag,
        &[
            int(p.request_id as i64),
            int(p.a),
            int(p.b),
            tlv(SEQUENCE, &binds),
        ]
        .concat(),
    )
}

/// A PDU (its whole TLV). At most 10,000 variable bindings.
pub fn decode_pdu(b: &[u8]) -> Option<Pdu> {
    let (tag, c) = Ber(b).next()?;
    if tag & 0xe0 != 0xa0 {
        return None;
    }
    let mut r = Ber(c);
    let request_id = i32::try_from(r.int()?).ok()?;
    let a = r.int()?;
    let bb = r.int()?;
    let mut list = Ber(r.expect(SEQUENCE)?);
    let mut binds = Vec::new();
    while !list.is_empty() {
        if binds.len() >= 10_000 {
            return None;
        }
        let mut bind = Ber(list.expect(SEQUENCE)?);
        let o = decode_oid(bind.expect(OID)?)?;
        let (t, v) = bind.next()?;
        binds.push((o, decode_value(t, v)?));
    }
    Some(Pdu {
        tag,
        request_id,
        a,
        b: bb,
        binds,
    })
}

/// A v2c message.
pub fn v2c(community: &[u8], pdu: &Pdu) -> Vec<u8> {
    tlv(
        SEQUENCE,
        &[int(V2C), tlv(OCTET_STRING, community), encode_pdu(pdu)].concat(),
    )
}

/// A v2c message's community and PDU.
pub fn parse_v2c(b: &[u8]) -> Option<(Vec<u8>, Pdu)> {
    let mut m = Ber(Ber(b).expect(SEQUENCE)?);
    if m.int()? != V2C {
        return None;
    }
    let community = m.expect(OCTET_STRING)?.to_vec();
    let (tag, c) = m.next()?;
    Some((community, decode_pdu(&tlv(tag, c))?))
}

/// The version of a message (1 for v2c, 3 for v3).
pub fn version(b: &[u8]) -> Option<i64> {
    Ber(Ber(b).expect(SEQUENCE)?).int()
}

/// RFC 3414's security parameters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsmParams {
    pub engine_id: Vec<u8>,
    pub boots: u32,
    pub time: u32,
    pub user: Vec<u8>,
    pub auth: Vec<u8>,
    pub privacy: Vec<u8>,
}

/// The keys of one user at one engine.
#[derive(Clone, Default)]
pub struct Keys {
    pub auth: Option<(AuthProto, Zeroizing<Vec<u8>>)>,
    pub privacy: Option<(PrivProto, Zeroizing<Vec<u8>>)>,
}

impl Keys {
    pub fn flags(&self) -> u8 {
        (if self.auth.is_some() { FLAG_AUTH } else { 0 })
            | (if self.privacy.is_some() { FLAG_PRIV } else { 0 })
    }
}

/// A scoped PDU: the context and the PDU.
pub fn scoped(context_engine: &[u8], pdu: &Pdu) -> Vec<u8> {
    tlv(
        SEQUENCE,
        &[
            tlv(OCTET_STRING, context_engine),
            tlv(OCTET_STRING, &[]),
            encode_pdu(pdu),
        ]
        .concat(),
    )
}

fn parse_scoped(b: &[u8]) -> Option<Pdu> {
    let mut s = Ber(Ber(b).expect(SEQUENCE)?);
    s.expect(OCTET_STRING)?;
    s.expect(OCTET_STRING)?;
    let (tag, c) = s.next()?;
    decode_pdu(&tlv(tag, c))
}

/// A v3 message: `usm.auth` and `usm.privacy` are filled here from `keys`
/// (signed when it has an authentication key, encrypted with `salt` when
/// it has a privacy key).
pub fn v3(
    msg_id: i32,
    reportable: bool,
    usm: &UsmParams,
    keys: &Keys,
    scoped_pdu: Vec<u8>,
    salt: [u8; 8],
) -> Vec<u8> {
    let mut flags = keys.flags();
    if reportable {
        flags |= FLAG_REPORTABLE;
    }
    let mut p = usm.clone();
    p.auth = keys
        .auth
        .as_ref()
        .map(|(proto, _)| vec![0u8; proto.mac_len()])
        .unwrap_or_default();
    let data = match &keys.privacy {
        Some((_, key)) => {
            p.privacy = salt.to_vec();
            let mut d = scoped_pdu;
            usm::aes_cfb(key, p.boots, p.time, &salt, &mut d, true);
            tlv(OCTET_STRING, &d)
        }
        None => {
            p.privacy = Vec::new();
            scoped_pdu
        }
    };
    let header = tlv(
        SEQUENCE,
        &[
            int(msg_id as i64),
            int(MAX_SIZE),
            tlv(OCTET_STRING, &[flags]),
            int(USM),
        ]
        .concat(),
    );
    let before_auth = [
        tlv(OCTET_STRING, &p.engine_id),
        int(p.boots as i64),
        int(p.time as i64),
        tlv(OCTET_STRING, &p.user),
    ]
    .concat();
    let usm_seq = tlv(
        SEQUENCE,
        &[
            before_auth.clone(),
            tlv(OCTET_STRING, &p.auth),
            tlv(OCTET_STRING, &p.privacy),
        ]
        .concat(),
    );
    let version = int(V3);
    let sec = tlv(OCTET_STRING, &usm_seq);
    let body = [version.clone(), header.clone(), sec, data].concat();
    let mut msg = tlv(SEQUENCE, &body);
    if let Some((proto, key)) = &keys.auth {
        // Where the zeros of the authentication parameter are: past the
        // message's header, the version, the header data, the OCTET STRING
        // and SEQUENCE headers of the security parameters, the fields
        // before it, and its own two-byte header (it is 12 or 24 bytes).
        let at = header_len(body.len())
            + version.len()
            + header.len()
            + header_len(usm_seq.len())
            + usm_header_len(&usm_seq)
            + before_auth.len()
            + 2;
        let mac = usm::sign(*proto, key, &msg);
        msg[at..at + mac.len()].copy_from_slice(&mac);
    }
    msg
}

/// The length of the security parameters' SEQUENCE header.
fn usm_header_len(usm_seq: &[u8]) -> usize {
    usm_seq.len() - Ber(usm_seq).expect(SEQUENCE).map(|c| c.len()).unwrap_or(0)
}

/// A v3 message as read, before its keys are known.
#[derive(Debug, Clone)]
pub struct Received {
    pub msg_id: i32,
    pub flags: u8,
    pub usm: UsmParams,
    /// Where the authentication parameter is in the message.
    auth_at: usize,
    /// The scoped PDU, or its encryption.
    data: Vec<u8>,
}

/// Reads a v3 message's header and security parameters.
pub fn parse_v3(b: &[u8]) -> Option<Received> {
    let mut m = Ber(Ber(b).expect(SEQUENCE)?);
    if m.int()? != V3 {
        return None;
    }
    let mut h = Ber(m.expect(SEQUENCE)?);
    let msg_id = i32::try_from(h.int()?).ok()?;
    h.int()?;
    let flags = *h.expect(OCTET_STRING)?.first()?;
    if h.int()? != USM {
        return None;
    }
    let mut s = Ber(Ber(m.expect(OCTET_STRING)?).expect(SEQUENCE)?);
    let engine_id = s.expect(OCTET_STRING)?.to_vec();
    let boots = u32::try_from(s.int()?).ok()?;
    let time = u32::try_from(s.int()?).ok()?;
    let user = s.expect(OCTET_STRING)?.to_vec();
    let auth = s.expect(OCTET_STRING)?;
    // Where it sits: the slices point into `b`.
    let auth_at = auth.as_ptr() as usize - b.as_ptr() as usize;
    let auth = auth.to_vec();
    let privacy = s.expect(OCTET_STRING)?.to_vec();
    let (tag, c) = m.next()?;
    let data = if flags & FLAG_PRIV != 0 {
        if tag != OCTET_STRING {
            return None;
        }
        c.to_vec()
    } else {
        tlv(tag, c)
    };
    Some(Received {
        msg_id,
        flags,
        usm: UsmParams {
            engine_id,
            boots,
            time,
            user,
            auth,
            privacy,
        },
        auth_at,
        data,
    })
}

/// Why a v3 message could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// Signed with another key, or not signed when it should be.
    WrongDigest,
    /// Not decrypted into a PDU.
    Decryption,
    Malformed,
}

impl Received {
    /// Checks the signature and decrypts with `keys`: the PDU.
    pub fn open(&self, raw: &[u8], keys: &Keys) -> Result<Pdu, OpenError> {
        if let Some((proto, key)) = &keys.auth {
            if self.flags & FLAG_AUTH == 0 || self.usm.auth.len() != proto.mac_len() {
                return Err(OpenError::WrongDigest);
            }
            let mut zeroed = raw.to_vec();
            let end = self.auth_at + self.usm.auth.len();
            zeroed
                .get_mut(self.auth_at..end)
                .ok_or(OpenError::Malformed)?
                .fill(0);
            if !usm::verify(*proto, key, &zeroed, &self.usm.auth) {
                return Err(OpenError::WrongDigest);
            }
        }
        let plain = if self.flags & FLAG_PRIV != 0 {
            let Some((_, key)) = &keys.privacy else {
                return Err(OpenError::Decryption);
            };
            let salt: [u8; 8] = self
                .usm
                .privacy
                .as_slice()
                .try_into()
                .map_err(|_| OpenError::Decryption)?;
            let mut d = self.data.clone();
            usm::aes_cfb(key, self.usm.boots, self.usm.time, &salt, &mut d, false);
            d
        } else {
            self.data.clone()
        };
        parse_scoped(&plain).ok_or(if self.flags & FLAG_PRIV != 0 {
            OpenError::Decryption
        } else {
            OpenError::Malformed
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdu() -> Pdu {
        Pdu {
            tag: GET_RESPONSE,
            request_id: 77,
            a: 0,
            b: 0,
            binds: vec![
                (
                    vec![1, 3, 6, 1, 2, 1, 1, 5, 0],
                    Value::Bytes(b"sw".to_vec()),
                ),
                (vec![1, 3, 6, 1, 2, 1, 1, 3, 0], Value::Ticks(123_456)),
                (
                    vec![1, 3, 6, 1, 2, 1, 4, 20, 1, 1],
                    Value::Ip([10, 0, 0, 1]),
                ),
                (
                    vec![1, 3, 6, 1, 2, 1, 2, 2, 1, 10, 1],
                    Value::Counter(4_000_000_000),
                ),
                (vec![1, 3, 6, 1, 2, 1, 1, 9], Value::End),
            ],
        }
    }

    #[test]
    fn v2c_round_trip() {
        let m = v2c(b"public", &pdu());
        assert_eq!(version(&m), Some(V2C));
        assert_eq!(parse_v2c(&m), Some((b"public".to_vec(), pdu())));
    }

    #[test]
    fn v3_signed_and_encrypted_round_trip() {
        let engine = b"\x80\x00\x1f\x88\x04engine".to_vec();
        let keys = Keys {
            auth: Some((
                AuthProto::Sha256,
                usm::localize(AuthProto::Sha256, b"authpass1", &engine),
            )),
            privacy: Some((
                PrivProto::Aes128,
                usm::localize(AuthProto::Sha256, b"privpass1", &engine),
            )),
        };
        let p = UsmParams {
            engine_id: engine.clone(),
            boots: 2,
            time: 500,
            user: b"opnterm".to_vec(),
            ..Default::default()
        };
        let m = v3(9, true, &p, &keys, scoped(&engine, &pdu()), [9; 8]);
        let r = parse_v3(&m).unwrap();
        assert_eq!(r.msg_id, 9);
        assert_eq!(r.flags, FLAG_AUTH | FLAG_PRIV | FLAG_REPORTABLE);
        assert_eq!(r.usm.user, b"opnterm");
        assert_eq!(r.open(&m, &keys).unwrap(), pdu());

        // Another authentication key: refused.
        let mut wrong = keys.clone();
        wrong.auth = Some((
            AuthProto::Sha256,
            usm::localize(AuthProto::Sha256, b"other123", &engine),
        ));
        assert_eq!(r.open(&m, &wrong), Err(OpenError::WrongDigest));
        // One flipped byte anywhere: refused.
        let mut bad = m.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        let rb = parse_v3(&bad).unwrap();
        assert_eq!(rb.open(&bad, &keys), Err(OpenError::WrongDigest));
    }

    #[test]
    fn v3_without_keys_is_plain() {
        let p = UsmParams::default();
        let m = v3(1, true, &p, &Keys::default(), scoped(&[], &pdu()), [0; 8]);
        let r = parse_v3(&m).unwrap();
        assert_eq!(r.flags, FLAG_REPORTABLE);
        assert_eq!(r.open(&m, &Keys::default()).unwrap(), pdu());
    }
}
