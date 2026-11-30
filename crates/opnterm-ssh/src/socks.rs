// SPDX-License-Identifier: GPL-3.0-or-later
//! The server side of a minimal SOCKS5 handshake (RFC 1928): no
//! authentication, CONNECT only. Names are passed on unresolved, so the SSH
//! server resolves them and internal names work.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// How long a client has to finish the handshake.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

const VERSION: u8 = 5;
const NO_AUTH: u8 = 0;
const NO_ACCEPTABLE_METHOD: u8 = 0xff;
const CMD_CONNECT: u8 = 1;
const ATYP_IPV4: u8 = 1;
const ATYP_DOMAIN: u8 = 3;
const ATYP_IPV6: u8 = 4;

/// Reply codes (RFC 1928 section 6).
pub mod reply {
    pub const SUCCEEDED: u8 = 0;
    pub const GENERAL_FAILURE: u8 = 1;
    pub const NOT_ALLOWED: u8 = 2;
    pub const CONNECTION_REFUSED: u8 = 5;
    pub const COMMAND_NOT_SUPPORTED: u8 = 7;
    pub const ADDRESS_TYPE_NOT_SUPPORTED: u8 = 8;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SocksError {
    /// Not SOCKS version 5 (SOCKS4, or not SOCKS at all).
    NotSocks5,
    /// The client insists on authentication.
    NoAcceptableMethod,
    /// BIND or UDP ASSOCIATE.
    CommandNotSupported(u8),
    BadAddress,
    TimedOut,
    Io(String),
}

impl std::fmt::Display for SocksError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSocks5 => f.write_str("a program connected without speaking SOCKS5"),
            Self::NoAcceptableMethod => {
                f.write_str("a program asked for SOCKS authentication, which is not offered")
            }
            Self::CommandNotSupported(_) => {
                f.write_str("a program asked for a SOCKS command other than CONNECT")
            }
            Self::BadAddress => f.write_str("a program sent a SOCKS address that is not valid"),
            Self::TimedOut => f.write_str("a program did not finish the SOCKS handshake"),
            Self::Io(e) => write!(f, "SOCKS handshake failed: {e}"),
        }
    }
}

impl From<std::io::Error> for SocksError {
    fn from(e: std::io::Error) -> Self {
        SocksError::Io(e.to_string())
    }
}

/// Runs the handshake up to the CONNECT request and returns where the
/// client wants to go. The caller must then answer with [`send_reply`].
/// Requests that cannot be served are answered here before the error.
pub async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
) -> Result<(String, u16), SocksError> {
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, accept_inner(s)).await {
        Ok(r) => r,
        Err(_) => Err(SocksError::TimedOut),
    }
}

async fn accept_inner<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
) -> Result<(String, u16), SocksError> {
    // Greeting: VER NMETHODS METHODS...
    let mut head = [0u8; 2];
    s.read_exact(&mut head).await?;
    if head[0] != VERSION {
        return Err(SocksError::NotSocks5);
    }
    let mut methods = vec![0u8; usize::from(head[1])];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&NO_AUTH) {
        s.write_all(&[VERSION, NO_ACCEPTABLE_METHOD]).await?;
        return Err(SocksError::NoAcceptableMethod);
    }
    s.write_all(&[VERSION, NO_AUTH]).await?;

    // Request: VER CMD RSV ATYP DST.ADDR DST.PORT
    let mut req = [0u8; 4];
    s.read_exact(&mut req).await?;
    if req[0] != VERSION {
        return Err(SocksError::NotSocks5);
    }
    let host = match req[3] {
        ATYP_IPV4 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            Ipv4Addr::from(a).to_string()
        }
        ATYP_IPV6 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            Ipv6Addr::from(a).to_string()
        }
        ATYP_DOMAIN => {
            let mut len = [0u8; 1];
            s.read_exact(&mut len).await?;
            let mut name = vec![0u8; usize::from(len[0])];
            s.read_exact(&mut name).await?;
            match String::from_utf8(name) {
                Ok(n) if !n.is_empty() && !n.chars().any(|c| c.is_control()) => n,
                _ => {
                    send_reply(s, reply::GENERAL_FAILURE).await?;
                    return Err(SocksError::BadAddress);
                }
            }
        }
        _ => {
            send_reply(s, reply::ADDRESS_TYPE_NOT_SUPPORTED).await?;
            return Err(SocksError::BadAddress);
        }
    };
    let mut port = [0u8; 2];
    s.read_exact(&mut port).await?;
    let port = u16::from_be_bytes(port);
    if req[1] != CMD_CONNECT {
        send_reply(s, reply::COMMAND_NOT_SUPPORTED).await?;
        return Err(SocksError::CommandNotSupported(req[1]));
    }
    if port == 0 {
        send_reply(s, reply::GENERAL_FAILURE).await?;
        return Err(SocksError::BadAddress);
    }
    Ok((host, port))
}

/// Answers a CONNECT request. The bound address is reported as 0.0.0.0:0:
/// the real one is on the server and clients do not use it.
pub async fn send_reply<S: AsyncWrite + Unpin>(s: &mut S, code: u8) -> std::io::Result<()> {
    s.write_all(&[VERSION, code, 0, ATYP_IPV4, 0, 0, 0, 0, 0, 0])
        .await?;
    s.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    async fn run(input: &[u8]) -> (Result<(String, u16), SocksError>, Vec<u8>) {
        let (mut client, mut server) = duplex(1024);
        client.write_all(input).await.unwrap();
        // End of input: a handshake cut short fails at once.
        client.shutdown().await.unwrap();
        let r = accept(&mut server).await;
        drop(server);
        let mut out = Vec::new();
        client.read_to_end(&mut out).await.unwrap();
        (r, out)
    }

    fn connect_domain(name: &str, port: u16) -> Vec<u8> {
        let mut v = vec![5, 1, 0, 5, 1, 0, 3, name.len() as u8];
        v.extend_from_slice(name.as_bytes());
        v.extend_from_slice(&port.to_be_bytes());
        v
    }

    #[tokio::test]
    async fn connect_by_name() {
        let (r, out) = run(&connect_domain("db.internal", 5432)).await;
        assert_eq!(r, Ok(("db.internal".to_string(), 5432)));
        assert_eq!(out, [5, 0]);
    }

    #[tokio::test]
    async fn connect_by_ipv4_and_ipv6() {
        let (r, _) = run(&[5, 1, 0, 5, 1, 0, 1, 10, 0, 0, 7, 0, 80]).await;
        assert_eq!(r, Ok(("10.0.0.7".to_string(), 80)));
        let mut v6 = vec![5, 2, 2, 0, 5, 1, 0, 4];
        v6.extend_from_slice(&Ipv6Addr::LOCALHOST.octets());
        v6.extend_from_slice(&443u16.to_be_bytes());
        let (r, out) = run(&v6).await;
        assert_eq!(r, Ok(("::1".to_string(), 443)));
        assert_eq!(out, [5, 0]);
    }

    #[tokio::test]
    async fn authentication_only_is_refused() {
        let (r, out) = run(&[5, 1, 2]).await;
        assert_eq!(r, Err(SocksError::NoAcceptableMethod));
        assert_eq!(out, [5, 0xff]);
    }

    #[tokio::test]
    async fn socks4_is_refused() {
        let (r, out) = run(&[4, 1, 0, 80, 10, 0, 0, 1, 0]).await;
        assert_eq!(r, Err(SocksError::NotSocks5));
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn bind_and_udp_are_refused() {
        for cmd in [2u8, 3] {
            let (r, out) = run(&[5, 1, 0, 5, cmd, 0, 1, 10, 0, 0, 7, 0, 80]).await;
            assert_eq!(r, Err(SocksError::CommandNotSupported(cmd)));
            assert_eq!(out, [5, 0, 5, 7, 0, 1, 0, 0, 0, 0, 0, 0]);
        }
    }

    #[tokio::test]
    async fn bad_addresses_are_refused() {
        let (r, out) = run(&[5, 1, 0, 5, 1, 0, 9]).await;
        assert_eq!(r, Err(SocksError::BadAddress));
        assert_eq!(out, [5, 0, 5, 8, 0, 1, 0, 0, 0, 0, 0, 0]);
        let (r, _) = run(&connect_domain("", 80)).await;
        assert_eq!(r, Err(SocksError::BadAddress));
        let (r, _) = run(&connect_domain("db", 0)).await;
        assert_eq!(r, Err(SocksError::BadAddress));
        let (r, _) = run(&[5, 1, 0, 5, 1, 0, 3, 2, 0xff, 0xfe, 0, 80]).await;
        assert_eq!(r, Err(SocksError::BadAddress));
    }

    #[tokio::test]
    async fn short_input_is_an_error() {
        let (r, _) = run(&[5, 1]).await;
        assert!(matches!(r, Err(SocksError::Io(_))));
    }

    #[tokio::test(start_paused = true)]
    async fn silent_client_times_out() {
        let (_client, mut server) = duplex(64);
        assert_eq!(accept(&mut server).await, Err(SocksError::TimedOut));
    }

    #[tokio::test]
    async fn reply_format() {
        let (mut a, mut b) = duplex(64);
        send_reply(&mut a, reply::CONNECTION_REFUSED).await.unwrap();
        drop(a);
        let mut out = Vec::new();
        b.read_to_end(&mut out).await.unwrap();
        assert_eq!(out, [5, 5, 0, 1, 0, 0, 0, 0, 0, 0]);
    }
}
