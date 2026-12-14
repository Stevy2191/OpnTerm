// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! SSH support for OpnTerm.
//!
//! Without the `client` feature (on by default through `native`, which
//! also picks the crypto backend) only the parts that need no
//! sockets, files or tokio runtime build: signing in ([`auth`]), algorithm
//! policy, host key checks and key inspection, plus SFTP over a channel with
//! the `sftp` feature. The web client uses those
//! over its own WebSocket transport.

#[cfg(feature = "client")]
pub mod agent;
pub mod auth;
#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "client")]
pub mod forward;
pub mod keys;
pub mod known_hosts;
pub mod options;
pub mod policy;
#[cfg(feature = "sftp")]
pub mod sftp;
#[cfg(feature = "client")]
pub mod socks;
