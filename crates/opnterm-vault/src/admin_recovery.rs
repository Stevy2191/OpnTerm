// SPDX-License-Identifier: GPL-3.0-or-later
//! Admin account recovery: a server's admins can restore the access of an
//! account whose owner lost both the master password and the recovery key.
//! Off unless an admin turns it on, and every account is told before its
//! client takes part.
//!
//! - Turning it on makes the server's **recovery key pair** (X25519) on the
//!   admin's device. The server keeps the public key and, for each admin, the
//!   private key sealed to that admin's own key pair (an [`AdminIdentity`],
//!   whose private half is sealed by the admin's account key). Admins who
//!   hold it grant it to the others from their own devices.
//! - Each account's client seals the **account key** to the public key
//!   (bound to the account's id) after telling its owner: the escrow.
//! - To restore access, an admin's device opens the escrow and seals the
//!   account key again under a fresh one-time [`RecoveryKey`], exactly as the
//!   personal recovery key seals it (`by_recovery`): the owner types that
//!   code in "Forgot master password" and sets a new password.
//!
//! The server never holds a private key or an account key in the clear.
//! Sealing to a public key: an ephemeral X25519 key, HKDF-SHA256 over the
//! shared secret (salted with both public keys), XChaCha20-Poly1305.
use crate::{
    UnlockedVault, VaultError,
    aead::{open, seal},
    header::ACCOUNT_KEY_AAD,
    kdf::Key32,
    recovery::RecoveryKey,
};
use chacha20poly1305::aead::Generate;
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

const BOX_INFO: &[u8] = b"opnterm admin recovery box v1";
pub(crate) const IDENTITY_AAD: &[u8] = b"opnterm admin identity v1";
const GRANT_AAD: &[u8] = b"opnterm admin recovery key v1";
const ESCROW_AAD: &[u8] = b"opnterm admin recovery escrow v1";

/// An ephemeral public key, then a sealed 32-byte key.
pub const BOXED_KEY_LEN: usize = 32 + 24 + 32 + 16;
/// The private key of an identity sealed by the account key.
pub const SEALED_IDENTITY_LEN: usize = 24 + 32 + 16;

/// An X25519 key pair: the server's recovery key pair, or an admin's
/// identity. Not `Clone`; redacted `Debug`.
pub struct KeyPair(StaticSecret);

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyPair(<redacted>)")
    }
}

impl KeyPair {
    pub fn generate() -> Self {
        let bytes = Zeroizing::new(<[u8; 32]>::generate());
        Self(StaticSecret::from(*bytes))
    }

    pub fn public(&self) -> [u8; 32] {
        PublicKey::from(&self.0).to_bytes()
    }

    pub(crate) fn from_secret(bytes: &[u8]) -> Result<Self, VaultError> {
        let b: Zeroizing<[u8; 32]> =
            Zeroizing::new(bytes.try_into().map_err(|_| VaultError::Malformed)?);
        Ok(Self(StaticSecret::from(*b)))
    }

    /// For opening what a server sealed to it (a shared workspace's key).
    pub fn secret(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }

    /// Opens what [`seal_to`] sealed to this pair's public key.
    fn open(&self, aad: &[u8], boxed: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        self.open_with(BOX_INFO, aad, boxed)
    }

    /// Opens what [`seal_to_with`] sealed with HKDF info `info`.
    pub(crate) fn open_with(
        &self,
        info: &[u8],
        aad: &[u8],
        boxed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        if boxed.len() < 32 {
            return Err(VaultError::Malformed);
        }
        let (eph, rest) = boxed.split_at(32);
        let eph: [u8; 32] = eph.try_into().map_err(|_| VaultError::Malformed)?;
        let shared = self.0.diffie_hellman(&PublicKey::from(eph));
        if !shared.was_contributory() {
            return Err(VaultError::Malformed);
        }
        let key = box_key(info, shared.as_bytes(), &eph, &self.public());
        open(&key, aad, rest).map(Zeroizing::new)
    }
}

fn box_key(info: &[u8], shared: &[u8; 32], eph: &[u8; 32], to: &[u8; 32]) -> Key32 {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(eph);
    salt[32..].copy_from_slice(to);
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(&salt), shared)
        .expand(info, out.as_mut())
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    Key32::from_bytes(*out)
}

/// Seals `plaintext` to the public key `to`.
fn seal_to(to: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, VaultError> {
    seal_to_with(BOX_INFO, to, aad, plaintext)
}

/// [`seal_to`] with HKDF info `info` (each use has its own).
pub(crate) fn seal_to_with(
    info: &[u8],
    to: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, VaultError> {
    let eph = KeyPair::generate();
    let eph_pub = eph.public();
    let shared = eph.0.diffie_hellman(&PublicKey::from(*to));
    // A low-order public key would make the shared secret predictable.
    if !shared.was_contributory() {
        return Err(VaultError::Malformed);
    }
    let key = box_key(info, shared.as_bytes(), &eph_pub, to);
    let mut out = Vec::with_capacity(32 + 24 + plaintext.len() + 16);
    out.extend_from_slice(&eph_pub);
    out.extend_from_slice(&seal(&key, aad, plaintext));
    Ok(out)
}

/// A short fingerprint of a public key, to compare on two screens:
/// SHA-256, the first 16 bytes as 8 groups of 4 hex digits.
pub fn fingerprint(public: &[u8; 32]) -> String {
    let h = Sha256::digest(public);
    h[..16]
        .chunks(2)
        .map(|c| format!("{:02X}{:02X}", c[0], c[1]))
        .collect::<Vec<_>>()
        .join(" ")
}

fn escrow_aad(user: Uuid) -> Vec<u8> {
    let mut aad = ESCROW_AAD.to_vec();
    aad.extend_from_slice(user.as_bytes());
    aad
}

/// What an admin's device sends to turn admin recovery on: the new public
/// key, and its private key sealed to the admin's identity.
pub struct Enabled {
    pub public: [u8; 32],
    pub grant: Vec<u8>,
}

/// Makes the server's recovery key pair; only the admin's own identity
/// (public key `identity`) can open the private key.
pub fn new_server_pair(identity: &[u8; 32]) -> Result<Enabled, VaultError> {
    let pair = KeyPair::generate();
    let grant = seal_to(identity, GRANT_AAD, pair.secret().as_ref())?;
    Ok(Enabled {
        public: pair.public(),
        grant,
    })
}

/// The server's private recovery key, opened from a grant with the admin's
/// identity.
pub fn open_grant(identity: &KeyPair, grant: &[u8]) -> Result<KeyPair, VaultError> {
    let secret = identity
        .open(GRANT_AAD, grant)
        .map_err(|_| VaultError::Tampered)?;
    KeyPair::from_secret(&secret)
}

/// The server's private recovery key, sealed to another admin's identity.
pub fn grant_to(server: &KeyPair, identity: &[u8; 32]) -> Result<Vec<u8>, VaultError> {
    seal_to(identity, GRANT_AAD, server.secret().as_ref())
}

/// Restores access: opens the account's escrow and seals its account key
/// under a new one-time code, as `by_recovery` does. Also gives the account's
/// recovery proof, which the server compares with the one it has.
pub fn hand_off(
    server: &KeyPair,
    user: Uuid,
    escrow: &[u8],
) -> Result<(RecoveryKey, Vec<u8>, crate::RecoveryAuth), VaultError> {
    let key = server
        .open(&escrow_aad(user), escrow)
        .map_err(|_| VaultError::Tampered)?;
    let bytes: [u8; 32] = key
        .as_slice()
        .try_into()
        .map_err(|_| VaultError::Malformed)?;
    let vault = UnlockedVault {
        account_key: Key32::from_bytes(bytes),
    };
    let code = RecoveryKey::generate();
    let sealed = seal(code.key(), ACCOUNT_KEY_AAD, vault.account_key.as_bytes());
    Ok((code, sealed, vault.recovery_auth()))
}

impl UnlockedVault {
    /// The escrow: this account's key sealed to the server's recovery public
    /// key, bound to the account's id.
    pub fn admin_escrow(&self, server: &[u8; 32], user: Uuid) -> Result<Vec<u8>, VaultError> {
        seal_to(server, &escrow_aad(user), self.account_key.as_bytes())
    }

    /// A new identity for an admin: the pair and its private key sealed by
    /// this account key (what the server keeps).
    pub fn new_admin_identity(&self) -> (KeyPair, Vec<u8>) {
        let pair = KeyPair::generate();
        let sealed = seal(&self.account_key, IDENTITY_AAD, pair.secret().as_ref());
        (pair, sealed)
    }

    /// The admin's identity, opened from what the server keeps.
    pub fn open_admin_identity(&self, sealed: &[u8]) -> Result<KeyPair, VaultError> {
        let secret = Zeroizing::new(open(&self.account_key, IDENTITY_AAD, sealed)?);
        KeyPair::from_secret(&secret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::KdfParams;

    fn account_key_bytes(v: &UnlockedVault) -> [u8; 32] {
        *v.account_key.as_bytes()
    }
    use crate::{create_server_vault, open_with_recovery};

    fn fast() -> KdfParams {
        KdfParams {
            m_kib: 8,
            t: 1,
            p: 1,
        }
    }

    #[test]
    fn an_admin_restores_an_account_with_a_one_time_code() {
        let (admin, ..) = create_server_vault("admin password here", fast()).unwrap();
        let (user, ..) = create_server_vault("user password here", fast()).unwrap();
        let uid = Uuid::new_v4();

        // Turning it on.
        let (identity, sealed_identity) = admin.new_admin_identity();
        let on = new_server_pair(&identity.public()).unwrap();
        // The user's client enrolls.
        let escrow = user.admin_escrow(&on.public, uid).unwrap();
        assert_eq!(escrow.len(), BOXED_KEY_LEN);
        assert_eq!(sealed_identity.len(), SEALED_IDENTITY_LEN);
        assert_eq!(on.grant.len(), BOXED_KEY_LEN);

        // The admin, on another day: identity, then the server key, then
        // the hand-off.
        let identity = admin.open_admin_identity(&sealed_identity).unwrap();
        let server = open_grant(&identity, &on.grant).unwrap();
        assert_eq!(server.public(), on.public);
        let (code, sealed, proof) = hand_off(&server, uid, &escrow).unwrap();
        assert_eq!(sealed.len(), crate::SEALED_ACCOUNT_KEY_LEN);
        assert_eq!(proof.as_bytes(), user.recovery_auth().as_bytes());

        // The user opens it like a recovery key.
        let opened = open_with_recovery(&sealed, &code).unwrap();
        assert_eq!(account_key_bytes(&opened), account_key_bytes(&user));
    }

    #[test]
    fn another_admin_gets_the_key_through_a_grant() {
        let (a, ..) = create_server_vault("admin a password", fast()).unwrap();
        let (b, ..) = create_server_vault("admin b password", fast()).unwrap();
        let (ia, _) = a.new_admin_identity();
        let (ib, sealed_b) = b.new_admin_identity();
        let on = new_server_pair(&ia.public()).unwrap();
        let server = open_grant(&ia, &on.grant).unwrap();
        let to_b = grant_to(&server, &ib.public()).unwrap();
        // B, later.
        let ib = b.open_admin_identity(&sealed_b).unwrap();
        assert_eq!(open_grant(&ib, &to_b).unwrap().public(), on.public);
        // Not with A's grant, not with the other account's key.
        assert!(open_grant(&ib, &on.grant).is_err());
        assert!(a.open_admin_identity(&sealed_b).is_err());
    }

    #[test]
    fn an_escrow_opens_only_for_its_account_and_key() {
        let (user, ..) = create_server_vault("user password here", fast()).unwrap();
        let (id, _) = user.new_admin_identity();
        let on = new_server_pair(&id.public()).unwrap();
        let server = open_grant(&id, &on.grant).unwrap();
        let uid = Uuid::new_v4();
        let escrow = user.admin_escrow(&on.public, uid).unwrap();
        // Moved to another account: refused.
        assert!(hand_off(&server, Uuid::new_v4(), &escrow).is_err());
        // Another server key: refused.
        assert!(hand_off(&KeyPair::generate(), uid, &escrow).is_err());
        // Tampered: refused.
        let mut bad = escrow.clone();
        bad[40] ^= 1;
        assert!(hand_off(&server, uid, &bad).is_err());
        assert!(hand_off(&server, uid, &escrow).is_ok());
        // A low-order public key is refused, never sealed to.
        assert!(user.admin_escrow(&[0u8; 32], uid).is_err());
    }

    #[test]
    fn fingerprints_are_short_and_stable() {
        let p = KeyPair::generate();
        let f = fingerprint(&p.public());
        assert_eq!(f, fingerprint(&p.public()));
        assert_eq!(f.len(), 8 * 4 + 7);
        assert_ne!(f, fingerprint(&KeyPair::generate().public()));
    }
}
