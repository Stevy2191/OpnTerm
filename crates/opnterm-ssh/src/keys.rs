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
