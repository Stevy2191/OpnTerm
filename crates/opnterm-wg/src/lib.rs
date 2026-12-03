// SPDX-License-Identifier: GPL-3.0-or-later
//! WireGuard networks run inside the app: one UDP socket per network, the
//! WireGuard protocol from `gotatun`, and a user-space TCP/IP stack. No TUN
//! device, no system VPN and no admin rights.
//!
//! - [`config`]: `wg-quick` files in and out.
//! - [`keys`]: each device's own key.
//! - [`Tunnel`]: one running network (its task, UDP socket and WireGuard
//!   state), handing out [`WgStream`]s: TCP connections inside the network
//!   that SSH and Telnet use like sockets. Addresses outside the network's
//!   allowed addresses are refused before anything is sent.
//! - [`dns`]: host names looked up through the network's name servers.
//! - [`NetworkManager`]: the app's networks, started when a connection
//!   needs one and stopped when idle, with each one's [`NetworkStatus`].
//!
//! # Why `gotatun`
//!
//! Chosen on 2026-12-03 over Cloudflare's `boringtun`, of which it is
//! Mullvad's maintained fork:
//!
//! - Maintained: steady releases through 2026, a security policy and few
//!   open issues. `boringtun` saw almost no work from 2023 to 2025.
//! - Audited: an independent audit of the whole library (Assured, February
//!   2026) found two low-severity issues, both answered. `boringtun` has no
//!   published audit.
//! - Android and iOS are tested library targets, which the Android app
//!   needs.
//! - Licence: MPL-2.0 (code from before March 2026 is BSD-3-Clause), which
//!   is compatible with GPL-3.0-or-later and already allowed in `deny.toml`.
//!
//! Only its packet-level API (`noise::Tunn`: outgoing and incoming packets,
//! and the timers) is used. It is built without default features, so its
//! device and TUN code and `aws-lc-rs` are left out; `ring` does the
//! crypto. Its API still changes between 0.x releases, so the version is
//! pinned and all use of it stays in this crate.
//!
//! `cargo deny` ignores RUSTSEC-2026-0620 (`curve25519-dalek` 4.x, through
//! `x25519-dalek` 2): see the reason there. Remove the ignore once
//! `gotatun` moves to `x25519-dalek` 3.

pub mod config;
mod device;
pub mod dns;
pub mod keys;
mod manager;
mod stack;
mod stream;
mod udp;

pub use device::{
    CONNECT_TIMEOUT, HANDSHAKE_TIMEOUT, Status, Tunnel, TunnelConfig, TunnelStats, WgError,
};
pub use manager::{IDLE_STOP, NetworkManager, NetworkStatus};
pub use stack::TCP_BUFFER;
pub use stream::WgStream;
pub use udp::WgUdp;

/// Curve25519 keys, for making each device's own WireGuard key.
pub use gotatun::x25519;
