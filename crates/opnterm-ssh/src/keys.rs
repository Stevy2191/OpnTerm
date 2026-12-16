// SPDX-License-Identifier: GPL-3.0-or-later
//! Looks at a private key without using it (for "Import SSH config").

/// `Some(false)`: a private key OpnTerm can use as it is. `Some(true)`: a
/// private key protected by a passphrase. `None`: not a private key OpnTerm
/// can read (a public key, another file, an unsupported format).
pub fn key_needs_passphrase(text: &str) -> Option<bool> {
    match russh::keys::decode_secret_key(text, None) {
        Ok(_) => Some(false),
        Err(russh::keys::Error::KeyIsEncrypted) => Some(true),
        // PKCS#8 says so in its header rather than in an error.
        Err(_) if text.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----") => Some(true),
        Err(_) => None,
    }
}

/// Why a private key can't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyProblem {
    /// Protected by a passphrase, and none (or the wrong one) was given.
    NeedsPassphrase,
    WrongPassphrase,
    /// Not a private key OpnTerm can read.
    NotAKey,
}

/// The public key (`ssh-ed25519 AAAA… comment`) of a private key, checking
/// that it can be used with `passphrase`.
pub fn public_key_of(text: &str, passphrase: Option<&str>) -> Result<String, KeyProblem> {
    let passphrase = passphrase.filter(|p| !p.is_empty());
    match russh::keys::decode_secret_key(text, passphrase) {
        Ok(k) => k.public_key().to_openssh().map_err(|_| KeyProblem::NotAKey),
        Err(russh::keys::Error::KeyIsEncrypted) => Err(KeyProblem::NeedsPassphrase),
        Err(_) if passphrase.is_some() && key_needs_passphrase(text) == Some(true) => {
            Err(KeyProblem::WrongPassphrase)
        }
        Err(_) if text.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----") => {
            Err(KeyProblem::NeedsPassphrase)
        }
        Err(_) => Err(KeyProblem::NotAKey),
    }
}

/// The public key of an OpenSSH private key without its passphrase (the
/// public half is stored in the clear), for showing it.
pub fn public_key_shown(text: &str) -> Option<String> {
    if let Ok(k) = russh::keys::PrivateKey::from_openssh(text.trim()) {
        return k.public_key().to_openssh().ok();
    }
    public_key_of(text, None).ok()
}

/// A new Ed25519 key from 32 random bytes: (OpenSSH private key, public
/// key line). `comment` names it (`phone@opnterm`).
pub fn ed25519_from_seed(seed: &[u8; 32], comment: &str) -> Result<(String, String), String> {
    use russh::keys::ssh_key::{LineEnding, private::Ed25519Keypair};
    let mut key = russh::keys::PrivateKey::from(Ed25519Keypair::from_seed(seed));
    key.set_comment(comment);
    let private = key
        .to_openssh(LineEnding::LF)
        .map_err(|e| e.to_string())?
        .to_string();
    let public = key.public_key().to_openssh().map_err(|e| e.to_string())?;
    Ok((private, public))
}

/// The kinds of key [`generate_key`] makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyType {
    Ed25519,
    Rsa4096,
}

impl KeyType {
    pub fn label(self) -> &'static str {
        match self {
            KeyType::Ed25519 => "Ed25519",
            KeyType::Rsa4096 => "RSA 4096",
        }
    }
}

/// A key pair made by [`generate_key`].
#[derive(Clone, PartialEq, Eq)]
pub struct GeneratedKey {
    /// OpenSSH private key, encrypted when a passphrase was given. Never
    /// shown or copied: it goes into the vault.
    pub private_key: String,
    /// `ssh-ed25519 AAAA… comment`.
    pub public_key: String,
    /// "SHA256:k9Qe…2mWx" (see [`fingerprint_of`]).
    pub fingerprint: String,
}

impl std::fmt::Debug for GeneratedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeneratedKey")
            .field("private_key", &"***")
            .field("public_key", &self.public_key)
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

/// The operating system's random bytes (the browser's in wasm), for key
/// generation.
struct SysRng;

impl russh::keys::signature::rand_core::TryRng for SysRng {
    type Error = std::convert::Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut b = [0u8; 4];
        self.try_fill_bytes(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut b = [0u8; 8];
        self.try_fill_bytes(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        // No randomness is not a state to carry on from: a key made from
        // anything else would be guessable.
        getrandom::fill(dst).expect("the system has no source of randomness");
        Ok(())
    }
}
impl russh::keys::signature::rand_core::TryCryptoRng for SysRng {}

/// Makes a key pair on this device. `comment` names it in `authorized_keys`;
/// with a `passphrase` the private key is saved encrypted. RSA 4096 takes
/// seconds (much longer in an unoptimised build): run it off the UI path.
pub fn generate_key(
    kind: KeyType,
    comment: &str,
    passphrase: Option<&str>,
) -> Result<GeneratedKey, String> {
    use russh::keys::ssh_key::LineEnding;
    #[cfg(not(target_arch = "wasm32"))]
    use russh::keys::ssh_key::private::RsaKeypair;
    let mut rng = SysRng;
    let mut key = match kind {
        KeyType::Ed25519 => {
            russh::keys::PrivateKey::random(&mut rng, russh::keys::ssh_key::Algorithm::Ed25519)
        }
        // The web offers Ed25519 only: RSA 4096 freezes a browser tab for
        // seconds, and leaving it out keeps the web client small.
        #[cfg(not(target_arch = "wasm32"))]
        KeyType::Rsa4096 => RsaKeypair::random(&mut rng, 4096).map(russh::keys::PrivateKey::from),
        #[cfg(target_arch = "wasm32")]
        KeyType::Rsa4096 => {
            return Err("RSA keys are made in the desktop and phone apps".into());
        }
    }
    .map_err(|e| e.to_string())?;
    key.set_comment(comment.trim());
    let public_key = key.public_key().to_openssh().map_err(|e| e.to_string())?;
    let fingerprint = fingerprint_of(&public_key)?;
    let key = match passphrase.filter(|p| !p.is_empty()) {
        Some(p) => key.encrypt(&mut rng, p).map_err(|e| e.to_string())?,
        None => key,
    };
    let private_key = key
        .to_openssh(LineEnding::LF)
        .map_err(|e| e.to_string())?
        .to_string();
    Ok(GeneratedKey {
        private_key,
        public_key,
        fingerprint,
    })
}

/// The SHA256 fingerprint of a public key line, shortened as the Credentials
/// page shows it: "SHA256:k9Qe\u{2026}2mWx" (first and last four characters).
pub fn fingerprint_of(public_key: &str) -> Result<String, String> {
    use russh::keys::ssh_key::{HashAlg, PublicKey};
    let key = PublicKey::from_openssh(public_key.trim()).map_err(|e| e.to_string())?;
    let full = key.fingerprint(HashAlg::Sha256).to_string();
    let hash = full.strip_prefix("SHA256:").unwrap_or(&full);
    let chars: Vec<char> = hash.chars().collect();
    if chars.len() <= 8 {
        return Ok(full);
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    Ok(format!("SHA256:{head}\u{2026}{tail}"))
}

/// What the Credentials page shows about a stored private key (readable
/// without its passphrase: the public half is kept in the clear). `None`
/// when it is not an OpenSSH key it can read.
pub fn key_info(private_key: &str) -> Option<opnterm_core::credentials::KeyInfo> {
    use russh::keys::ssh_key::Algorithm;
    let public = russh::keys::PrivateKey::from_openssh(private_key.trim())
        .map(|k| k.public_key().clone())
        .ok()
        .or_else(|| {
            public_key_of(private_key, None)
                .ok()
                .and_then(|p| russh::keys::ssh_key::PublicKey::from_openssh(&p).ok())
        })?;
    let algorithm = match public.algorithm() {
        Algorithm::Ed25519 => "ED25519".to_string(),
        Algorithm::Rsa { .. } => match public.key_data().rsa() {
            Some(r) => format!("RSA {}", r.n().as_positive_bytes().map_or(0, bit_len)),
            None => "RSA".into(),
        },
        Algorithm::Ecdsa { .. } => "ECDSA".into(),
        Algorithm::Dsa => "DSA".into(),
        other => other.as_str().to_uppercase(),
    };
    let line = public.to_openssh().ok()?;
    Some(opnterm_core::credentials::KeyInfo {
        fingerprint: fingerprint_of(&line).ok()?,
        public_key: line,
        algorithm,
    })
}

/// The bit length of a big-endian positive integer.
fn bit_len(bytes: &[u8]) -> usize {
    let bytes = match bytes.iter().position(|b| *b != 0) {
        Some(i) => &bytes[i..],
        None => return 0,
    };
    bytes.len() * 8 - bytes[0].leading_zeros() as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn made_keys_read_back() {
        let (private, public) = ed25519_from_seed(&[7; 32], "phone@opnterm").unwrap();
        assert!(private.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----"));
        assert!(public.starts_with("ssh-ed25519 AAAA") && public.ends_with(" phone@opnterm"));
        assert_eq!(public_key_of(&private, None).unwrap(), public);
        assert_eq!(public_key_shown(&private).unwrap(), public);
        // The same seed makes the same key.
        assert_eq!(
            ed25519_from_seed(&[7; 32], "phone@opnterm").unwrap().1,
            public
        );
        assert_eq!(public_key_of(&public, None), Err(KeyProblem::NotAKey));
        assert_eq!(public_key_of("hello", None), Err(KeyProblem::NotAKey));
    }

    #[test]
    fn passphrases_are_checked() {
        use russh::keys::ssh_key::LineEnding;
        let (private, public) = ed25519_from_seed(&[9; 32], "x").unwrap();
        let key = russh::keys::PrivateKey::from_openssh(&private).unwrap();
        let mut rng = TestRng(1);
        let locked = key
            .encrypt(&mut rng, "secret")
            .unwrap()
            .to_openssh(LineEnding::LF)
            .unwrap()
            .to_string();
        assert_eq!(
            public_key_of(&locked, None),
            Err(KeyProblem::NeedsPassphrase)
        );
        assert_eq!(
            public_key_of(&locked, Some("nope")),
            Err(KeyProblem::WrongPassphrase)
        );
        assert_eq!(public_key_of(&locked, Some("secret")).unwrap(), public);
        // Shown without the passphrase (the clear copy has no comment).
        assert!(public.starts_with(&public_key_shown(&locked).unwrap()));
    }

    #[test]
    fn generated_ed25519_reads_back_and_differs_each_time() {
        let a = generate_key(KeyType::Ed25519, "me@host", None).unwrap();
        let b = generate_key(KeyType::Ed25519, "me@host", None).unwrap();
        assert_ne!(a.private_key, b.private_key);
        assert_ne!(a.public_key, b.public_key);
        assert!(a.public_key.starts_with("ssh-ed25519 AAAA") && a.public_key.ends_with(" me@host"));
        assert_eq!(public_key_of(&a.private_key, None).unwrap(), a.public_key);
        assert_eq!(fingerprint_of(&a.public_key).unwrap(), a.fingerprint);
        let info = key_info(&a.private_key).unwrap();
        assert_eq!(info.algorithm, "ED25519");
        assert_eq!(info.public_key, a.public_key);
        assert_eq!(info.fingerprint, a.fingerprint);
        assert!(!format!("{a:?}").contains("BEGIN"));
    }

    #[test]
    fn a_passphrase_encrypts_the_saved_key() {
        let k = generate_key(KeyType::Ed25519, "x", Some("s3cret")).unwrap();
        assert_eq!(
            public_key_of(&k.private_key, None),
            Err(KeyProblem::NeedsPassphrase)
        );
        assert_eq!(
            public_key_of(&k.private_key, Some("wrong")),
            Err(KeyProblem::WrongPassphrase)
        );
        assert_eq!(
            public_key_of(&k.private_key, Some("s3cret")).unwrap(),
            k.public_key
        );
        // The page can still show its fingerprint without the passphrase.
        assert_eq!(key_info(&k.private_key).unwrap().fingerprint, k.fingerprint);
        // An empty passphrase means none.
        let plain = generate_key(KeyType::Ed25519, "x", Some("")).unwrap();
        assert!(public_key_of(&plain.private_key, None).is_ok());
    }

    #[test]
    fn generated_rsa_4096_reads_back() {
        let k = generate_key(KeyType::Rsa4096, "rsa@host", None).unwrap();
        assert!(k.public_key.starts_with("ssh-rsa AAAA") && k.public_key.ends_with(" rsa@host"));
        assert_eq!(public_key_of(&k.private_key, None).unwrap(), k.public_key);
        assert_eq!(key_info(&k.private_key).unwrap().algorithm, "RSA 4096");
        let other = generate_key(KeyType::Rsa4096, "rsa@host", None).unwrap();
        assert_ne!(k.public_key, other.public_key);
    }

    #[test]
    fn fingerprints_are_sha256_and_shortened() {
        let (_, public) = ed25519_from_seed(&[7; 32], "c").unwrap();
        let f = fingerprint_of(&public).unwrap();
        assert!(f.starts_with("SHA256:") && f.contains('\u{2026}'), "{f}");
        let (head, tail) = f["SHA256:".len()..].split_once('\u{2026}').unwrap();
        assert_eq!((head.chars().count(), tail.chars().count()), (4, 4));
        assert!(fingerprint_of("nonsense").is_err());
        assert_eq!(key_info("hello"), None);
    }

    /// A predictable generator, for the test's encryption salt only.
    struct TestRng(u64);
    impl russh::keys::signature::rand_core::TryRng for TestRng {
        type Error = std::convert::Infallible;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            Ok(self.try_next_u64()? as u32)
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
            Ok(self.0)
        }
        fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
            for b in dst {
                *b = self.try_next_u64()? as u8;
            }
            Ok(())
        }
    }
    impl russh::keys::signature::rand_core::TryCryptoRng for TestRng {}
}
