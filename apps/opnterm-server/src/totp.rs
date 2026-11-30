// SPDX-License-Identifier: AGPL-3.0-or-later
//! TOTP (RFC 6238: SHA-1, 6 digits, 30 s, ±1 step), the sealed secret at
//! rest, and recovery codes.

use crate::crypto::random_bytes;
use crate::error::AppError;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use opnterm_proto::TotpSetupResponse;
use totp_rs::{Algorithm, Builder, Totp};
use zeroize::Zeroizing;

pub const ISSUER: &str = "OpnTerm";
pub const SECRET_LEN: usize = 20;
pub const RECOVERY_CODES: usize = 10;
const DIGITS: usize = 6;
const STEP: u64 = 30;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
/// Crockford base32: no I, L, O or U.
const RECOVERY_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const RECOVERY_LEN: usize = 10;

pub fn new_secret() -> Zeroizing<[u8; SECRET_LEN]> {
    Zeroizing::new(random_bytes::<SECRET_LEN>())
}

fn build(secret: &[u8], email: &str) -> Result<Totp, AppError> {
    // The otpauth label can't hold a ':' (legal in an email's local part).
    let account = email.replace(':', "_");
    Builder::new()
        .with_algorithm(Algorithm::SHA1)
        .with_digits(DIGITS as u8)
        .with_skew(1)
        .with_step_duration(STEP)
        .with_secret(secret.to_vec())
        .with_issuer(Some(ISSUER))
        .with_account_name(account)
        .build()
        .map_err(AppError::internal)
}

/// What the app shows as a QR code / for manual entry.
pub fn setup_response(secret: &[u8], email: &str) -> Result<TotpSetupResponse, AppError> {
    let totp = build(secret, email)?;
    Ok(TotpSetupResponse {
        secret_base32: totp.secret().to_base32(),
        otpauth_url: totp.to_url().map_err(AppError::internal)?,
    })
}

/// True if the input looks like a TOTP code (6 digits; spaces ignored)
/// rather than a recovery code.
pub fn is_totp_code(code: &str) -> bool {
    let digits: Vec<char> = code.chars().filter(|c| !c.is_whitespace()).collect();
    digits.len() == DIGITS && digits.iter().all(char::is_ascii_digit)
}

/// The time step matched by `code` at `now` (±1 step), if it is newer than
/// `last_step` (replay protection). The comparison is constant time.
pub fn check(secret: &[u8], code: &str, last_step: Option<i64>, now: i64) -> Option<i64> {
    if !is_totp_code(code) {
        return None;
    }
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    // No issuer/account needed to check.
    let totp = Builder::new()
        .with_secret(secret.to_vec())
        .with_skew(1)
        .with_step_duration(STEP)
        .build()
        .ok()?;
    let step = totp.check(&code, u64::try_from(now).ok()?)? as i64;
    match last_step {
        Some(last) if step <= last => None,
        _ => Some(step),
    }
}

/// XChaCha20-Poly1305 with the server's TOTP subkey; AAD is the user id, so
/// a sealed secret can't be moved to another account. `nonce(24) || ct+tag`.
pub fn seal(key: &[u8; 32], uid: &str, secret: &[u8]) -> Vec<u8> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce_bytes = random_bytes::<NONCE_LEN>();
    let nonce = XNonce::try_from(&nonce_bytes[..]).expect("24-byte nonce");
    let ct = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: secret,
                aad: uid.as_bytes(),
            },
        )
        .expect("XChaCha20Poly1305 encryption cannot fail for in-memory input");
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    out
}

pub fn unseal(key: &[u8; 32], uid: &str, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, AppError> {
    if sealed.len() < NONCE_LEN + TAG_LEN {
        return Err(AppError::internal("sealed TOTP secret is malformed"));
    }
    let (nonce, ct) = sealed.split_at(NONCE_LEN);
    let nonce = XNonce::try_from(nonce).map_err(|_| AppError::internal("bad nonce"))?;
    XChaCha20Poly1305::new(key.into())
        .decrypt(
            &nonce,
            Payload {
                msg: ct,
                aad: uid.as_bytes(),
            },
        )
        .map(Zeroizing::new)
        // Wrong OPNTERM_SECRET_KEY or a tampered row.
        .map_err(|_| AppError::internal("cannot unseal TOTP secret"))
}

/// New recovery codes as shown to the user: `xxxxx-xxxxx`, 50 random bits each.
pub fn new_recovery_codes() -> Vec<Zeroizing<String>> {
    (0..RECOVERY_CODES)
        .map(|_| {
            let bytes = Zeroizing::new(random_bytes::<RECOVERY_LEN>());
            let mut s = Zeroizing::new(String::with_capacity(RECOVERY_LEN + 1));
            for (i, b) in bytes.iter().enumerate() {
                if i == RECOVERY_LEN / 2 {
                    s.push('-');
                }
                // 32 symbols: 5 bits of each byte, uniform.
                let ch = RECOVERY_ALPHABET[(b & 31) as usize] as char;
                s.push(ch.to_ascii_lowercase());
            }
            s
        })
        .collect()
}

/// Canonical form of a typed recovery code (10 upper-case symbols; dashes,
/// spaces and case ignored, I/L read as 1 and O as 0), or `None` if it can't
/// be one.
pub fn normalize_recovery(code: &str) -> Option<Zeroizing<String>> {
    let mut out = Zeroizing::new(String::with_capacity(RECOVERY_LEN));
    for c in code.chars() {
        if c == '-' || c.is_whitespace() {
            continue;
        }
        let c = match c.to_ascii_uppercase() {
            'I' | 'L' => '1',
            'O' => '0',
            c => c,
        };
        if !c.is_ascii() || !RECOVERY_ALPHABET.contains(&(c as u8)) || out.len() >= RECOVERY_LEN {
            return None;
        }
        out.push(c);
    }
    (out.len() == RECOVERY_LEN).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_roundtrip_bound_to_user_and_key() {
        let key = [7u8; 32];
        let secret = new_secret();
        let a = seal(&key, "user-a", secret.as_ref());
        let b = seal(&key, "user-a", secret.as_ref());
        assert_ne!(a, b, "random nonce");
        assert_eq!(a.len(), NONCE_LEN + SECRET_LEN + TAG_LEN);
        assert!(!a.windows(SECRET_LEN).any(|w| w == secret.as_ref()));
        assert_eq!(
            unseal(&key, "user-a", &a).unwrap().as_slice(),
            secret.as_ref()
        );
        assert!(unseal(&key, "user-b", &a).is_err(), "AAD binds the user");
        assert!(unseal(&[8u8; 32], "user-a", &a).is_err());
        let mut t = a.clone();
        *t.last_mut().unwrap() ^= 1;
        assert!(unseal(&key, "user-a", &t).is_err());
        assert!(unseal(&key, "user-a", &a[..30]).is_err());
    }

    #[test]
    fn check_window_and_replay() {
        // RFC 6238 appendix B, SHA-1 secret, truncated to 6 digits.
        let secret = b"12345678901234567890";
        assert_eq!(check(secret, "287082", None, 59), Some(1));
        assert_eq!(check(secret, "287 082", None, 59), Some(1));
        assert_eq!(check(secret, "287082", Some(0), 59), Some(1));
        assert_eq!(check(secret, "287082", Some(1), 59), None, "replay");
        // ±1 step.
        assert_eq!(check(secret, "287082", None, 59 + 30), Some(1));
        assert_eq!(check(secret, "287082", None, 59 + 60), None);
        assert_eq!(check(secret, "081804", None, 1111111109), Some(37037036));
        assert_eq!(check(secret, "081805", None, 1111111109), None);
        assert_eq!(check(secret, "28708", None, 59), None);
        assert_eq!(check(secret, "2870822", None, 59), None);
        assert_eq!(check(secret, "abcdef", None, 59), None);
    }

    #[test]
    fn setup_url() {
        let secret = [0u8; 20];
        let r = setup_response(&secret, "a:b@example.com").unwrap();
        assert_eq!(r.secret_base32, "A".repeat(32));
        assert_eq!(
            r.otpauth_url,
            format!(
                "otpauth://totp/OpnTerm:a_b%40example.com?secret={}&issuer=OpnTerm",
                "A".repeat(32)
            )
        );
    }

    #[test]
    fn recovery_codes_format_and_normalize() {
        let codes = new_recovery_codes();
        assert_eq!(codes.len(), 10);
        for c in &codes {
            assert_eq!(c.len(), 11);
            assert_eq!(&c[5..6], "-");
            let n = normalize_recovery(c).unwrap();
            assert_eq!(n.len(), 10);
            assert_eq!(*n, c.replace('-', "").to_uppercase());
            assert_eq!(
                normalize_recovery(&c.to_uppercase().replace('-', " ")).unwrap(),
                n
            );
        }
        assert_eq!(*normalize_recovery("abcde-fghjk").unwrap(), "ABCDEFGHJK");
        assert_eq!(*normalize_recovery("iloOo-00000").unwrap(), "1100000000");
        assert!(normalize_recovery("abcde-fghj").is_none());
        assert!(normalize_recovery("abcde-fghjkm").is_none());
        assert!(normalize_recovery("abcde-fghju").is_none(), "U is not used");
        assert!(normalize_recovery("abcdé-fghjk").is_none());
        assert!(!is_totp_code("abcde-fghjk"));
        assert!(is_totp_code("123456"));
        assert!(is_totp_code(" 123 456 "));
        assert!(!is_totp_code("12345"));
    }
}
