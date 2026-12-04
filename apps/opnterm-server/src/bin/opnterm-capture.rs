// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]
//! `opnterm-capture`: listens for ARP and DHCP on the machine's networks
//! and prints one JSON line per device heard (`opnterm_server::capture`),
//! for the server's passive discovery. Started by the server only with
//! `OPNTERM_DISCOVERY_CAPTURE=true` and host networking.
//!
//! It opens one raw `AF_PACKET` socket, which needs `NET_RAW`: the image
//! gives that file capability to this program alone, and the container
//! has it only when the installer's capture question was answered yes.
//! Frames are read without promiscuous mode, so only what reaches this
//! machine (broadcasts such as ARP and DHCP requests) is seen. The same
//! device and message is printed at most once a minute. It stops when the
//! server stops reading.

use opnterm_server::capture::{Line, parse_frame};
use std::collections::HashMap;
use std::io::Write;
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_secs(60);
/// Sightings remembered for [`QUIET`]; the oldest are dropped past this.
const MAX_REMEMBERED: usize = 4096;

fn print(line: &Line) -> bool {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, line).is_ok()
        && out.write_all(b"\n").is_ok()
        && out.flush().is_ok()
}

#[cfg(target_os = "linux")]
fn main() {
    use nix::sys::socket::{
        AddressFamily, MsgFlags, SockFlag, SockProtocol, SockType, recv, socket,
    };
    use std::os::fd::AsRawFd;
    let fd = match socket(
        AddressFamily::Packet,
        SockType::Raw,
        SockFlag::SOCK_CLOEXEC,
        SockProtocol::EthAll,
    ) {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("opnterm-capture: cannot open the capture socket ({e}): it needs NET_RAW");
            std::process::exit(2);
        }
    };
    if !print(&Line::Ready) {
        return;
    }
    let mut seen: HashMap<String, Instant> = HashMap::new();
    let mut buf = vec![0u8; 65536];
    loop {
        let n = match recv(fd.as_raw_fd(), &mut buf, MsgFlags::empty()) {
            Ok(n) => n,
            Err(nix::errno::Errno::EINTR) => continue,
            Err(e) => {
                eprintln!("opnterm-capture: {e}");
                std::process::exit(1);
            }
        };
        let Some(line) = parse_frame(&buf[..n]) else {
            continue;
        };
        let key = serde_json::to_string(&line).unwrap_or_default();
        let now = Instant::now();
        if seen
            .get(&key)
            .is_some_and(|t| now.duration_since(*t) < QUIET)
        {
            continue;
        }
        if seen.len() >= MAX_REMEMBERED {
            seen.retain(|_, t| now.duration_since(*t) < QUIET);
            if seen.len() >= MAX_REMEMBERED {
                seen.clear();
            }
        }
        seen.insert(key, now);
        if !print(&line) {
            return;
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("opnterm-capture: passive capture runs on Linux only");
    std::process::exit(2);
}
