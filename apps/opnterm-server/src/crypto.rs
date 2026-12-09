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
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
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

/// Length of a sealed account key (`opnterm_vault::SEALED_ACCOUNT_KEY_LEN`;
/// tests/recovery.rs checks they match).
pub const SEALED_LEN: usize = 72;

/// Keys derived from `OPNTERM_SECRET_KEY` with HKDF-SHA256.
pub struct ServerKeys {
    /// Seals TOTP secrets at rest.
    pub totp_seal: Zeroizing<[u8; 32]>,
    pub prelogin: Zeroizing<[u8; 32]>,
    pub access: Zeroizing<[u8; 32]>,
    /// Seals the backup key and the server's SFTP key at rest.
    pub backup_seal: Zeroizing<[u8; 32]>,
    /// Seals the switches' SNMP secrets at rest (discovery's topology).
    pub switch_seal: Zeroizing<[u8; 32]>,
    /// Seals the ntfy server's token or password at rest (#111).
    pub push_seal: Zeroizing<[u8; 32]>,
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
            backup_seal: sub(b"opnterm backup seal"),
            switch_seal: sub(b"opnterm switch seal"),
            push_seal: sub(b"opnterm push seal"),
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

    /// Deterministic decoy for the recovery start of an email without an
    /// account (or not enrolled): as long as a sealed account key, opened by
    /// no recovery key.
    pub fn fake_sealed(&self, normalized_email: &str) -> Vec<u8> {
        let mut out = vec![0u8; SEALED_LEN];
        Hkdf::<Sha256>::new(Some(b"opnterm recovery decoy"), self.prelogin.as_ref())
            .expand(normalized_email.as_bytes(), &mut out)
            .expect("72 bytes is a valid HKDF-SHA256 output length");
        out
    }

    /// As [`Self::fake_sealed`], for the code an admin made (admin
    /// recovery): another decoy, so the two never match.
    pub fn fake_handoff(&self, normalized_email: &str) -> Vec<u8> {
        let mut out = vec![0u8; SEALED_LEN];
        Hkdf::<Sha256>::new(Some(b"opnterm admin handoff decoy"), self.prelogin.as_ref())
            .expand(normalized_email.as_bytes(), &mut out)
            .expect("72 bytes is a valid HKDF-SHA256 output length");
        out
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

/// Callers allowed to queue per Argon2 permit before `rate_limited`.
const WAITERS_PER_PERMIT: usize = 8;

/// Argon2id hashing of auth keys, off the async runtime and bounded by a
/// semaphore so a flood of sign-ins can't starve it.
#[derive(Clone)]
pub struct AuthHasher {
    permits: Arc<Semaphore>,
    /// Callers currently queued for a permit.
    waiting: Arc<AtomicUsize>,
    max_waiters: usize,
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
        Self::with_limits(params, permits, permits * WAITERS_PER_PERMIT)
    }

    fn with_limits(params: Params, permits: usize, max_waiters: usize) -> AuthHasher {
        let dummy = hash_blocking(&params, &random_bytes::<32>()).expect("argon2 works");
        AuthHasher {
            permits: Arc::new(Semaphore::new(permits)),
            waiting: Arc::new(AtomicUsize::new(0)),
            max_waiters,
            params,
            dummy: dummy.into(),
        }
    }

    #[cfg(test)]
    fn waiting(&self) -> usize {
        self.waiting.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    fn available_permits(&self) -> usize {
        self.permits.available_permits()
    }

    /// PHC string of Argon2id(auth key, random 16-byte salt).
    pub async fn hash(&self, auth_key: Zeroizing<Vec<u8>>) -> Result<String, AppError> {
        let permit = self.permit().await?;
        let params = self.params.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            hash_blocking(&params, &auth_key)
        })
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
        let permit = self.permit().await?;
        let (hash, real) = match phc {
            Some(h) => (h, true),
            None => (self.dummy.to_string(), false),
        };
        let ok = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            Argon2::default()
                .verify_password(&auth_key, hash.as_str())
                .is_ok()
        })
        .await
        .map_err(AppError::internal)?;
        Ok(ok && real)
    }

    /// Raw Argon2id(input, salt) (32 bytes) for each input, with the same
    /// parameters as the auth hash, under one permit. Used for recovery codes:
    /// one user's codes share a salt, so checking a typed code costs a single
    /// Argon2 run however many codes are stored.
    pub async fn derive_many(
        &self,
        inputs: Vec<Zeroizing<Vec<u8>>>,
        salt: [u8; 16],
    ) -> Result<Vec<Zeroizing<[u8; 32]>>, AppError> {
        let permit = self.permit().await?;
        let params = self.params.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
            inputs
                .iter()
                .map(|input| {
                    let mut out = Zeroizing::new([0u8; 32]);
                    argon
                        .hash_password_into(input, &salt, out.as_mut())
                        .map_err(AppError::internal)?;
                    Ok(out)
                })
                .collect()
        })
        .await
        .map_err(AppError::internal)?
    }

    /// An owned permit, to be moved into the blocking task so it is held for
    /// as long as Argon2 runs, even if the caller's future is dropped. Refuses
    /// with `rate_limited` instead of queueing past `max_waiters`.
    async fn permit(&self) -> Result<OwnedSemaphorePermit, AppError> {
        if let Ok(p) = self.permits.clone().try_acquire_owned() {
            return Ok(p);
        }
        let queued = self.waiting.fetch_add(1, Ordering::SeqCst);
        let _waiter = WaitGuard(&self.waiting);
        if queued >= self.max_waiters {
            return Err(AppError::RateLimited(1));
        }
        self.permits
            .clone()
            .acquire_owned()
            .await
            .map_err(AppError::internal)
    }
}

/// Decrements the waiter count when the caller stops waiting (got a permit,
/// was refused, or its future was dropped).
struct WaitGuard<'a>(&'a AtomicUsize);

impl Drop for WaitGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// [`AuthHasher::hash`] outside the server (the admin commands): the same
/// parameters, on this thread.
pub fn hash_auth_key(key: &[u8]) -> Result<String, AppError> {
    let params = Params::new(AUTH_M_KIB, AUTH_T, AUTH_P, Some(32)).expect("valid params");
    hash_blocking(&params, key)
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
        assert_ne!(*k1.backup_seal, *k1.totp_seal);
        assert_ne!(*k1.backup_seal, *k1.access);
        assert_ne!(*k1.switch_seal, *k1.backup_seal);
        assert_ne!(*k1.switch_seal, *k1.totp_seal);
        assert_ne!(*k1.push_seal, *k1.switch_seal);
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
    async fn derive_many_is_deterministic_per_salt() {
        let h = AuthHasher::new();
        let input = |s: &str| Zeroizing::new(s.as_bytes().to_vec());
        let a = h
            .derive_many(vec![input("AAAAABBBBB"), input("CCCCCDDDDD")], [1; 16])
            .await
            .unwrap();
        let b = h
            .derive_many(vec![input("AAAAABBBBB")], [1; 16])
            .await
            .unwrap();
        let c = h
            .derive_many(vec![input("AAAAABBBBB")], [2; 16])
            .await
            .unwrap();
        assert_eq!(a.len(), 2);
        assert_eq!(*a[0], *b[0]);
        assert_ne!(*a[0], *a[1]);
        assert_ne!(*a[0], *c[0]);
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

    /// Slow enough (a few hundred ms) to observe a verify mid-flight.
    fn slow_hasher(permits: usize, waiters: usize) -> AuthHasher {
        let params = Params::new(AUTH_M_KIB, 20, 1, Some(32)).unwrap();
        AuthHasher::with_limits(params, permits, waiters)
    }

    async fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !f() {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropped_verify_keeps_permit_until_work_ends() {
        let h = slow_hasher(1, 8);
        let h2 = h.clone();
        let task = tokio::spawn(async move { h2.verify(Zeroizing::new(vec![1; 32]), None).await });
        wait_until("permit taken", || h.available_permits() == 0).await;
        // The client disconnects: the handler future is dropped mid-flight.
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(
            h.available_permits(),
            0,
            "the permit must stay held while Argon2 still runs"
        );
        wait_until("permit returned", || h.available_permits() == 1).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn too_many_waiters_rate_limited() {
        let h = slow_hasher(1, 1);
        let key = || Zeroizing::new(vec![1u8; 32]);
        let (ha, hb) = (h.clone(), h.clone());
        let a = tokio::spawn(async move { ha.verify(key(), None).await });
        wait_until("first holds the permit", || h.available_permits() == 0).await;
        let b = tokio::spawn(async move { hb.verify(key(), None).await });
        wait_until("second is queued", || h.waiting() == 1).await;
        match h.verify(key(), None).await {
            Err(AppError::RateLimited(1)) => {}
            other => panic!("expected rate_limited, got {other:?}"),
        }
        assert!(!a.await.unwrap().unwrap());
        assert!(!b.await.unwrap().unwrap());
        assert_eq!(h.waiting(), 0);
        assert_eq!(h.available_permits(), 1);
    }
}
