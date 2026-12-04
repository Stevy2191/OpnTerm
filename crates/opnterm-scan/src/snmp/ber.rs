// SPDX-License-Identifier: GPL-3.0-or-later
//! The BER that SNMP needs: the encoder writes only what OpnTerm sends;
//! the decoder accepts only definite lengths of at most two bytes and
//! single-byte tags, and checks every length against what is left.

pub const INTEGER: u8 = 0x02;
pub const OCTET_STRING: u8 = 0x04;
pub const NULL: u8 = 0x05;
pub const OID: u8 = 0x06;
pub const SEQUENCE: u8 = 0x30;
pub const IP_ADDRESS: u8 = 0x40;
pub const COUNTER32: u8 = 0x41;
pub const GAUGE32: u8 = 0x42;
pub const TIME_TICKS: u8 = 0x43;
pub const COUNTER64: u8 = 0x46;
pub const NO_SUCH_OBJECT: u8 = 0x80;
pub const NO_SUCH_INSTANCE: u8 = 0x81;
pub const END_OF_MIB_VIEW: u8 = 0x82;
pub const GET_REQUEST: u8 = 0xa0;
pub const GET_NEXT_REQUEST: u8 = 0xa1;
pub const GET_RESPONSE: u8 = 0xa2;
pub const GET_BULK_REQUEST: u8 = 0xa5;
pub const REPORT: u8 = 0xa8;

/// The length of a TLV header for `n` content bytes.
pub fn header_len(n: usize) -> usize {
    if n < 0x80 {
        2
    } else if n <= 0xff {
        3
    } else {
        4
    }
}

pub fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 4);
    out.push(tag);
    let n = content.len();
    if n < 0x80 {
        out.push(n as u8);
    } else if n <= 0xff {
        out.extend_from_slice(&[0x81, n as u8]);
    } else {
        // Messages stay below 64 KiB (UDP).
        let n = n.min(0xffff) as u16;
        out.push(0x82);
        out.extend_from_slice(&n.to_be_bytes());
    }
    out.extend_from_slice(content);
    out
}

pub fn int(v: i64) -> Vec<u8> {
    let b = v.to_be_bytes();
    // The shortest two's complement form.
    let mut i = 0;
    while i < 7 && ((b[i] == 0 && b[i + 1] & 0x80 == 0) || (b[i] == 0xff && b[i + 1] & 0x80 != 0)) {
        i += 1;
    }
    tlv(INTEGER, &b[i..])
}

/// An unsigned value (Counter32, Gauge32, TimeTicks, Counter64) under `tag`.
pub fn unsigned(tag: u8, v: u64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let mut i = 0;
    while i < 7 && b[i] == 0 && b[i + 1] & 0x80 == 0 {
        i += 1;
    }
    let mut c = Vec::with_capacity(9);
    if b[i] & 0x80 != 0 {
        c.push(0);
    }
    c.extend_from_slice(&b[i..]);
    tlv(tag, &c)
}

pub fn oid(arcs: &[u32]) -> Vec<u8> {
    let mut c = Vec::new();
    // BER has no one-arc OID: `1` goes as `1.0`, which comes before
    // everything under it.
    if let [a] = arcs {
        c.push((a.min(&2) * 40) as u8);
    }
    if let [a, b, rest @ ..] = arcs {
        c.push((a * 40 + b) as u8);
        for &x in rest {
            let mut tmp = [0u8; 5];
            let mut n = 0;
            let mut v = x;
            loop {
                tmp[n] = (v & 0x7f) as u8;
                n += 1;
                v >>= 7;
                if v == 0 {
                    break;
                }
            }
            for k in (0..n).rev() {
                c.push(tmp[k] | if k > 0 { 0x80 } else { 0 });
            }
        }
    }
    tlv(OID, &c)
}

/// Reads BER elements from a slice.
pub struct Ber<'a>(pub &'a [u8]);

impl<'a> Ber<'a> {
    /// The next element's tag and content. (Not an iterator: `None` is
    /// the end or a malformed element alike.)
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<(u8, &'a [u8])> {
        let (&tag, rest) = self.0.split_first()?;
        if tag & 0x1f == 0x1f {
            return None;
        }
        let (&l0, rest) = rest.split_first()?;
        let (len, rest) = if l0 < 0x80 {
            (l0 as usize, rest)
        } else {
            let n = (l0 & 0x7f) as usize;
            if n == 0 || n > 2 {
                return None;
            }
            let lb = rest.get(..n)?;
            let len = lb.iter().fold(0usize, |a, &x| (a << 8) | x as usize);
            (len, &rest[n..])
        };
        let content = rest.get(..len)?;
        self.0 = &rest[len..];
        Some((tag, content))
    }

    pub fn expect(&mut self, tag: u8) -> Option<&'a [u8]> {
        match self.next()? {
            (t, c) if t == tag => Some(c),
            _ => None,
        }
    }

    pub fn int(&mut self) -> Option<i64> {
        decode_int(self.expect(INTEGER)?)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A signed INTEGER's content.
pub fn decode_int(c: &[u8]) -> Option<i64> {
    if c.is_empty() || c.len() > 8 {
        return None;
    }
    let first = if c[0] & 0x80 != 0 { -1i64 } else { 0 };
    Some(c.iter().fold(first, |a, &x| (a << 8) | x as i64))
}

/// An unsigned value's content (at most 64 bits, a leading zero allowed).
pub fn decode_unsigned(c: &[u8]) -> Option<u64> {
    let c = match c {
        [0, rest @ ..] if c.len() == 9 => rest,
        _ => c,
    };
    if c.is_empty() || c.len() > 8 {
        return None;
    }
    Some(c.iter().fold(0u64, |a, &x| (a << 8) | x as u64))
}

/// An OID's arcs; `None` when malformed or longer than 128 arcs.
pub fn decode_oid(c: &[u8]) -> Option<Vec<u32>> {
    let (&first, rest) = c.split_first()?;
    let mut arcs = vec![u32::from(first / 40).min(2), 0];
    arcs[1] = u32::from(first) - arcs[0] * 40;
    let mut v: u32 = 0;
    let mut bytes = 0;
    for &b in rest {
        if bytes == 0 && b == 0x80 {
            return None;
        }
        v = v.checked_mul(128)?.checked_add(u32::from(b & 0x7f))?;
        bytes += 1;
        if bytes > 5 {
            return None;
        }
        if b & 0x80 == 0 {
            if arcs.len() >= 128 {
                return None;
            }
            arcs.push(v);
            v = 0;
            bytes = 0;
        }
    }
    (bytes == 0).then_some(arcs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_and_oids_round_trip() {
        for v in [
            0i64,
            1,
            127,
            128,
            255,
            256,
            -1,
            -128,
            -129,
            i32::MAX as i64,
            i64::MIN,
        ] {
            let e = int(v);
            assert_eq!(Ber(&e).int(), Some(v), "{v}");
        }
        for v in [0u64, 127, 128, 255, 0xffff_ffff, u64::MAX] {
            let e = unsigned(COUNTER64, v);
            assert_eq!(
                decode_unsigned(Ber(&e).expect(COUNTER64).unwrap()),
                Some(v),
                "{v}"
            );
        }
        let o = [1, 3, 6, 1, 4, 1, 9, 9, 23, 1, 2, 1, 1, 6, 10101, 2];
        assert_eq!(decode_oid(Ber(&oid(&o)).expect(OID).unwrap()).unwrap(), o);
        let big = tlv(OCTET_STRING, &[7u8; 300]);
        assert_eq!(header_len(300), 4);
        assert_eq!(Ber(&big).expect(OCTET_STRING).unwrap().len(), 300);
    }
}
