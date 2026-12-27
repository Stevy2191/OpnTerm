// SPDX-License-Identifier: GPL-3.0-or-later
//! PowerShell sessions on Windows hosts, over WinRM (PowerShell remoting).
#![forbid(unsafe_code)]

mod cert;
mod client;
pub mod console;
mod error;
mod host;
mod keys;
#[doc(hidden)]
pub mod script;
#[doc(hidden)]
pub mod session;
pub mod tunnel;
mod watch;

pub use cert::{CERT_ALGORITHM, certificate};
pub use client::WinRmOptions;
pub use error::WinRmError;
pub use script::run_script;
pub use session::{open, test};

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
