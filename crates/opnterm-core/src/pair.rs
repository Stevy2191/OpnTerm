// SPDX-License-Identifier: GPL-3.0-or-later
//! Linking a phone by QR code: the server's web page shows
//! `opnterm://link?server=<address>&login=<email or user name>` as a QR
//! code; the phone scans it (with OpnTerm, or the camera app, which opens
//! the link in OpnTerm) and fills in its Link a server form. No password
//! or token is ever in it: the user signs in on the phone as usual.

/// What a scanned code says: the server's address, and who signs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairCode {
    pub server: String,
    pub login: Option<String>,
}

/// The link for the QR code.
pub fn pair_link(server: &str, login: &str) -> String {
    let mut link = format!("opnterm://link?server={}", encode(server.trim()));
    if !login.trim().is_empty() {
        link.push_str("&login=");
        link.push_str(&encode(login.trim()));
    }
    link
}

/// Reads a scanned code: an `opnterm://link` link, or a plain server
/// address (`https://…`, `http://…`). `None` for anything else.
pub fn parse_pair(text: &str) -> Option<PairCode> {
    let text = text.trim();
    if text.starts_with("https://") || text.starts_with("http://") {
        return (!text.chars().any(char::is_whitespace)).then(|| PairCode {
            server: text.to_string(),
            login: None,
        });
    }
    let query = text.strip_prefix("opnterm://link?")?;
    let mut server = None;
    let mut login = None;
    for part in query.split('&') {
        let (k, v) = part.split_once('=')?;
        let v = decode(v)?;
        match k {
            "server" => server = Some(v),
            "login" => login = Some(v).filter(|l| !l.is_empty()),
            _ => {}
        }
    }
    let server = server.filter(|s| {
        (s.starts_with("https://") || s.starts_with("http://"))
            && !s.chars().any(|c| c.is_whitespace() || c.is_control())
    })?;
    let login = login.filter(|l| l.len() <= 320 && !l.chars().any(char::is_control));
    Some(PairCode { server, login })
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_round_trip() {
        let link = pair_link("https://opnterm.example.com:8443", "me+phone@example.com");
        assert_eq!(
            link,
            "opnterm://link?server=https://opnterm.example.com:8443&login=me%2Bphone%40example.com"
        );
        assert_eq!(
            parse_pair(&link),
            Some(PairCode {
                server: "https://opnterm.example.com:8443".into(),
                login: Some("me+phone@example.com".into()),
            })
        );
        assert_eq!(
            parse_pair("opnterm://link?server=http%3A%2F%2F10.0.0.2"),
            Some(PairCode {
                server: "http://10.0.0.2".into(),
                login: None
            })
        );
    }

    #[test]
    fn plain_addresses_and_other_codes() {
        assert_eq!(
            parse_pair(" https://opnterm.lan ").map(|c| c.server),
            Some("https://opnterm.lan".into())
        );
        assert_eq!(parse_pair("WIFI:S:home;;"), None);
        assert_eq!(
            parse_pair("opnterm://link?server=javascript:alert(1)"),
            None
        );
        assert_eq!(parse_pair("opnterm://link?login=me"), None);
        assert_eq!(parse_pair("opnterm://link?server=%ZZ"), None);
    }
}
