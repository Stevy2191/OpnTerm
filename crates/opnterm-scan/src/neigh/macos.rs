// SPDX-License-Identifier: GPL-3.0-or-later
//! macOS: the IPv4 neighbour table from the routing sysctl, as `arp -an`
//! reads it (no admin rights needed), falling back to running `arp -an`. The parsing is in the parent module; this is only the
//! system calls.
#![allow(unsafe_code)]

use std::ffi::CStr;
use std::io;

use super::{Neighbour, parse_arp_an, parse_route_dump, run};

// The parser's layout constants match the system's.
const _: () = assert!(std::mem::size_of::<libc::rt_msghdr>() == super::RT_MSGHDR_LEN);
const _: () = assert!(libc::RTM_VERSION as u8 == super::RTM_VERSION);
const _: () = assert!(
    std::mem::offset_of!(libc::rt_msghdr, rtm_rmx)
        + std::mem::offset_of!(libc::rt_metrics, rmx_expire)
        == super::RTM_EXPIRE_OFFSET
);
const _: () = assert!(libc::AF_INET as u8 == super::AF_INET);
const _: () = assert!(libc::AF_INET6 as u8 == super::AF_INET6);
const _: () = assert!(libc::AF_LINK as u8 == super::AF_LINK);

pub(super) fn read_table() -> Vec<Neighbour> {
    match route_dump(libc::AF_INET) {
        Ok(buf) => parse_route_dump(&buf, interface_name),
        Err(_) => run(&["/usr/sbin/arp"], &["-an"])
            .map(|t| parse_arp_an(&t))
            .unwrap_or_default(),
    }
}

/// The routing table's link-layer entries for `family`
/// (`CTL_NET, PF_ROUTE, 0, family, NET_RT_FLAGS, RTF_LLINFO`).
fn route_dump(family: libc::c_int) -> io::Result<Vec<u8>> {
    let mut mib = [
        libc::CTL_NET,
        libc::PF_ROUTE,
        0,
        family,
        libc::NET_RT_FLAGS,
        libc::RTF_LLINFO,
    ];
    // The table can grow between asking for its size and reading it.
    for _ in 0..4 {
        let mut len: libc::size_t = 0;
        // SAFETY: `mib` holds `mib.len()` ints; a null output buffer asks
        // only for the size, written to `len`.
        let r = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        len += len / 4;
        let mut buf = vec![0u8; len];
        // SAFETY: `buf` is valid for `len` bytes; the kernel writes at most
        // `len` bytes and stores the number written in `len`.
        let r = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if r == 0 {
            buf.truncate(len);
            return Ok(buf);
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::ENOMEM) {
            return Err(e);
        }
    }
    Err(io::Error::other("the neighbour table kept growing"))
}

/// The name of interface `index` (`en0`).
fn interface_name(index: u16) -> Option<String> {
    let mut buf = [0 as libc::c_char; libc::IF_NAMESIZE];
    // SAFETY: `buf` has the IF_NAMESIZE bytes if_indextoname needs; on
    // success it holds a NUL-terminated name.
    let p = unsafe { libc::if_indextoname(libc::c_uint::from(index), buf.as_mut_ptr()) };
    if p.is_null() {
        return None;
    }
    // SAFETY: if_indextoname succeeded, so `buf` is NUL-terminated.
    let name = unsafe { CStr::from_ptr(buf.as_ptr()) };
    name.to_str().ok().map(str::to_string)
}
