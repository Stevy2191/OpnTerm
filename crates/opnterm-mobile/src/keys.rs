// SPDX-License-Identifier: GPL-3.0-or-later
//! SSH keys on the phone: make a new one, or check one pasted or picked,
//! to save with a host instead of a password.

use opnterm_ssh::keys::{KeyProblem, ed25519_from_seed, public_key_of};

use crate::error::MobileError;

/// A new key pair.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NewSshKey {
    /// OpenSSH private key, saved with the host (in the vault).
    pub private_key: String,
    /// `ssh-ed25519 AAAA… comment`: add it to the host's
    /// `~/.ssh/authorized_keys`.
    pub public_key: String,
}

pub(crate) fn key_error(p: KeyProblem) -> MobileError {
    MobileError::Invalid(
        match p {
            KeyProblem::NeedsPassphrase => "This key is protected by a passphrase: enter it.",
            KeyProblem::WrongPassphrase => "That passphrase doesn't open the key.",
            KeyProblem::NotAKey => {
                "That isn't a private key OpnTerm can read (OpenSSH, PEM or PKCS#8)."
            }
        }
        .into(),
    )
}

/// Makes an Ed25519 key. `comment` names it in `authorized_keys`
/// ("phone@opnterm" when empty).
#[uniffi::export]
pub fn generate_ssh_key(comment: String) -> Result<NewSshKey, MobileError> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed)
        .map_err(|e| MobileError::Invalid(format!("No randomness for a key: {e}")))?;
    let comment = match comment.trim() {
        "" => "phone@opnterm",
        c => c,
    };
    let (private_key, public_key) =
        ed25519_from_seed(&seed, comment).map_err(MobileError::Invalid)?;
    seed.fill(0);
    Ok(NewSshKey {
        private_key,
        public_key,
    })
}

/// Checks a private key (and its passphrase); returns its public key.
#[uniffi::export]
pub fn check_ssh_key(
    private_key: String,
    passphrase: Option<String>,
) -> Result<String, MobileError> {
    public_key_of(private_key.trim(), passphrase.as_deref()).map_err(key_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_key_checks_out_and_each_is_different() {
        let a = generate_ssh_key(String::new()).unwrap();
        let b = generate_ssh_key("me@phone".into()).unwrap();
        assert_ne!(a.private_key, b.private_key);
        assert!(a.public_key.ends_with(" phone@opnterm"));
        assert!(b.public_key.ends_with(" me@phone"));
        assert_eq!(check_ssh_key(a.private_key, None).unwrap(), a.public_key);
        let e = check_ssh_key(b.public_key, None).unwrap_err();
        assert!(e.to_string().contains("isn't a private key OpnTerm"), "{e}");
    }
}
