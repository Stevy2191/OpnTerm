// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tokens, server subkeys, access tokens and the auth-key hash.

use crate::error::AppError;
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

type HmacSha256 = Hmac<Sha256>;

/// Access token lifetime in seconds.
pub const ACCESS_TTL: u64 = 15 * 60;

/// Server-side Argon2id parameters for the auth hash (OWASP: m=19 MiB, t=2, p=1).
pub const AUTH_M_KIB: u32 = 19456;
pub const AUTH_T: u32 = 2;
pub const AUTH_P: u32 = 1;

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("the OS random number generator failed");
    b
}

/// A new 256-bit token as URL-safe base64 without padding (43 characters).
pub fn new_token() -> String {
    URL_SAFE_NO_PAD.encode(random_bytes::<32>())
}

/// Tokens are high-entropy, so a fast hash is enough; only the hash is stored.
pub fn hash_token(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// Keys derived from `OPNTERM_SECRET_KEY` with HKDF-SHA256.
pub struct ServerKeys {
    /// Seals TOTP secrets at rest (used from step 4 on).
    #[allow(dead_code)]
    pub totp_seal: Zeroizing<[u8; 32]>,
    pub prelogin: Zeroizing<[u8; 32]>,
    pub access: Zeroizing<[u8; 32]>,
}

impl ServerKeys {
    pub fn derive(secret: &[u8]) -> ServerKeys {
        let hk = Hkdf::<Sha256>::new(None, secret);
        let sub = |info: &[u8]| {
            let mut out = Zeroizing::new([0u8; 32]);
            hk.expand(info, out.as_mut())
                .expect("32 bytes is a valid HKDF-SHA256 output length");
            out
        };
        ServerKeys {
            totp_seal: sub(b"opnterm totp seal"),
            prelogin: sub(b"opnterm prelogin"),
            access: sub(b"opnterm access token"),
        }
    }

    /// Deterministic fake salt for an email without an account.
    pub fn fake_salt(&self, normalized_email: &str) -> [u8; 16] {
        let mut mac = <HmacSha256 as KeyInit>::new_from_slice(self.prelogin.as_ref())
            .expect("HMAC accepts any key length");
        mac.update(normalized_email.as_bytes());
        let out = mac.finalize().into_bytes();
        out[..16].try_into().expect("16 of 32 bytes")
    }

    pub fn sign_access(&self, claims: &AccessClaims) -> String {
        let json = serde_json::to_vec(claims).expect("claims serialize");
        let payload = URL_SAFE_NO_PAD.encode(json);
        let mac = self.access_mac(payload.as_bytes()).finalize().into_bytes();
        format!("v1.{payload}.{}", URL_SAFE_NO_PAD.encode(mac))
    }

    /// Checks the MAC (constant time) and expiry. The caller still has to check
    /// that the session exists and the user is not disabled.
    pub fn verify_access(&self, token: &str, now: i64) -> Option<AccessClaims> {
        let rest = token.strip_prefix("v1.")?;
        let (payload, mac) = rest.split_once('.')?;
        let mac = URL_SAFE_NO_PAD.decode(mac).ok()?;
        self.access_mac(payload.as_bytes())
            .verify_slice(&mac)
            .ok()?;
        let claims: AccessClaims =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
        (claims.exp > now).then_some(claims)
    }

    fn access_mac(&self, payload: &[u8]) -> HmacSha256 {
        let mut mac = <HmacSha256 as KeyInit>::new_from_slice(self.access.as_ref())
            .expect("HMAC accepts any key length");
        mac.update(payload);
        mac
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessClaims {
    pub sid: String,
    pub uid: String,
    pub exp: i64,
}

/// Argon2id hashing of auth keys, off the async runtime and bounded by a
/// semaphore so a flood of sign-ins can't starve it.
#[derive(Clone)]
pub struct AuthHasher {
    permits: Arc<Semaphore>,
    params: Params,
    /// Verified against when the email is unknown, so timing doesn't reveal it.
    dummy: Arc<str>,
}

impl AuthHasher {
    pub fn new() -> AuthHasher {
        let params = Params::new(AUTH_M_KIB, AUTH_T, AUTH_P, Some(32)).expect("valid params");
        let permits = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        let dummy = hash_blocking(&params, &random_bytes::<32>()).expect("argon2 works");
        AuthHasher {
            permits: Arc::new(Semaphore::new(permits)),
            params,
            dummy: dummy.into(),
        }
    }

    /// PHC string of Argon2id(auth key, random 16-byte salt).
    pub async fn hash(&self, auth_key: Zeroizing<Vec<u8>>) -> Result<String, AppError> {
        let _permit = self.permits.acquire().await.map_err(AppError::internal)?;
        let params = self.params.clone();
        tokio::task::spawn_blocking(move || hash_blocking(&params, &auth_key))
            .await
            .map_err(AppError::internal)?
    }

    /// True only if `phc` is `Some` and matches. With `None` a dummy hash is
    /// verified so both paths cost the same.
    pub async fn verify(
        &self,
        auth_key: Zeroizing<Vec<u8>>,
        phc: Option<String>,
    ) -> Result<bool, AppError> {
        let _permit = self.permits.acquire().await.map_err(AppError::internal)?;
        let (hash, real) = match phc {
            Some(h) => (h, true),
            None => (self.dummy.to_string(), false),
        };
        let ok = tokio::task::spawn_blocking(move || {
            Argon2::default()
                .verify_password(&auth_key, hash.as_str())
                .is_ok()
        })
        .await
        .map_err(AppError::internal)?;
        Ok(ok && real)
    }
}

fn hash_blocking(params: &Params, key: &[u8]) -> Result<String, AppError> {
    let salt = random_bytes::<16>();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params.clone())
        .hash_password_with_salt(key, &salt)
        .map(|h| h.to_string())
        .map_err(AppError::internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_256_bit() {
        let a = new_token();
        assert_eq!(a.len(), 43);
        assert_eq!(URL_SAFE_NO_PAD.decode(&a).unwrap().len(), 32);
        assert_ne!(a, new_token());
        assert_eq!(hash_token(&a), hash_token(&a));
        assert_ne!(hash_token(&a), hash_token(&new_token()));
    }

    #[test]
    fn subkeys_differ_and_are_deterministic() {
        let k1 = ServerKeys::derive(&[7; 32]);
        let k2 = ServerKeys::derive(&[7; 32]);
        assert_eq!(*k1.access, *k2.access);
        assert_ne!(*k1.access, *k1.prelogin);
        assert_ne!(*k1.totp_seal, *k1.prelogin);
        assert_eq!(k1.fake_salt("a@b.c"), k2.fake_salt("a@b.c"));
        assert_ne!(k1.fake_salt("a@b.c"), k1.fake_salt("a@b.d"));
        assert_ne!(
            k1.fake_salt("a@b.c"),
            ServerKeys::derive(&[8; 32]).fake_salt("a@b.c")
        );
    }

    #[test]
    fn access_token_sign_verify() {
        let k = ServerKeys::derive(&[1; 32]);
        let c = AccessClaims {
            sid: "s".into(),
            uid: "u".into(),
            exp: 1000,
        };
        let t = k.sign_access(&c);
        assert!(t.starts_with("v1."));
        assert_eq!(k.verify_access(&t, 999), Some(c.clone()));
        assert_eq!(k.verify_access(&t, 1000), None, "expired");
        assert_eq!(ServerKeys::derive(&[2; 32]).verify_access(&t, 0), None);
        // Tampered payload with the old MAC.
        let forged = AccessClaims {
            exp: 99999,
            ..c.clone()
        };
        let mac = t.rsplit('.').next().unwrap();
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&forged).unwrap());
        assert_eq!(k.verify_access(&format!("v1.{payload}.{mac}"), 0), None);
        for bad in ["", "v1.", "v1..", "v2.a.b", "v1.a", &format!("{t}A")] {
            assert_eq!(k.verify_access(bad, 0), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn auth_hash_roundtrip() {
        let h = AuthHasher::new();
        let key = || Zeroizing::new(vec![9u8; 32]);
        let phc = h.hash(key()).await.unwrap();
        assert!(phc.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{phc}");
        assert!(h.verify(key(), Some(phc.clone())).await.unwrap());
        assert!(
            !h.verify(Zeroizing::new(vec![8u8; 32]), Some(phc))
                .await
                .unwrap()
        );
        assert!(!h.verify(key(), None).await.unwrap());
        assert_ne!(h.hash(key()).await.unwrap(), h.hash(key()).await.unwrap());
    }
}
