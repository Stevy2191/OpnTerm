// SPDX-License-Identifier: AGPL-3.0-or-later
//! Just enough WebAuthn to sign in with a passkey (#70): the browser's
//! client data, the authenticator data, the passkey's public key (COSE, in
//! CBOR) and its signature. Attestation is not asked for (`none`), so the
//! attestation statement is not read: any passkey manager may be used.
//!
//! Signatures are checked with `ring`: ES256 (most passkey managers,
//! Bitwarden included), EdDSA and RS256 (Windows Hello).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// Why a passkey's answer was refused. Never shown in detail to the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Malformed data.
    Format(&'static str),
    /// Well formed, but not for this site, challenge or key.
    Check(&'static str),
}

type R<T> = Result<T, Refused>;

fn bad<T>(what: &'static str) -> R<T> {
    Err(Refused::Format(what))
}

/// The OpnTerm Android app (release builds), as Android's Credential
/// Manager reports it in a sign-in's client data: the SHA-256 of the
/// app's signing certificate. The phone signs in with the account's
/// passkeys only where the server lists the app ([`assetlinks_json`]).
pub const ANDROID_APP_ORIGIN: &str =
    "android:apk-key-hash:K_pIvvaWKo5Zf0SSVDytVdjMB5fWGS2Q6nPOn_A4h3I";

/// The app's package and certificate for `/.well-known/assetlinks.json`.
const ANDROID_PACKAGE: &str = "io.github.stevy2191.opnterm";
const ANDROID_CERT_SHA256: &str = "2B:FA:48:BE:F6:96:2A:8E:59:7F:44:92:54:3C:AD:55:D8:CC:07:97:D6:19:2D:90:EA:73:CE:9F:F0:38:87:72";

/// `/.well-known/assetlinks.json`: lets the OpnTerm Android app use this
/// site's passkeys to sign in (nothing else: links stay the browser's).
pub fn assetlinks_json() -> String {
    serde_json::json!([{
        "relation": ["delegate_permission/common.get_login_creds"],
        "target": {
            "namespace": "android_app",
            "package_name": ANDROID_PACKAGE,
            "sha256_cert_fingerprints": [ANDROID_CERT_SHA256],
        },
    }])
    .to_string()
}

/// The site passkeys are made for: the server's public address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// The host (the relying party id).
    pub rp_id: String,
    /// `scheme://host[:port]`, as the browser reports the page's origin.
    pub origin: String,
}

impl Site {
    /// From the server's public URL. `None` where browsers offer no
    /// passkeys: plain HTTP other than `localhost`, or an IP address.
    pub fn from_public_url(url: &str) -> Option<Site> {
        let (scheme, rest) = url.split_once("://")?;
        let authority = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let host = if authority.starts_with('[') {
            return None; // An IPv6 address.
        } else {
            authority.split(':').next()?.to_string()
        };
        let localhost = host == "localhost" || host.ends_with(".localhost");
        match scheme {
            "https" => {}
            "http" if localhost => {}
            _ => return None,
        }
        if host.parse::<std::net::Ipv4Addr>().is_ok() {
            return None;
        }
        Some(Site {
            rp_id: host,
            origin: format!("{scheme}://{authority}"),
        })
    }
}

/// `clientDataJSON`: checks its type and origin and returns its challenge.
pub fn client_data_challenge(json: &[u8], kind: &str, site: &Site) -> R<Vec<u8>> {
    #[derive(serde::Deserialize)]
    struct ClientData {
        #[serde(rename = "type")]
        kind: String,
        challenge: String,
        origin: String,
        #[serde(default, rename = "crossOrigin")]
        cross_origin: bool,
    }
    let cd: ClientData = match serde_json::from_slice(json) {
        Ok(cd) => cd,
        Err(_) => return bad("client data"),
    };
    if cd.kind != kind {
        return Err(Refused::Check("client data type"));
    }
    // The Android app signs in (only) with the site's passkeys.
    let app = kind == "webauthn.get" && cd.origin == ANDROID_APP_ORIGIN;
    if (cd.origin != site.origin && !app) || cd.cross_origin {
        return Err(Refused::Check("origin"));
    }
    URL_SAFE_NO_PAD
        .decode(cd.challenge.trim_end_matches('='))
        .or_else(|_| bad("challenge"))
}

/// User present.
const UP: u8 = 0x01;
/// User verified (fingerprint, face, PIN).
const UV: u8 = 0x04;
/// Attested credential data follows (a new passkey).
const AT: u8 = 0x40;

/// The parts of the authenticator data that are checked.
#[derive(Debug)]
pub struct AuthData {
    pub sign_count: u32,
    /// A new passkey: its credential id and its public key (COSE).
    pub attested: Option<(Vec<u8>, Vec<u8>)>,
}

/// Parses `authenticatorData` and checks the site, presence and
/// verification: a passkey sign-in counts as two factors only because the
/// person was verified.
pub fn auth_data(b: &[u8], site: &Site) -> R<AuthData> {
    if b.len() < 37 {
        return bad("authenticator data");
    }
    let rp_hash: [u8; 32] = Sha256::digest(site.rp_id.as_bytes()).into();
    if b[..32] != rp_hash {
        return Err(Refused::Check("site"));
    }
    let flags = b[32];
    if flags & UP == 0 || flags & UV == 0 {
        return Err(Refused::Check("user not verified"));
    }
    let sign_count = u32::from_be_bytes([b[33], b[34], b[35], b[36]]);
    let attested = if flags & AT != 0 {
        let rest = &b[37..];
        if rest.len() < 18 {
            return bad("credential data");
        }
        let len = usize::from(u16::from_be_bytes([rest[16], rest[17]]));
        if !(16..=1023).contains(&len) || rest.len() < 18 + len {
            return bad("credential id");
        }
        let id = rest[18..18 + len].to_vec();
        let key_bytes = &rest[18 + len..];
        let (_, used) = cbor::decode(key_bytes)?;
        Some((id, key_bytes[..used].to_vec()))
    } else {
        None
    };
    Ok(AuthData {
        sign_count,
        attested,
    })
}

/// `attestationObject` (a new passkey): its authenticator data.
pub fn attestation_auth_data(b: &[u8]) -> R<Vec<u8>> {
    let (v, _) = cbor::decode(b)?;
    match v.get_text("authData") {
        Some(cbor::Value::Bytes(d)) => Ok(d.clone()),
        _ => bad("attestation object"),
    }
}

/// A passkey's public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublicKey {
    /// P-256: the uncompressed point (0x04, x, y).
    Es256(Vec<u8>),
    Ed25519(Vec<u8>),
    Rs256 {
        n: Vec<u8>,
        e: Vec<u8>,
    },
}

/// A COSE key of a kind this server checks.
pub fn public_key(cose: &[u8]) -> R<PublicKey> {
    use cbor::Value;
    let (v, _) = cbor::decode(cose)?;
    let int = |k: i64| match v.get_int(k) {
        Some(Value::Int(i)) => Some(*i),
        _ => None,
    };
    let bytes = |k: i64| match v.get_int(k) {
        Some(Value::Bytes(b)) => Some(b.clone()),
        _ => None,
    };
    match (int(1), int(3)) {
        // EC2, ES256, P-256.
        (Some(2), Some(-7)) => {
            let (Some(1), Some(x), Some(y)) = (int(-1), bytes(-2), bytes(-3)) else {
                return bad("EC key");
            };
            if x.len() != 32 || y.len() != 32 {
                return bad("EC key");
            }
            let mut p = vec![4u8];
            p.extend_from_slice(&x);
            p.extend_from_slice(&y);
            Ok(PublicKey::Es256(p))
        }
        // OKP, EdDSA, Ed25519.
        (Some(1), Some(-8)) => match (int(-1), bytes(-2)) {
            (Some(6), Some(x)) if x.len() == 32 => Ok(PublicKey::Ed25519(x)),
            _ => bad("Ed25519 key"),
        },
        // RSA, RS256.
        (Some(3), Some(-257)) => match (bytes(-1), bytes(-2)) {
            (Some(n), Some(e)) if (256..=512).contains(&n.len()) && !e.is_empty() => {
                Ok(PublicKey::Rs256 { n, e })
            }
            _ => bad("RSA key"),
        },
        _ => Err(Refused::Check("unsupported key type")),
    }
}

/// Checks a sign-in's signature: over the authenticator data and the hash
/// of the client data.
pub fn verify(key: &PublicKey, auth_data: &[u8], client_data_json: &[u8], sig: &[u8]) -> R<()> {
    use ring::signature;
    let mut msg = auth_data.to_vec();
    msg.extend_from_slice(&Sha256::digest(client_data_json));
    let ok = match key {
        PublicKey::Es256(p) => {
            signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, p)
                .verify(&msg, sig)
                .is_ok()
        }
        PublicKey::Ed25519(p) => signature::UnparsedPublicKey::new(&signature::ED25519, p)
            .verify(&msg, sig)
            .is_ok(),
        PublicKey::Rs256 { n, e } => signature::RsaPublicKeyComponents { n, e }
            .verify(&signature::RSA_PKCS1_2048_8192_SHA256, &msg, sig)
            .is_ok(),
    };
    if ok {
        Ok(())
    } else {
        Err(Refused::Check("signature"))
    }
}

/// The signature counter must go up, unless the passkey never counts
/// (synced passkeys send 0): a counter that goes back means a copied
/// security key.
pub fn counter_ok(stored: u32, new: u32) -> bool {
    (stored == 0 && new == 0) || new > stored
}

/// A small CBOR reader for the WebAuthn structures: definite lengths only,
/// bounded depth, and every length checked against what is left.
pub mod cbor {
    use super::{R, Refused};

    #[derive(Debug, Clone, PartialEq)]
    pub enum Value {
        Int(i64),
        Bytes(Vec<u8>),
        Text(String),
        Array(Vec<Value>),
        Map(Vec<(Value, Value)>),
        /// true, false, null, undefined, floats: not needed here.
        Simple,
    }

    impl Value {
        pub fn get_int(&self, k: i64) -> Option<&Value> {
            match self {
                Value::Map(m) => m
                    .iter()
                    .find(|(key, _)| *key == Value::Int(k))
                    .map(|e| &e.1),
                _ => None,
            }
        }

        pub fn get_text(&self, k: &str) -> Option<&Value> {
            match self {
                Value::Map(m) => m
                    .iter()
                    .find(|(key, _)| matches!(key, Value::Text(t) if t == k))
                    .map(|e| &e.1),
                _ => None,
            }
        }
    }

    const MAX_DEPTH: u32 = 8;
    const MAX_ITEMS: u64 = 256;

    fn err<T>() -> R<T> {
        Err(Refused::Format("CBOR"))
    }

    /// One item from the start of `b`, and how many bytes it used.
    pub fn decode(b: &[u8]) -> R<(Value, usize)> {
        let mut pos = 0;
        let v = item(b, &mut pos, 0)?;
        Ok((v, pos))
    }

    fn take<'a>(b: &'a [u8], pos: &mut usize, n: u64) -> R<&'a [u8]> {
        let n = usize::try_from(n).or_else(|_| err())?;
        let end = pos.checked_add(n).filter(|e| *e <= b.len());
        match end {
            Some(end) => {
                let s = &b[*pos..end];
                *pos = end;
                Ok(s)
            }
            None => err(),
        }
    }

    fn arg(b: &[u8], pos: &mut usize, info: u8) -> R<u64> {
        Ok(match info {
            0..=23 => u64::from(info),
            24 => u64::from(take(b, pos, 1)?[0]),
            25 => u64::from(u16::from_be_bytes(take(b, pos, 2)?.try_into().unwrap())),
            26 => u64::from(u32::from_be_bytes(take(b, pos, 4)?.try_into().unwrap())),
            27 => u64::from_be_bytes(take(b, pos, 8)?.try_into().unwrap()),
            // Indefinite lengths and reserved values.
            _ => return err(),
        })
    }

    fn item(b: &[u8], pos: &mut usize, depth: u32) -> R<Value> {
        if depth > MAX_DEPTH {
            return err();
        }
        let head = take(b, pos, 1)?[0];
        let (major, info) = (head >> 5, head & 0x1f);
        if major == 7 {
            // Simple values and floats: skip their bytes.
            match info {
                0..=23 => {}
                24 => {
                    take(b, pos, 1)?;
                }
                25 => {
                    take(b, pos, 2)?;
                }
                26 => {
                    take(b, pos, 4)?;
                }
                27 => {
                    take(b, pos, 8)?;
                }
                _ => return err(),
            }
            return Ok(Value::Simple);
        }
        let n = arg(b, pos, info)?;
        Ok(match major {
            0 => Value::Int(i64::try_from(n).or_else(|_| err())?),
            1 => Value::Int(-1 - i64::try_from(n).or_else(|_| err())?),
            2 => Value::Bytes(take(b, pos, n)?.to_vec()),
            3 => Value::Text(String::from_utf8(take(b, pos, n)?.to_vec()).or_else(|_| err())?),
            4 => {
                if n > MAX_ITEMS {
                    return err();
                }
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(item(b, pos, depth + 1)?);
                }
                Value::Array(v)
            }
            5 => {
                if n > MAX_ITEMS {
                    return err();
                }
                let mut m = Vec::new();
                for _ in 0..n {
                    let k = item(b, pos, depth + 1)?;
                    let v = item(b, pos, depth + 1)?;
                    m.push((k, v));
                }
                Value::Map(m)
            }
            // A tag: the tagged item.
            6 => item(b, pos, depth + 1)?,
            _ => return err(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};

    #[test]
    fn the_android_app_signs_in_but_makes_no_passkeys() {
        let s = site();
        let cd = client_data("webauthn.get", b"0123456789abcdef", ANDROID_APP_ORIGIN);
        assert_eq!(
            client_data_challenge(&cd, "webauthn.get", &s),
            Ok(b"0123456789abcdef".to_vec())
        );
        let cd = client_data("webauthn.create", b"0123456789abcdef", ANDROID_APP_ORIGIN);
        assert_eq!(
            client_data_challenge(&cd, "webauthn.create", &s),
            Err(Refused::Check("origin"))
        );
        let other = "android:apk-key-hash:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let cd = client_data("webauthn.get", b"0123456789abcdef", other);
        assert_eq!(
            client_data_challenge(&cd, "webauthn.get", &s),
            Err(Refused::Check("origin"))
        );
        // The listed certificate is the origin's.
        let hex: String = ANDROID_CERT_SHA256.split(':').collect();
        let bytes: Vec<u8> = (0..32)
            .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
            .collect();
        assert_eq!(
            ANDROID_APP_ORIGIN,
            format!("android:apk-key-hash:{}", URL_SAFE_NO_PAD.encode(bytes))
        );
        let links: serde_json::Value = serde_json::from_str(&assetlinks_json()).unwrap();
        assert_eq!(links[0]["target"]["package_name"], ANDROID_PACKAGE);
    }

    fn site() -> Site {
        Site::from_public_url("https://opnterm.example.net").unwrap()
    }

    /// CBOR for a COSE EC2 key (ES256).
    fn cose_es256(point: &[u8]) -> Vec<u8> {
        let mut c = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        c.extend_from_slice(&point[1..33]);
        c.extend_from_slice(&[0x22, 0x58, 0x20]);
        c.extend_from_slice(&point[33..65]);
        c
    }

    fn auth_data_for(
        site: &Site,
        flags: u8,
        count: u32,
        attested: Option<(&[u8], &[u8])>,
    ) -> Vec<u8> {
        let mut a: Vec<u8> = Sha256::digest(site.rp_id.as_bytes()).to_vec();
        a.push(flags);
        a.extend_from_slice(&count.to_be_bytes());
        if let Some((id, key)) = attested {
            a.extend_from_slice(&[0u8; 16]);
            a.extend_from_slice(&(id.len() as u16).to_be_bytes());
            a.extend_from_slice(id);
            a.extend_from_slice(key);
        }
        a
    }

    fn client_data(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
        format!(
            r#"{{"type":"{kind}","challenge":"{}","origin":"{origin}","crossOrigin":false}}"#,
            URL_SAFE_NO_PAD.encode(challenge)
        )
        .into_bytes()
    }

    #[test]
    fn sites() {
        assert_eq!(
            Site::from_public_url("https://OpnTerm.Example.net:8443/prefix").unwrap(),
            Site {
                rp_id: "opnterm.example.net".into(),
                origin: "https://opnterm.example.net:8443".into(),
            }
        );
        assert!(Site::from_public_url("http://localhost:8740").is_some());
        assert!(Site::from_public_url("http://opnterm.lan").is_none());
        assert!(Site::from_public_url("https://192.168.1.5").is_none());
        assert!(Site::from_public_url("https://[::1]").is_none());
    }

    #[test]
    fn client_data_is_checked() {
        let s = site();
        let cd = client_data("webauthn.get", b"0123456789abcdef", &s.origin);
        assert_eq!(
            client_data_challenge(&cd, "webauthn.get", &s).unwrap(),
            b"0123456789abcdef"
        );
        assert!(client_data_challenge(&cd, "webauthn.create", &s).is_err());
        let other = client_data("webauthn.get", b"x", "https://evil.example");
        assert_eq!(
            client_data_challenge(&other, "webauthn.get", &s),
            Err(Refused::Check("origin"))
        );
        assert!(client_data_challenge(b"not json", "webauthn.get", &s).is_err());
    }

    #[test]
    fn es256_registration_and_sign_in() {
        let s = site();
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let cose = cose_es256(pair.public_key().as_ref());
        let id = [7u8; 20];
        let reg = auth_data_for(&s, UP | UV | AT, 0, Some((&id, &cose)));
        // The attestation object: {"fmt": "none", "attStmt": {}, "authData": reg}.
        let mut att = vec![0xa3, 0x63, b'f', b'm', b't', 0x64, b'n', b'o', b'n', b'e'];
        att.extend_from_slice(&[0x67, b'a', b't', b't', b'S', b't', b'm', b't', 0xa0]);
        att.extend_from_slice(&[0x68, b'a', b'u', b't', b'h', b'D', b'a', b't', b'a', 0x58]);
        att.push(reg.len() as u8);
        att.extend_from_slice(&reg);
        let got = attestation_auth_data(&att).unwrap();
        let parsed = auth_data(&got, &s).unwrap();
        let (cred, key) = parsed.attested.unwrap();
        assert_eq!(cred, id);
        assert_eq!(key, cose);
        let key = public_key(&key).unwrap();
        // Sign in.
        let ad = auth_data_for(&s, UP | UV, 0, None);
        let cd = client_data("webauthn.get", b"challenge-bytes!", &s.origin);
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cd));
        let sig = pair.sign(&rng, &msg).unwrap();
        assert_eq!(auth_data(&ad, &s).unwrap().sign_count, 0);
        verify(&key, &ad, &cd, sig.as_ref()).unwrap();
        // Another client data: refused.
        let cd2 = client_data("webauthn.get", b"another-challeng", &s.origin);
        assert!(verify(&key, &ad, &cd2, sig.as_ref()).is_err());
    }

    #[test]
    fn ed25519_sign_in() {
        let s = site();
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let mut cose = vec![0xa4, 0x01, 0x01, 0x03, 0x27, 0x20, 0x06, 0x21, 0x58, 0x20];
        cose.extend_from_slice(pair.public_key().as_ref());
        let key = public_key(&cose).unwrap();
        let ad = auth_data_for(&s, UP | UV, 5, None);
        let cd = client_data("webauthn.get", b"c", &s.origin);
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cd));
        let sig = pair.sign(&msg);
        verify(&key, &ad, &cd, sig.as_ref()).unwrap();
    }

    #[test]
    fn unverified_or_other_site_is_refused() {
        let s = site();
        let ad = auth_data_for(&s, UP, 0, None);
        assert_eq!(
            auth_data(&ad, &s).unwrap_err(),
            Refused::Check("user not verified")
        );
        let other = Site::from_public_url("https://other.example.net").unwrap();
        let ad = auth_data_for(&other, UP | UV, 0, None);
        assert_eq!(auth_data(&ad, &s).unwrap_err(), Refused::Check("site"));
        assert!(auth_data(&[0u8; 10], &s).is_err());
    }

    #[test]
    fn counters() {
        assert!(counter_ok(0, 0));
        assert!(counter_ok(0, 1));
        assert!(counter_ok(4, 5));
        assert!(!counter_ok(5, 5));
        assert!(!counter_ok(5, 0));
    }

    #[test]
    fn cbor_limits() {
        // A byte string longer than the input.
        assert!(cbor::decode(&[0x58, 0x40, 1, 2]).is_err());
        // Indefinite length.
        assert!(cbor::decode(&[0x5f]).is_err());
        // Too deep.
        assert!(cbor::decode(&[0x81; 20]).is_err());
        assert!(cbor::decode(&[]).is_err());
        assert_eq!(cbor::decode(&[0x20]).unwrap().0, cbor::Value::Int(-1));
        // An unsupported key type is refused.
        assert!(public_key(&[0xa2, 0x01, 0x02, 0x03, 0x38, 0x22]).is_err());
    }
}
