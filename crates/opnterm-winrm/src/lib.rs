// SPDX-License-Identifier: GPL-3.0-or-later
//! PowerShell sessions on Windows hosts, over WinRM (PowerShell remoting).
#![forbid(unsafe_code)]

mod cert;
#[doc(hidden)]
pub mod client;
pub mod console;
mod error;
mod keys;
pub mod tunnel;

pub use cert::{CERT_ALGORITHM, certificate};
pub use client::WinRmOptions;
pub use error::WinRmError;

use std::future::Future;
use std::pin::Pin;

use tokio::io::{AsyncRead, AsyncWrite};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A connection to the host, however it was made.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// Makes one connection to the host; called once for each one WinRM needs.
///
/// A connection nobody answered should fail with `ConnectionRefused`,
/// `TimedOut`, `HostUnreachable` or `NetworkUnreachable`: those give
/// [`WinRmError::NoAnswer`]. Any other error is shown with its own text.
pub trait Dial: Send + Sync {
    fn dial(&self) -> BoxFuture<'static, std::io::Result<Box<dyn Io>>>;
}
