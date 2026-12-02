// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! SSH support for OpnTerm.
//!
//! Without the default `native` feature only the parts that need no
//! sockets, files or tokio runtime build: signing in ([`auth`]), algorithm
//! policy, host key checks and key inspection, plus SFTP over a channel with
//! the `sftp` feature. The web client uses those
//! over its own WebSocket transport.

#[cfg(feature = "native")]
pub mod agent;
pub mod auth;
#[cfg(feature = "native")]
pub mod client;
#[cfg(feature = "native")]
pub mod forward;
pub mod keys;
pub mod known_hosts;
pub mod policy;
#[cfg(feature = "sftp")]
pub mod sftp;
#[cfg(feature = "native")]
pub mod socks;
