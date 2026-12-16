// SPDX-License-Identifier: GPL-3.0-or-later
//! SSH keys on the phone: make a new one, or check one pasted or picked,
//! to save with a host instead of a password.

use opnterm_ssh::keys::{KeyProblem, KeyType, public_key_of};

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
    let comment = match comment.trim() {
        "" => "phone@opnterm",
        c => c,
    };
    let k = opnterm_ssh::keys::generate_key(KeyType::Ed25519, comment, None)
        .map_err(MobileError::Invalid)?;
    Ok(NewSshKey {
        private_key: k.private_key,
        public_key: k.public_key,
    })
}

/// The key types "Generate new key" offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum KeyKind {
    Ed25519,
    Rsa4096,
}

impl KeyKind {
    fn core(self) -> KeyType {
        match self {
            KeyKind::Ed25519 => KeyType::Ed25519,
            KeyKind::Rsa4096 => KeyType::Rsa4096,
        }
    }
}

/// A key made on the phone by [`generate_key`].
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct GeneratedKey {
    /// OpenSSH private key, encrypted when a passphrase was given. It goes
    /// into the credential; never show or copy it.
    pub private_key: String,
    /// `ssh-ed25519 AAAA… comment`.
    pub public_key: String,
    /// "SHA256:k9Qe\u{2026}2mWx".
    pub fingerprint: String,
}

impl std::fmt::Debug for GeneratedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeneratedKey")
            .field("public_key", &self.public_key)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// Makes a key pair for the Credentials page: Ed25519 or RSA 4096, with an
/// optional passphrase that encrypts the private key. RSA 4096 takes
/// seconds: call it off the main thread.
#[uniffi::export]
pub fn generate_key(
    kind: KeyKind,
    comment: String,
    passphrase: Option<String>,
) -> Result<GeneratedKey, MobileError> {
    let k = opnterm_ssh::keys::generate_key(kind.core(), &comment, passphrase.as_deref())
        .map_err(MobileError::Invalid)?;
    Ok(GeneratedKey {
        private_key: k.private_key,
        public_key: k.public_key,
        fingerprint: k.fingerprint,
    })
}

/// "SHA256:k9Qe\u{2026}2mWx" for a public key line.
#[uniffi::export]
pub fn ssh_fingerprint(public_key: String) -> Result<String, MobileError> {
    opnterm_ssh::keys::fingerprint_of(&public_key).map_err(MobileError::Invalid)
}

/// The `sh` command that installs a public key on a host (run it with the
/// host's own credential, then read the reply with [`install_result`]).
#[uniffi::export]
pub fn install_command(public_key: String) -> String {
    opnterm_core::credentials::install_command(&public_key)
}

/// What installing a key did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum InstallOutcome {
    Added,
    AlreadyThere,
}

/// Reads the reply of [`install_command`]; the error is the host's message
/// on one line.
#[uniffi::export]
pub fn install_result(
    status: Option<u32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
) -> Result<InstallOutcome, MobileError> {
    use opnterm_core::credentials::InstallOutcome as O;
    match opnterm_core::credentials::install_result(status, &stdout, &stderr) {
        Ok(O::Added) => Ok(InstallOutcome::Added),
        Ok(O::AlreadyThere) => Ok(InstallOutcome::AlreadyThere),
        Err(m) => Err(MobileError::Invalid(m)),
    }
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

    #[test]
    fn generate_key_makes_checkable_keys_with_a_fingerprint() {
        let k = generate_key(KeyKind::Ed25519, "me@phone".into(), Some("pw".into())).unwrap();
        assert!(k.public_key.ends_with(" me@phone"));
        assert!(check_ssh_key(k.private_key.clone(), None).is_err());
        assert_eq!(
            check_ssh_key(k.private_key.clone(), Some("pw".into())).unwrap(),
            k.public_key
        );
        assert_eq!(
            ssh_fingerprint(k.public_key.clone()).unwrap(),
            k.fingerprint
        );
        assert!(!format!("{k:?}").contains("BEGIN"));
    }

    #[test]
    fn install_helpers_are_exposed() {
        assert!(install_command("ssh-ed25519 AAAA x".into()).starts_with("sh -c '"));
        assert_eq!(
            install_result(Some(0), b"present\n".to_vec(), vec![]).unwrap(),
            InstallOutcome::AlreadyThere
        );
        let e = install_result(Some(1), vec![], b"denied\n".to_vec()).unwrap_err();
        assert_eq!(e.to_string(), "denied");
    }
}
