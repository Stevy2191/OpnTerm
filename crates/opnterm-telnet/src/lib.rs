// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Telnet support for OpnTerm.
//!
//! [`Negotiator`] (option negotiation, no I/O) always builds; the sessions
//! over tokio need the default `native` feature. The web client drives the
//! negotiator over its own WebSocket transport.

mod negotiate;
#[cfg(feature = "native")]
mod session;

pub use negotiate::Negotiator;
#[cfg(feature = "native")]
pub use session::{connect_tcp, start};

/// The terminal type sent to the server.
pub const TERM_TYPE: &str = "xterm-256color";
