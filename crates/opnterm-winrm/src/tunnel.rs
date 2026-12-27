// SPDX-License-Identifier: GPL-3.0-or-later
//! A SOCKS5 proxy on this computer that leads to one host only.
//!
//! The WinRM library makes its own connections, and can only be given a
//! proxy. This one hands each of them to the caller's [`Dial`], so jump
//! hosts, WireGuard networks and the server's address rules apply. A random
//! password keeps other programs on this computer out.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use opnterm_core::secret::Secret;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

use crate::Dial;

const USER: &str = "opnterm";
/// How long a client may take to sign in and say where it wants to go.
const GREETING: Duration = Duration::from_secs(10);

const SUCCEEDED: u8 = 0;
const NOT_ALLOWED: u8 = 2;
const REFUSED: u8 = 5;
const NOT_SUPPORTED: u8 = 7;

struct Shared {
    dial: Arc<dyn Dial>,
    /// The host's [`library_name`].
    name: String,
    port: u16,
    password: Secret,
    dial_error: Mutex<Option<(io::ErrorKind, String)>>,
}

/// The proxy; dropping it closes it and every connection through it.
pub struct Tunnel {
    shared: Arc<Shared>,
    local: SocketAddr,
    task: JoinHandle<()>,
}

impl Tunnel {
    /// Starts a proxy that connects to `address` and `port` only, with `dial`.
    /// Call it inside a tokio runtime.
    pub fn start(dial: Arc<dyn Dial>, address: &str, port: u16) -> io::Result<Self> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let listener = TcpListener::from_std(listener)?;
        let local = listener.local_addr()?;
        let shared = Arc::new(Shared {
            dial,
            name: library_name(address),
            port,
            password: password()?,
            dial_error: Mutex::new(None),
        });
        let task = tokio::spawn(accept(listener, shared.clone()));
        Ok(Self {
            shared,
            local,
            task,
        })
    }

    /// The proxy's URL, password included. The `h` makes the client send
    /// names as they are, never looking them up here.
    pub fn proxy_url(&self) -> Secret {
        let password = self.shared.password.expose();
        format!("socks5h://{USER}:{password}@{}", self.local).into()
    }

    /// Why the last connection to the host failed, unless it worked.
    pub fn dial_error(&self) -> Option<io::Error> {
        let kept = self.shared.dial_error.lock();
        let kept = kept.unwrap_or_else(PoisonError::into_inner);
        kept.as_ref()
            .map(|(kind, text)| io::Error::new(*kind, text.clone()))
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        // The task owns the connections' tasks, which end with it.
        self.task.abort();
    }
}

/// An address without the brackets of an IPv6 one.
pub(crate) fn bare(address: &str) -> &str {
    address
        .strip_prefix('[')
        .and_then(|a| a.strip_suffix(']'))
        .unwrap_or(address)
}

/// The name the WinRM library gets for `address`.
///
/// It takes names in lower case only, and through a SOCKS proxy it can't use
/// HTTPS with an IPv6 address. Such an address gets the name Windows itself
/// has for it; only the tunnel ever sees that name, and nothing looks it up.
pub(crate) fn library_name(address: &str) -> String {
    let address = bare(address);
    match address.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V4(ip)) => ip.to_string(),
        Ok(IpAddr::V6(ip)) => {
            let groups = ip.segments().map(|s| format!("{s:x}"));
            format!("{}.ipv6-literal.net", groups.join("-"))
        }
        Err(_) => address.to_ascii_lowercase(),
    }
}

fn password() -> io::Result<Secret> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(crate::cert::hex(&bytes).into())
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let shared = shared.clone();
                    connections.spawn(async move {
                        // The client sees the connection close.
                        let _ = serve(stream, &shared).await;
                    });
                }
                // Out of file descriptors, say: don't spin.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(_) = connections.join_next() => {}
        }
    }
}

async fn serve(mut client: TcpStream, shared: &Shared) -> io::Result<()> {
    client.set_nodelay(true)?;
    let greeted = tokio::time::timeout(GREETING, greet(&mut client, shared)).await;
    if !greeted.map_err(|_| io::ErrorKind::TimedOut)?? {
        return client.shutdown().await;
    }
    let dialed = shared.dial.dial().await;
    *shared
        .dial_error
        .lock()
        .unwrap_or_else(PoisonError::into_inner) =
        dialed.as_ref().err().map(|e| (e.kind(), e.to_string()));
    match dialed {
        Ok(mut host) => {
            reply(&mut client, SUCCEEDED).await?;
            tokio::io::copy_bidirectional(&mut client, &mut host).await?;
            Ok(())
        }
        Err(_) => {
            reply(&mut client, REFUSED).await?;
            client.shutdown().await
        }
    }
}

/// The SOCKS5 sign-in and request; true when the client may go on.
async fn greet(client: &mut TcpStream, shared: &Shared) -> io::Result<bool> {
    let [version, count] = read(client).await?;
    if version != 5 {
        return Ok(false);
    }
    let mut methods = vec![0; count.into()];
    client.read_exact(&mut methods).await?;
    if !methods.contains(&2) {
        client.write_all(&[5, 0xff]).await?;
        return Ok(false);
    }
    client.write_all(&[5, 2]).await?;

    // RFC 1929: version, user, password, each text after its length.
    let [version] = read(client).await?;
    let user = text(client).await?;
    let password = text(client).await?;
    let right = version == 1
        && user == USER.as_bytes()
        && same(&password, shared.password.expose().as_bytes());
    client.write_all(&[1, u8::from(!right)]).await?;
    if !right {
        return Ok(false);
    }

    let [version, command, _, kind] = read(client).await?;
    if version != 5 {
        return Ok(false);
    }
    let name = match kind {
        1 => IpAddr::from(Ipv4Addr::from(read::<4>(client).await?)).to_string(),
        3 => String::from_utf8_lossy(&text(client).await?).into_owned(),
        4 => IpAddr::from(Ipv6Addr::from(read::<16>(client).await?)).to_string(),
        _ => return Ok(false),
    };
    let port = u16::from_be_bytes(read(client).await?);
    if command != 1 {
        reply(client, NOT_SUPPORTED).await?;
        return Ok(false);
    }
    if port != shared.port || library_name(&name) != shared.name {
        reply(client, NOT_ALLOWED).await?;
        return Ok(false);
    }
    Ok(true)
}

async fn read<const N: usize>(client: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    client.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn text(client: &mut TcpStream) -> io::Result<Vec<u8>> {
    let [length] = read(client).await?;
    let mut bytes = vec![0; length.into()];
    client.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn reply(client: &mut TcpStream, status: u8) -> io::Result<()> {
    client.write_all(&[5, status, 0, 1, 0, 0, 0, 0, 0, 0]).await
}

/// Compares without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::library_name;

    #[test]
    fn addresses_get_the_spelling_the_library_takes() {
        for (address, name) in [
            ("WIN-01", "win-01"),
            ("192.0.2.1", "192.0.2.1"),
            ("::ffff:192.0.2.1", "192.0.2.1"),
            ("FD00::1", "fd00-0-0-0-0-0-0-1.ipv6-literal.net"),
            ("[fd00:0::1]", "fd00-0-0-0-0-0-0-1.ipv6-literal.net"),
        ] {
            assert_eq!(library_name(address), name);
        }
    }
}
