// SPDX-License-Identifier: GPL-3.0-or-later
//! Server addresses as the user pastes them: a bare host, a URL, or the
//! setup / invite link the server printed (`…/setup/<token>`,
//! `…/invite/<token>`), and how safe the address is to talk to.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::SyncError;

/// A one-time token that lets an account be created: the first admin's
/// setup token, or an admin's invite.
#[derive(Clone, PartialEq, Eq)]
pub enum JoinToken {
    Setup(String),
    Invite(String),
}

impl JoinToken {
    pub fn token(&self) -> &str {
        match self {
            Self::Setup(t) | Self::Invite(t) => t,
        }
    }
}

impl std::fmt::Debug for JoinToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Setup(_) => f.write_str("JoinToken::Setup(<redacted>)"),
            Self::Invite(_) => f.write_str("JoinToken::Invite(<redacted>)"),
        }
    }
}

/// How a server address will be reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlSecurity {
    /// TLS.
    Https,
    /// Plain HTTP to this computer (`localhost`, `127.0.0.1`, `::1`).
    LocalHttp,
    /// Plain HTTP to a host on the local network (a private address or a
    /// local name): allowed only after the user confirms a warning.
    PlainHttp,
    /// Plain HTTP to a host on the internet: refused, because the auth key
    /// and session tokens would cross the internet unencrypted.
    PublicHttp,
}

impl UrlSecurity {
    /// Whether the app may connect without asking the user first.
    pub fn is_safe(self) -> bool {
        matches!(self, Self::Https | Self::LocalHttp)
    }
}

/// A normalized server address: `scheme://host[:port][/prefix]` with no
/// trailing slash, plus the token if a setup or invite link was pasted.
/// Links come in two forms: `/setup/<token>` and `/invite/<token>`, and the
/// server's web page links `/#setup=<token>` and `/#invite=<token>` (the
/// part after `#` never reaches the server or a proxy's logs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerAddress {
    pub base: String,
    pub token: Option<JoinToken>,
}

const MAX_TOKEN: usize = 128;
const MIN_TOKEN: usize = 16;

fn valid_token(t: &str) -> bool {
    (MIN_TOKEN..=MAX_TOKEN).contains(&t.len())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `setup=<token>` or `invite=<token>` (a link's part after `#`).
fn fragment_token(fragment: &str) -> Option<JoinToken> {
    let (kind, t) = fragment.split_once('=')?;
    if !valid_token(t) {
        return None;
    }
    match kind {
        "setup" => Some(JoinToken::Setup(t.to_string())),
        "invite" => Some(JoinToken::Invite(t.to_string())),
        _ => None,
    }
}

impl ServerAddress {
    /// Parses what the user typed or pasted. A missing scheme means
    /// `https://`. Credentials in the URL, other schemes, and a missing host
    /// are refused.
    pub fn parse(input: &str) -> Result<ServerAddress, SyncError> {
        let input = input.trim();
        if input.is_empty() || input.chars().any(char::is_whitespace) {
            return Err(SyncError::BadUrl);
        }
        let with_scheme = if input.contains("://") {
            input.to_string()
        } else {
            format!("https://{input}")
        };
        let url = url::Url::parse(&with_scheme).map_err(|_| SyncError::BadUrl)?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none_or(str::is_empty)
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(SyncError::BadUrl);
        }
        let mut path = url.path().trim_end_matches('/').to_string();
        let mut token = None;
        for (marker, make) in [
            ("/setup/", JoinToken::Setup as fn(String) -> JoinToken),
            ("/invite/", JoinToken::Invite),
        ] {
            if let Some(i) = path.rfind(marker) {
                let t = &path[i + marker.len()..];
                if valid_token(t) {
                    token = Some(make(t.to_string()));
                    path.truncate(i);
                    break;
                }
            }
        }
        if token.is_none() {
            token = fragment_token(url.fragment().unwrap_or(""));
            // The web page's own path is not part of the server's address.
            if token.is_some() && path.ends_with("/app") {
                path.truncate(path.len() - "/app".len());
            }
        }
        let host = match url.host() {
            Some(url::Host::Ipv6(a)) => format!("[{a}]"),
            Some(h) => h.to_string().to_ascii_lowercase(),
            None => return Err(SyncError::BadUrl),
        };
        let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
        Ok(ServerAddress {
            base: format!("{}://{host}{port}{path}", url.scheme()),
            token,
        })
    }

    pub fn security(&self) -> UrlSecurity {
        url_security(&self.base)
    }

    /// The host (and port) for messages, e.g. `opnterm.example.net`.
    pub fn display_host(&self) -> String {
        let rest = self
            .base
            .split_once("://")
            .map_or(self.base.as_str(), |(_, r)| r);
        rest.split('/').next().unwrap_or(rest).to_string()
    }
}

/// A setup or invite token typed into the token field: a full link or the
/// bare token. A bare token is the setup token while the server still needs
/// its first admin (`setup_needed`), otherwise an invite. Empty input is
/// `Ok(None)`.
pub fn parse_join_token(input: &str, setup_needed: bool) -> Result<Option<JoinToken>, SyncError> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    if input.contains('/') {
        return match ServerAddress::parse(input)?.token {
            Some(t) => Ok(Some(t)),
            None => Err(SyncError::BadToken),
        };
    }
    if !valid_token(input) {
        return Err(SyncError::BadToken);
    }
    Ok(Some(if setup_needed {
        JoinToken::Setup(input.to_string())
    } else {
        JoinToken::Invite(input.to_string())
    }))
}

/// Private, link-local, loopback, and shared address space 100.64.0.0/10
/// (carrier-grade NAT, Tailscale).
fn private_v4(a: Ipv4Addr) -> bool {
    let [x, y, ..] = a.octets();
    a.is_private() || a.is_link_local() || a.is_loopback() || (x == 100 && (64..128).contains(&y))
}

fn private_v6(a: Ipv6Addr) -> bool {
    let first = a.segments()[0];
    (first & 0xfe00) == 0xfc00 // unique local fc00::/7
        || (first & 0xffc0) == 0xfe80 // link-local fe80::/10
        || a.to_ipv4_mapped().is_some_and(private_v4)
}

/// Local names: single-label hosts and the usual home-network suffixes.
fn local_name(host: &str) -> bool {
    !host.contains('.')
        || [".local", ".lan", ".home.arpa", ".internal", ".home"]
            .iter()
            .any(|s| host.ends_with(s))
}

/// How the address `url` (a [`ServerAddress::base`] or any http(s) URL)
/// would be reached. Unparsable input counts as [`UrlSecurity::PublicHttp`]
/// (refused).
pub fn url_security(url: &str) -> UrlSecurity {
    let Ok(u) = url::Url::parse(url) else {
        return UrlSecurity::PublicHttp;
    };
    match u.scheme() {
        "https" => return UrlSecurity::Https,
        "http" => {}
        _ => return UrlSecurity::PublicHttp,
    }
    match u.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            let d = d.trim_end_matches('.');
            // Only `localhost` itself is surely this computer; a name under
            // `.localhost` may be resolved elsewhere, so it is confirmed.
            if d == "localhost" {
                UrlSecurity::LocalHttp
            } else if local_name(d) || d.ends_with(".localhost") {
                UrlSecurity::PlainHttp
            } else {
                UrlSecurity::PublicHttp
            }
        }
        Some(url::Host::Ipv4(a)) => classify_ip(IpAddr::V4(a)),
        Some(url::Host::Ipv6(a)) => classify_ip(IpAddr::V6(a)),
        None => UrlSecurity::PublicHttp,
    }
}

fn classify_ip(ip: IpAddr) -> UrlSecurity {
    if ip.is_loopback() {
        return UrlSecurity::LocalHttp;
    }
    let private = match ip {
        IpAddr::V4(a) => private_v4(a),
        IpAddr::V6(a) => private_v6(a),
    };
    if private {
        UrlSecurity::PlainHttp
    } else {
        UrlSecurity::PublicHttp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOK: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz012345-_abcdefg";

    #[test]
    fn bare_host_gets_https() {
        let a = ServerAddress::parse("  opnterm.example.net ").unwrap();
        assert_eq!(a.base, "https://opnterm.example.net");
        assert_eq!(a.token, None);
        assert_eq!(a.security(), UrlSecurity::Https);
        assert_eq!(a.display_host(), "opnterm.example.net");
    }

    #[test]
    fn trailing_slash_query_and_case_are_normalized() {
        let a = ServerAddress::parse("HTTPS://OpnTerm.Example.NET:8443/sub/?x=1#y").unwrap();
        assert_eq!(a.base, "https://opnterm.example.net:8443/sub");
    }

    #[test]
    fn setup_and_invite_links_carry_their_token() {
        let a = ServerAddress::parse(&format!("http://localhost:8740/setup/{TOK}")).unwrap();
        assert_eq!(a.base, "http://localhost:8740");
        assert_eq!(a.token, Some(JoinToken::Setup(TOK.into())));
        let b = ServerAddress::parse(&format!("https://t.example.net/invite/{TOK}/")).unwrap();
        assert_eq!(b.base, "https://t.example.net");
        assert_eq!(b.token, Some(JoinToken::Invite(TOK.into())));
    }

    #[test]
    fn web_page_links_carry_their_token_after_the_hash() {
        let a = ServerAddress::parse(&format!("https://t.example.net/#setup={TOK}")).unwrap();
        assert_eq!(a.base, "https://t.example.net");
        assert_eq!(a.token, Some(JoinToken::Setup(TOK.into())));
        let b =
            ServerAddress::parse(&format!("https://t.example.net/sub/app/#invite={TOK}")).unwrap();
        assert_eq!(b.base, "https://t.example.net/sub");
        assert_eq!(b.token, Some(JoinToken::Invite(TOK.into())));
        for other in ["#other=x", "#setup=short", "#setup", "#y"] {
            let c = ServerAddress::parse(&format!("https://t.example.net/{other}")).unwrap();
            assert_eq!(c.token, None, "{other}");
        }
        assert_eq!(
            parse_join_token(&format!("https://x.example.net/#setup={TOK}"), false),
            Ok(Some(JoinToken::Setup(TOK.into())))
        );
    }

    #[test]
    fn refuses_bad_addresses() {
        for bad in [
            "",
            "ftp://x.example.net",
            "https://user:pw@x.example.net",
            "https://",
            "a b.example.net",
        ] {
            assert_eq!(ServerAddress::parse(bad), Err(SyncError::BadUrl), "{bad}");
        }
    }

    #[test]
    fn token_field_accepts_links_and_bare_tokens() {
        assert_eq!(parse_join_token("  ", false), Ok(None));
        assert_eq!(
            parse_join_token(TOK, false),
            Ok(Some(JoinToken::Invite(TOK.into())))
        );
        assert_eq!(
            parse_join_token(TOK, true),
            Ok(Some(JoinToken::Setup(TOK.into())))
        );
        assert_eq!(
            parse_join_token(&format!("https://x.example.net/setup/{TOK}"), false),
            Ok(Some(JoinToken::Setup(TOK.into())))
        );
        assert_eq!(parse_join_token("short", false), Err(SyncError::BadToken));
        assert_eq!(
            parse_join_token("https://x.example.net/", false),
            Err(SyncError::BadToken)
        );
        assert_eq!(
            parse_join_token("bad token with spaces!", false),
            Err(SyncError::BadToken)
        );
    }

    #[test]
    fn security_classes() {
        use UrlSecurity::*;
        for (url, want) in [
            ("https://x.example.net", Https),
            ("http://localhost:8740", LocalHttp),
            ("http://127.0.0.1:8740", LocalHttp),
            ("http://[::1]:8740", LocalHttp),
            ("http://192.168.1.10:8740", PlainHttp),
            ("http://10.0.0.5", PlainHttp),
            ("http://172.16.3.4", PlainHttp),
            ("http://[fd00::1]", PlainHttp),
            ("http://nas.local", PlainHttp),
            ("http://nas", PlainHttp),
            ("http://foo.localhost", PlainHttp),
            ("http://100.64.0.1", PlainHttp),
            ("http://100.127.255.254", PlainHttp),
            ("http://100.128.0.1", PublicHttp),
            ("http://100.63.255.255", PublicHttp),
            ("http://opnterm.example.net", PublicHttp),
            ("http://8.8.8.8", PublicHttp),
            ("http://[2001:db8::1]", PublicHttp),
            ("not a url", PublicHttp),
        ] {
            assert_eq!(url_security(url), want, "{url}");
        }
        assert!(Https.is_safe() && LocalHttp.is_safe());
        assert!(!PlainHttp.is_safe() && !PublicHttp.is_safe());
    }

    #[test]
    fn token_debug_is_redacted() {
        let s = format!("{:?}", JoinToken::Invite(TOK.into()));
        assert!(!s.contains(TOK));
    }
}
