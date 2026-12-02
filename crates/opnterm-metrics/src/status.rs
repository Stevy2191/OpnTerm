// SPDX-License-Identifier: GPL-3.0-or-later
//! The up/down check: a plain TCP connection to the host's port, closed at
//! once. No login and nothing sent, so it works for every protocol.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use tokio::net::{TcpStream, lookup_host};
use tokio::task::JoinSet;

/// The default time a check may take, name resolution included.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// Why a host did not accept the connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckError {
    /// The host answered that nothing listens on the port.
    Refused,
    /// No answer within the timeout.
    TimedOut,
    /// The name did not resolve to any address.
    Resolve(String),
    /// Anything else (network unreachable, …).
    Other(String),
}

impl std::fmt::Display for CheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused => write!(f, "connection refused"),
            Self::TimedOut => write!(f, "timed out"),
            Self::Resolve(e) => write!(f, "name not found: {e}"),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for CheckError {}

fn classify(e: std::io::Error) -> CheckError {
    match e.kind() {
        ErrorKind::ConnectionRefused => CheckError::Refused,
        ErrorKind::TimedOut => CheckError::TimedOut,
        _ => CheckError::Other(e.to_string()),
    }
}

/// How long an address gets before the next one is tried alongside it
/// (happy eyeballs, RFC 8305): a blackholed first address, such as a stale
/// IPv6 record, then cannot use up the whole check.
pub const NEXT_ADDRESS_DELAY: Duration = Duration::from_millis(250);

/// Opens a TCP connection to `addr:port` and closes it, returning how long
/// the connection took. `addr` is a name, an IPv4 address or an IPv6
/// address (with or without brackets). A name's addresses are raced as in
/// [`tcp_check_addrs`]; `timeout` bounds the whole check, resolution
/// included.
pub async fn tcp_check(addr: &str, port: u16, timeout: Duration) -> Result<Duration, CheckError> {
    let host = addr
        .strip_prefix('[')
        .and_then(|a| a.strip_suffix(']'))
        .unwrap_or(addr)
        .to_string();
    within(timeout, async move {
        let addrs: Vec<SocketAddr> = lookup_host((host.as_str(), port))
            .await
            .map_err(|e| CheckError::Resolve(e.to_string()))?
            .collect();
        race(&addrs).await
    })
    .await
}

/// Connects to the first of `addrs` that answers: the first address is
/// tried at once, each next one [`NEXT_ADDRESS_DELAY`] later or as soon as
/// the attempts before it failed, whichever comes first. The first success
/// wins (the other attempts are dropped); with none, the last error.
/// `timeout` bounds the whole check.
pub async fn tcp_check_addrs(
    addrs: &[SocketAddr],
    timeout: Duration,
) -> Result<Duration, CheckError> {
    within(timeout, race(addrs)).await
}

/// `fut`, or [`CheckError::TimedOut`] once `timeout` has passed.
async fn within(
    timeout: Duration,
    fut: impl Future<Output = Result<Duration, CheckError>>,
) -> Result<Duration, CheckError> {
    tokio::time::timeout(timeout, fut)
        .await
        .unwrap_or(Err(CheckError::TimedOut))
}

async fn race(addrs: &[SocketAddr]) -> Result<Duration, CheckError> {
    if addrs.is_empty() {
        return Err(CheckError::Resolve("no address found".into()));
    }
    // Dropping the set (on success or timeout) aborts the other attempts.
    let mut attempts = JoinSet::new();
    let mut next = 0;
    let mut last = CheckError::Other("no address tried".into());
    loop {
        if next < addrs.len() {
            let a = addrs[next];
            next += 1;
            attempts.spawn(async move {
                let start = Instant::now();
                TcpStream::connect(a).await.map(|stream| {
                    let took = start.elapsed();
                    drop(stream);
                    took
                })
            });
        }
        if attempts.is_empty() {
            return Err(last);
        }
        let more = next < addrs.len();
        tokio::select! {
            Some(done) = attempts.join_next() => match done {
                Ok(Ok(took)) => return Ok(took),
                Ok(Err(e)) => last = classify(e),
                Err(e) => last = CheckError::Other(e.to_string()),
            },
            _ = tokio::time::sleep(NEXT_ADDRESS_DELAY), if more => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn timeout_path_is_timed_out() {
        let start = Instant::now();
        let r = within(Duration::from_millis(20), std::future::pending()).await;
        assert_eq!(r, Err(CheckError::TimedOut));
        assert!(start.elapsed() >= Duration::from_millis(20));
        // A result within the timeout passes through unchanged.
        let r = within(Duration::from_secs(5), async { Err(CheckError::Refused) }).await;
        assert_eq!(r, Err(CheckError::Refused));
    }

    #[tokio::test]
    async fn no_addresses_is_a_resolve_error() {
        assert!(matches!(
            tcp_check_addrs(&[], Duration::from_secs(1)).await,
            Err(CheckError::Resolve(_))
        ));
    }
}
