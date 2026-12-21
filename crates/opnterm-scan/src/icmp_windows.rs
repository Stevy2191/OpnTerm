// SPDX-License-Identifier: GPL-3.0-or-later
//! Ping on Windows, which has no unprivileged ICMP datagram socket: the
//! system's own echo function (`IcmpSendEcho2`, what `ping.exe` uses) needs
//! no administrator rights.
//!
//! One handle serves a whole sweep. Each echo is a blocking call on the
//! blocking pool, at most [`IN_FLIGHT`] at once (the pool allows 512
//! threads). A stopped sweep does not wait: echoes not yet started are
//! dropped, and one already inside the system call finishes on its own
//! thread (normally within the timeout, but Windows may take longer while
//! it resolves the address of an absent neighbour).
//!
//! Expected time: a sweep of silent addresses takes about
//! `ceil(n / 256)` timeouts, so with the default 1.5 s wait roughly 1.5 s
//! for a /24 and 6 s for 1,024 addresses, plus the spacing between echoes.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::net::Ipv4Addr;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    ICMP_ECHO_REPLY, IP_BUF_TOO_SMALL, IP_GENERAL_FAILURE, IP_STATUS_BASE, IP_SUCCESS,
    IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho2,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use crate::icmp::Reply;

/// The most echoes waiting for an answer at once.
const IN_FLIGHT: usize = 256;

/// The bytes sent with each echo.
const PAYLOAD: &[u8; 8] = b"opnterm!";

/// An open ICMP handle, closed when the last user lets go of it.
struct Icmp(HANDLE);

// SAFETY: an ICMP handle from `IcmpCreateFile` is only an identifier for the
// system, so moving it between threads is fine. Microsoft does not state
// that `IcmpSendEcho2` may be called on one handle from several threads at
// once; it is common practice (the system's own tools and many libraries do
// it) and each call here is synchronous with its own buffers, but this is
// an assumption, not a documented guarantee.
unsafe impl Send for Icmp {}
// SAFETY: as above.
unsafe impl Sync for Icmp {}

impl Icmp {
    fn open() -> io::Result<Icmp> {
        // SAFETY: takes no arguments; the result is checked below.
        let h = unsafe { IcmpCreateFile() };
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Icmp(h))
        }
    }

    /// One echo, waiting up to `timeout`. A reply counts only when it is a
    /// success from the address asked. `Ok(None)` is no reply (a timeout or
    /// an unreachable host); any other failure is an error.
    fn echo(&self, addr: Ipv4Addr, timeout: Duration) -> io::Result<Option<Reply>> {
        // Room for the reply, the echoed data, an ICMP error message and,
        // as `IcmpSendEcho2`'s documentation requires, an `IO_STATUS_BLOCK`;
        // too small a buffer makes the call fail with `IP_BUF_TOO_SMALL`.
        // Aligned for the reply structure.
        let bytes = size_of::<ICMP_ECHO_REPLY>() + PAYLOAD.len() + 8 + size_of::<IO_STATUS_BLOCK>();
        let mut buf = vec![0u64; bytes.div_ceil(8)];
        let ms = u32::try_from(timeout.as_millis())
            .unwrap_or(u32::MAX)
            .max(1);
        // The octets in memory order are the network-order address.
        let dest = u32::from_ne_bytes(addr.octets());
        // SAFETY: `self.0` is a live handle (closed only in `drop`); no
        // event or APC is given, so the call is synchronous and returns
        // before `buf` and `PAYLOAD` go away; `buf` is at least `bytes`
        // long, the size passed; the request data is `PAYLOAD.len()` long.
        let n = unsafe {
            IcmpSendEcho2(
                self.0,
                null_mut(),
                None,
                null::<c_void>(),
                dest,
                PAYLOAD.as_ptr().cast(),
                PAYLOAD.len() as u16,
                null(),
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                ms,
            )
        };
        if n == 0 {
            let err = io::Error::last_os_error();
            // The IP status codes (timed out, host unreachable, ...) all
            // come back as errors from `GetLastError`; those mean no reply.
            return match err.raw_os_error().map(|c| c as u32) {
                Some(c)
                    if c >= IP_STATUS_BASE && c != IP_BUF_TOO_SMALL && c != IP_GENERAL_FAILURE =>
                {
                    Ok(None)
                }
                _ => Err(err),
            };
        }
        // SAFETY: the call reported at least one reply, so the start of
        // `buf` holds an `ICMP_ECHO_REPLY`, and `buf` is large enough for
        // one (`bytes`); the read is unaligned-safe.
        let r = unsafe { buf.as_ptr().cast::<ICMP_ECHO_REPLY>().read_unaligned() };
        Ok(
            (r.Status == IP_SUCCESS && r.Address == dest).then(|| Reply {
                rtt: Duration::from_millis(u64::from(r.RoundTripTime)),
                ttl: Some(r.Options.Ttl).filter(|t| *t > 0),
            }),
        )
    }
}

impl Drop for Icmp {
    fn drop(&mut self) {
        // SAFETY: the handle is live and nothing uses it any more.
        unsafe { IcmpCloseHandle(self.0) };
    }
}

/// Pings every address, adding those that reply to `replied` with their
/// first reply. Returns false when ping is not available here (the handle
/// could not be made).
pub async fn sweep(
    targets: Vec<Ipv4Addr>,
    interval: Duration,
    wait: Duration,
    replied: Arc<Mutex<HashMap<Ipv4Addr, Reply>>>,
) -> bool {
    let Ok(icmp) = Icmp::open() else {
        return false;
    };
    let icmp = Arc::new(icmp);
    let slots = Arc::new(Semaphore::new(IN_FLIGHT));
    // Dropping this function drops the set, which stops the tasks that have
    // not started; one already inside the system call finishes on its own,
    // and the handle is closed after the last of them.
    let mut echoes = JoinSet::new();
    for addr in targets {
        let Ok(slot) = slots.clone().acquire_owned().await else {
            break;
        };
        let (icmp, replied) = (icmp.clone(), replied.clone());
        echoes.spawn_blocking(move || {
            let _slot = slot;
            // A failure here is the same as no reply for a sweep.
            if let Ok(Some(reply)) = icmp.echo(addr, wait) {
                replied
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry(addr)
                    .or_insert(reply);
            }
        });
        tokio::time::sleep(interval).await;
    }
    while echoes.join_next().await.is_some() {}
    true
}

/// Pings `addr` once: the round-trip time, `Ok(None)` when no reply came
/// within `timeout`, or an error when ping is not available here.
pub async fn ping_once(
    addr: Ipv4Addr,
    _seq: u16,
    timeout: Duration,
) -> io::Result<Option<Duration>> {
    let icmp = Icmp::open()?;
    let reply = tokio::task::spawn_blocking(move || icmp.echo(addr, timeout))
        .await
        .map_err(io::Error::other)??;
    Ok(reply.map(|r| r.rtt))
}
