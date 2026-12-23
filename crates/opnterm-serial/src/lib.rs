// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! Serial console sessions (USB console cables): the ports of this
//! computer, and a terminal session over one of them.

mod ports;
mod session;

pub use ports::{list, try_list};
pub use session::{OpenError, SerialSession, UNPLUGGED, open};
