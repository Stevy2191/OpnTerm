// SPDX-License-Identifier: GPL-3.0-or-later
//! The Windows questions: what a computer on port 445 says about itself
//! before any login. Two short connections:
//!
//! 1. SMB2 NEGOTIATE, then SESSION_SETUP with a bare NTLMSSP *negotiate*
//!    message (type 1). The server answers with its *challenge* (type 2),
//!    which carries its computer name, domain, Windows version and clock.
//!    Nothing more is sent: no login, no type 3 message.
//! 2. SMB1 NEGOTIATE offering only `NT LM 0.12`, to learn whether the
//!    old protocol is still switched on.
//!
//! Formats: Microsoft's MS-SMB2 and MS-NLMP. Every reply is untrusted: at
//! most [`MAX_REPLY`] bytes and [`CONNECTION_TIME`] a connection, the
//! parsers never read past what they were given, and nothing is logged.

use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::names::{MAX_NAME_CHARS, clean_text};

/// The most bytes read from one reply.
pub const MAX_REPLY: usize = 64 * 1024;
/// How long one connection may take, connecting included.
pub const CONNECTION_TIME: Duration = Duration::from_secs(2);

/// What a server's challenge and its SMB1 answer say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmbInfo {
    /// The computer name (AV pair 1).
    pub computer: Option<String>,
    /// The domain or workgroup (AV pair 2); `None` when it equals
    /// `computer` in any case.
    pub domain: Option<String>,
    /// Windows version: major, minor, build.
    pub version: Option<(u8, u8, u16)>,
    /// Its clock (AV pair 7) minus ours when the reply arrived, in ms.
    pub clock_skew_ms: Option<i64>,
    /// Whether SMB1 is switched on; `None`: could not tell.
    pub smb1: Option<bool>,
}

const SIGNATURE: &[u8; 8] = b"NTLMSSP\0";
/// `NTLMSSP_NEGOTIATE_VERSION`: the challenge carries a version.
const FLAG_VERSION: u32 = 0x0200_0000;
/// Seconds between 1601-01-01 and 1970-01-01, in milliseconds.
const FILETIME_EPOCH_MS: i64 = 11_644_473_600_000;
/// Attribute-value pairs read from one challenge, at most.
const MAX_AV_PAIRS: usize = 64;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn utf16(b: &[u8]) -> Option<String> {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    clean_text(&String::from_utf16_lossy(&units), MAX_NAME_CHARS)
}

/// Reads the NTLMSSP challenge (type 2) out of a server's reply: the SMB2
/// message, with or without its 4-byte length header. `now_ms` is our
/// clock, in Unix milliseconds, for the clock difference. `None` when no
/// challenge is in it; a challenge cut short gives what came before the cut.
pub fn parse_challenge(packet: &[u8], now_ms: i64) -> Option<SmbInfo> {
    let start = packet.windows(8).position(|w| w == SIGNATURE)?;
    let m = &packet[start..];
    if u32_at(m, 8)? != 2 {
        return None;
    }
    let flags = u32_at(m, 20)?;
    let off = u32_at(m, 44)? as usize;
    let mut info = SmbInfo::default();
    // The version sits in bytes 48-55, so the target information must start
    // after it: a server whose list starts earlier has no version there.
    if flags & FLAG_VERSION != 0
        && off >= 56
        && let Some(v) = m.get(48..52)
    {
        let build = u16_at(m, 50)?;
        info.version = Some((v[0], v[1], build));
    }
    // Target information: a list of (id, length, value).
    let len = usize::from(u16_at(m, 40)?);
    let list = m.get(off..).unwrap_or_default();
    let list = &list[..len.min(list.len())];
    let (mut computer, mut domain) = (None, None);
    let mut at = 0;
    for _ in 0..MAX_AV_PAIRS {
        let (Some(id), Some(l)) = (u16_at(list, at), u16_at(list, at + 2)) else {
            break;
        };
        let Some(value) = list.get(at + 4..at + 4 + usize::from(l)) else {
            break;
        };
        match id {
            0 => break,
            1 => computer = utf16(value),
            2 => domain = utf16(value),
            7 if value.len() == 8 => {
                let ft = u64::from_le_bytes(value.try_into().ok()?);
                let unix = i64::try_from(ft / 10_000).ok()? - FILETIME_EPOCH_MS;
                info.clock_skew_ms = unix.checked_sub(now_ms);
            }
            _ => {}
        }
        at += 4 + usize::from(l);
    }
    info.domain = match (&computer, domain) {
        (Some(c), Some(d)) if c.eq_ignore_ascii_case(&d) => None,
        (_, d) => d,
    };
    info.computer = computer;
    (info != SmbInfo::default()).then_some(info)
}

/// Whether an SMB1 NEGOTIATE reply accepts the dialect: `Some(true)` for
/// an SMB1 reply that picked one, `Some(false)` for one that picked none
/// (`0xFFFF`) or for an SMB2 reply (the server speaks only that),
/// `None` for anything else.
pub fn parse_smb1_reply(packet: &[u8]) -> Option<bool> {
    let m = match packet.get(4..8) {
        Some(b"\xFFSMB" | b"\xFESMB") if packet[0] == 0 => &packet[4..],
        _ => packet,
    };
    match m.get(..4)? {
        b"\xFESMB" => Some(false),
        b"\xFFSMB" => {
            // Header is 32 bytes, then the word count, then the index.
            let index = u16_at(m, 33)?;
            Some(index != 0xFFFF)
        }
        _ => None,
    }
}

fn netbios(message: Vec<u8>) -> Vec<u8> {
    let mut out = vec![0];
    out.extend_from_slice(&(message.len() as u32).to_be_bytes()[1..]);
    out.extend(message);
    out
}

fn smb2_header(command: u16, message_id: u64) -> Vec<u8> {
    let mut h = Vec::with_capacity(64);
    h.extend_from_slice(b"\xFESMB");
    h.extend_from_slice(&64u16.to_le_bytes()); // structure size
    h.extend_from_slice(&0u16.to_le_bytes()); // credit charge
    h.extend_from_slice(&0u32.to_le_bytes()); // status
    h.extend_from_slice(&command.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes()); // credits asked
    h.extend_from_slice(&0u32.to_le_bytes()); // flags
    h.extend_from_slice(&0u32.to_le_bytes()); // next command
    h.extend_from_slice(&message_id.to_le_bytes());
    h.extend_from_slice(&[0; 4]); // reserved
    h.extend_from_slice(&[0; 4]); // tree
    h.extend_from_slice(&[0; 8]); // session
    h.extend_from_slice(&[0; 16]); // signature
    h
}

fn negotiate2() -> Vec<u8> {
    let dialects = [0x0202u16, 0x0210, 0x0300, 0x0302];
    let mut m = smb2_header(0, 0);
    m.extend_from_slice(&36u16.to_le_bytes());
    m.extend_from_slice(&(dialects.len() as u16).to_le_bytes());
    m.extend_from_slice(&1u16.to_le_bytes()); // signing enabled
    m.extend_from_slice(&0u16.to_le_bytes());
    m.extend_from_slice(&0u32.to_le_bytes()); // capabilities
    m.extend_from_slice(&[0x4F; 16]); // client GUID
    m.extend_from_slice(&[0; 8]); // client start time
    for d in dialects {
        m.extend_from_slice(&d.to_le_bytes());
    }
    netbios(m)
}

/// NTLMSSP NEGOTIATE (type 1): flags only, no names.
fn ntlm_negotiate() -> Vec<u8> {
    // Unicode, request target, NTLM, always sign, extended session
    // security, target info, version, 128-bit, 56-bit.
    let flags: u32 = 0x1
        | 0x4
        | 0x200
        | 0x8000
        | 0x8_0000
        | 0x80_0000
        | FLAG_VERSION
        | 0x2000_0000
        | 0x8000_0000;
    let mut m = SIGNATURE.to_vec();
    m.extend_from_slice(&1u32.to_le_bytes());
    m.extend_from_slice(&flags.to_le_bytes());
    m.extend_from_slice(&[0, 0, 0, 0, 40, 0, 0, 0]); // domain: empty
    m.extend_from_slice(&[0, 0, 0, 0, 40, 0, 0, 0]); // workstation: empty
    m.extend_from_slice(&[10, 0, 0x61, 0x58, 0, 0, 0, 15]); // version
    m
}

fn session_setup2() -> Vec<u8> {
    let token = ntlm_negotiate();
    let mut m = smb2_header(1, 1);
    m.extend_from_slice(&25u16.to_le_bytes());
    m.push(0); // flags
    m.push(1); // signing enabled
    m.extend_from_slice(&0u32.to_le_bytes()); // capabilities
    m.extend_from_slice(&0u32.to_le_bytes()); // channel
    m.extend_from_slice(&88u16.to_le_bytes()); // buffer offset: 64 + 24
    m.extend_from_slice(&(token.len() as u16).to_le_bytes());
    m.extend_from_slice(&[0; 8]); // previous session
    m.extend(token);
    netbios(m)
}

fn negotiate1() -> Vec<u8> {
    let mut m = Vec::new();
    m.extend_from_slice(b"\xFFSMB");
    m.push(0x72); // NEGOTIATE
    m.extend_from_slice(&[0; 4]); // status
    m.push(0x18); // flags
    m.extend_from_slice(&0xC853u16.to_le_bytes()); // flags2
    m.extend_from_slice(&[0; 2 + 8 + 2 + 2 + 2 + 2 + 2]); // pid hi .. mid
    m.push(0); // word count
    let dialect = b"\x02NT LM 0.12\0";
    m.extend_from_slice(&(dialect.len() as u16).to_le_bytes());
    m.extend_from_slice(dialect);
    netbios(m)
}

/// One reply: its 4-byte length header, then the message, at most
/// [`MAX_REPLY`] bytes of it. `None` when the connection ended first.
async fn read_reply(s: &mut TcpStream) -> Option<Vec<u8>> {
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await.ok()?;
    let len = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
    let mut body = vec![0u8; len.min(MAX_REPLY)];
    s.read_exact(&mut body).await.ok()?;
    let mut all = head.to_vec();
    all.extend(body);
    Some(all)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// What connection 1 got.
#[derive(Default)]
struct Smb2 {
    /// The server answered NEGOTIATE as SMB2.
    answered: bool,
    info: Option<SmbInfo>,
}

async fn challenge(addr: SocketAddr, state: &std::sync::Mutex<Smb2>) -> Option<()> {
    let mut s = TcpStream::connect(addr).await.ok()?;
    s.write_all(&negotiate2()).await.ok()?;
    let reply = read_reply(&mut s).await?;
    if reply.get(4..8) != Some(b"\xFESMB") {
        return None;
    }
    // Kept as it comes: the time limit may cut the rest short.
    state.lock().unwrap_or_else(|e| e.into_inner()).answered = true;
    s.write_all(&session_setup2()).await.ok()?;
    let reply = read_reply(&mut s).await?;
    let info = parse_challenge(&reply, now_ms());
    state.lock().unwrap_or_else(|e| e.into_inner()).info = info;
    Some(())
}

/// What connection 2 got.
enum Smb1 {
    /// An answer: whether the dialect was accepted, or `None` when it was
    /// not an SMB reply.
    Answer(Option<bool>),
    /// Closed or reset on the question.
    Closed,
}

async fn smb1(addr: SocketAddr) -> Option<Smb1> {
    let mut s = TcpStream::connect(addr).await.ok()?;
    s.write_all(&negotiate1()).await.ok()?;
    Some(match read_reply(&mut s).await {
        Some(reply) => Smb1::Answer(parse_smb1_reply(&reply)),
        None => Smb1::Closed,
    })
}

/// Asks the computer at `addr` (port 445) who it is. `None` when neither
/// question was answered.
///
/// SMB1 counts as off when the server answered the first question as SMB2
/// and then closed on the second, or said it takes no SMB1 dialect. A
/// server that answered neither as SMB says nothing about SMB1 (it may not
/// share files at all).
pub async fn ask(addr: SocketAddr) -> Option<SmbInfo> {
    let state = std::sync::Mutex::new(Smb2::default());
    let (_, second) = tokio::join!(
        async {
            let _ = tokio::time::timeout(CONNECTION_TIME, challenge(addr, &state)).await;
        },
        async {
            tokio::time::timeout(CONNECTION_TIME, smb1(addr))
                .await
                .ok()
                .flatten()
        },
    );
    let Smb2 { answered, info } =
        std::mem::take(&mut *state.lock().unwrap_or_else(|e| e.into_inner()));
    let smb1 = match second {
        Some(Smb1::Answer(a)) => a,
        Some(Smb1::Closed) if answered => Some(false),
        _ => None,
    };
    match (info, smb1) {
        (Some(mut info), smb1) => {
            info.smb1 = smb1;
            Some(info)
        }
        (None, Some(smb1)) => Some(SmbInfo {
            smb1: Some(smb1),
            ..SmbInfo::default()
        }),
        (None, None) => None,
    }
}
