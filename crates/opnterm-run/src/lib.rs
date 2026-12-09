// SPDX-License-Identifier: GPL-3.0-or-later
//! Running scripts from the library (#19), without I/O, for the desktop,
//! the web page and the phone alike: [`host`] plans a host script (copied
//! over SFTP and run with its interpreter), [`device`] runs a Rhai script
//! against a terminal session. The run itself and its history are
//! `opnterm_core::run_history`.
#![forbid(unsafe_code)]

pub mod device;
pub mod host;

pub use opnterm_core::run_history;
