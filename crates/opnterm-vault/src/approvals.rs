// SPDX-License-Identifier: GPL-3.0-or-later
//! Approvals (#110): every account's identity, and the sealing of what a
//! request would run.
//!
//! - **Identity:** an X25519 [`KeyPair`] whose private half is sealed by the
//!   account key, with the same associated data as an admin's identity, so
//!   an admin's existing identity is their account identity.
//! - **A request:** a random 32-byte request key `K`.
//!   - `sealed` = XChaCha20-Poly1305 under `K` of the details, associated
//!     data `"opnterm approval v1" || request id (16 bytes)`; laid out as
//!     `nonce (24) || ciphertext and tag`.
//!   - `own` = the same AEAD under the account key of `K`, associated data
//!     `"opnterm approval own v1" || id`: the asker's own devices open it.
//!   - each box = `K` sealed to an approver's public key: an ephemeral
//!     X25519 key, HKDF-SHA256 over the shared secret (salt = ephemeral
//!     public key || recipient public key, info `"opnterm approval box v1"`),
//!     then the AEAD with associated data `"opnterm approval key v1" || id`;
//!     laid out as `ephemeral public key (32) || nonce (24) || ciphertext and
//!     tag`.
//!
//! The server never sees `K` or the details. It makes the same kind of
//! request itself for what it runs (a scheduled snippet), with boxes only.
use crate::{
    UnlockedVault, VaultError,
    admin_recovery::{IDENTITY_AAD, KeyPair, seal_to_with},
    aead::{open, seal},
    kdf::Key32,
};
use chacha20poly1305::aead::Generate;
use uuid::Uuid;
use zeroize::Zeroizing;

const DETAILS_AAD: &[u8] = b"opnterm approval v1";
const OWN_AAD: &[u8] = b"opnterm approval own v1";
const KEY_AAD: &[u8] = b"opnterm approval key v1";
const BOX_INFO: &[u8] = b"opnterm approval box v1";

fn aad(prefix: &[u8], id: Uuid) -> Vec<u8> {
    let mut a = prefix.to_vec();
    a.extend_from_slice(id.as_bytes());
    a
}

/// What a device sends for a request: the sealed details, the request key
/// for the asker's own devices, and a box per approver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedRequest {
    pub sealed: Vec<u8>,
    pub own: Vec<u8>,
    pub boxes: Boxes,
}

fn request_key(bytes: &[u8]) -> Result<Key32, VaultError> {
    let b: [u8; 32] = bytes.try_into().map_err(|_| VaultError::Malformed)?;
    Ok(Key32::from_bytes(b))
}

/// The boxes of a request: (recipient, the request key sealed to them).
pub type Boxes = Vec<(Uuid, Vec<u8>)>;

/// The sealed details, the boxes, and the request key.
type Parts = (Vec<u8>, Boxes, Zeroizing<[u8; 32]>);

fn seal_parts(
    id: Uuid,
    details: &[u8],
    recipients: &[(Uuid, [u8; 32])],
) -> Result<Parts, VaultError> {
    let k = Zeroizing::new(<[u8; 32]>::generate());
    let key = Key32::from_bytes(*k);
    let sealed = seal(&key, &aad(DETAILS_AAD, id), details);
    let mut boxes = Vec::with_capacity(recipients.len());
    for (user, public) in recipients {
        boxes.push((
            *user,
            seal_to_with(BOX_INFO, public, &aad(KEY_AAD, id), k.as_ref())?,
        ));
    }
    Ok((sealed, boxes, k))
}

/// Seals `details` under a fresh request key, boxed to each recipient's
/// public key, with no copy for an account key: what the server does for a
/// request it makes itself. A bad public key (low order) fails it.
pub fn seal_request_to(
    id: Uuid,
    details: &[u8],
    recipients: &[(Uuid, [u8; 32])],
) -> Result<(Vec<u8>, Boxes), VaultError> {
    let (sealed, boxes, _) = seal_parts(id, details, recipients)?;
    Ok((sealed, boxes))
}

/// Opens the details with a request key.
fn open_details(id: Uuid, key: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let key = request_key(key)?;
    open(&key, &aad(DETAILS_AAD, id), sealed).map(Zeroizing::new)
}

impl UnlockedVault {
    /// A new identity: the pair, and its private key sealed by the account
    /// key (what the server keeps).
    pub fn new_identity(&self) -> (KeyPair, Vec<u8>) {
        self.new_admin_identity()
    }

    /// The account's identity, opened from what the server keeps.
    pub fn open_identity(&self, sealed: &[u8]) -> Result<KeyPair, VaultError> {
        let secret = Zeroizing::new(open(&self.account_key, IDENTITY_AAD, sealed)?);
        KeyPair::from_secret(&secret)
    }

    /// Seals a request's details for the asker's own devices and to each
    /// recipient (id, identity public key).
    pub fn seal_request(
        &self,
        id: Uuid,
        details: &[u8],
        recipients: &[(Uuid, [u8; 32])],
    ) -> Result<SealedRequest, VaultError> {
        let (sealed, boxes, k) = seal_parts(id, details, recipients)?;
        let own = seal(&self.account_key, &aad(OWN_AAD, id), k.as_ref());
        Ok(SealedRequest { sealed, own, boxes })
    }

    /// Opens one of this account's own requests.
    pub fn open_request_own(
        &self,
        id: Uuid,
        sealed: &[u8],
        own: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let k = Zeroizing::new(open(&self.account_key, &aad(OWN_AAD, id), own)?);
        open_details(id, &k, sealed)
    }
}

impl KeyPair {
    /// Opens a request sealed to this identity.
    pub fn open_request(
        &self,
        id: Uuid,
        sealed: &[u8],
        boxed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let k = self.open_with(BOX_INFO, &aad(KEY_AAD, id), boxed)?;
        open_details(id, &k, sealed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin_recovery::fingerprint;

    fn vault() -> UnlockedVault {
        UnlockedVault {
            account_key: Key32::from_bytes(<[u8; 32]>::generate()),
        }
    }

    #[test]
    fn identity_round_trip_and_admin_identity_is_the_same() {
        let v = vault();
        let (pair, sealed) = v.new_identity();
        assert_eq!(v.open_identity(&sealed).unwrap().public(), pair.public());
        let (admin, sealed) = v.new_admin_identity();
        assert_eq!(v.open_identity(&sealed).unwrap().public(), admin.public());
        assert!(vault().open_identity(&sealed).is_err());
        assert_eq!(fingerprint(&pair.public()).len(), 39);
    }

    #[test]
    fn a_request_opens_for_its_asker_and_each_approver_only() {
        let me = vault();
        let (a, _) = vault().new_identity();
        let (b, _) = vault().new_identity();
        let (c, _) = vault().new_identity();
        let (ia, ib) = (Uuid::new_v4(), Uuid::new_v4());
        let id = Uuid::new_v4();
        let r = me
            .seal_request(
                id,
                b"systemctl restart nginx",
                &[(ia, a.public()), (ib, b.public())],
            )
            .unwrap();
        assert_eq!(r.boxes.len(), 2);
        assert_eq!(r.boxes[0].1.len(), 32 + 24 + 32 + 16);
        assert_eq!(r.sealed.len(), 24 + 23 + 16);
        assert_eq!(
            &me.open_request_own(id, &r.sealed, &r.own).unwrap()[..],
            b"systemctl restart nginx"
        );
        assert_eq!(
            &a.open_request(id, &r.sealed, &r.boxes[0].1).unwrap()[..],
            b"systemctl restart nginx"
        );
        assert!(b.open_request(id, &r.sealed, &r.boxes[1].1).is_ok());
        // Another person's box, another identity, another id, another vault.
        assert!(a.open_request(id, &r.sealed, &r.boxes[1].1).is_err());
        assert!(c.open_request(id, &r.sealed, &r.boxes[0].1).is_err());
        assert!(
            a.open_request(Uuid::new_v4(), &r.sealed, &r.boxes[0].1)
                .is_err()
        );
        assert!(
            me.open_request_own(Uuid::new_v4(), &r.sealed, &r.own)
                .is_err()
        );
        assert!(vault().open_request_own(id, &r.sealed, &r.own).is_err());
    }

    #[test]
    fn a_box_is_not_an_admin_recovery_box() {
        // Same keys, other HKDF info: an approval box never opens as a grant.
        let (a, _) = vault().new_identity();
        let id = Uuid::new_v4();
        let (_, boxes) = seal_request_to(id, b"x", &[(id, a.public())]).unwrap();
        assert!(
            a.open_with(
                b"opnterm admin recovery box v1",
                &aad(KEY_AAD, id),
                &boxes[0].1
            )
            .is_err()
        );
    }

    #[test]
    fn a_server_made_request_opens_with_boxes_only() {
        let (a, _) = vault().new_identity();
        let id = Uuid::new_v4();
        let (sealed, boxes) = seal_request_to(id, b"run", &[(id, a.public())]).unwrap();
        assert_eq!(
            &a.open_request(id, &sealed, &boxes[0].1).unwrap()[..],
            b"run"
        );
    }
}
