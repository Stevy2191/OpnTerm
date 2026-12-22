// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_vault::{
    KdfParams, Key32, VaultError, WorkspaceKey, derive_key, item_aad, open, open_with_passphrase,
    seal, seal_with_passphrase, workspace_item_aad,
};
use uuid::Uuid;

const SMALL: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

fn key(salt_byte: u8) -> Key32 {
    derive_key(b"correct horse", &[salt_byte; 16], &SMALL).unwrap()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn seal_open_roundtrip() {
    let k = key(1);
    let aad = item_aad(Uuid::from_u128(7), 1);
    let sealed = seal(&k, &aad, b"hello secret");
    assert_eq!(open(&k, &aad, &sealed).unwrap(), b"hello secret");
}

#[test]
fn wrong_key_fails() {
    let aad = item_aad(Uuid::from_u128(7), 1);
    let sealed = seal(&key(1), &aad, b"x");
    assert!(matches!(
        open(&key(2), &aad, &sealed),
        Err(VaultError::Tampered)
    ));
}

#[test]
fn flipped_bit_fails() {
    let k = key(1);
    let aad = item_aad(Uuid::from_u128(7), 1);
    let sealed = seal(&k, &aad, b"payload");
    for i in [0, 24, sealed.len() - 1] {
        let mut bad = sealed.clone();
        bad[i] ^= 1;
        assert!(matches!(open(&k, &aad, &bad), Err(VaultError::Tampered)));
    }
}

#[test]
fn aad_mismatch_fails() {
    let k = key(1);
    let id = Uuid::from_u128(7);
    let sealed = seal(&k, &item_aad(id, 1), b"payload");
    assert!(matches!(
        open(&k, &item_aad(id, 2), &sealed),
        Err(VaultError::Tampered)
    ));
}

#[test]
fn short_input_is_malformed() {
    assert!(matches!(
        open(&key(1), b"", &[0u8; 10]),
        Err(VaultError::Malformed)
    ));
}

#[test]
fn item_aad_layout() {
    let id = Uuid::from_u128(0x0102030405060708090a0b0c0d0e0f10);
    let aad = item_aad(id, 0x1122334455667788);
    assert_eq!(&aad[..16], id.as_bytes());
    assert_eq!(&aad[16..], &0x1122334455667788u64.to_be_bytes());
}

#[test]
fn nonces_differ() {
    let k = key(1);
    let a = seal(&k, b"", b"same");
    let b = seal(&k, b"", b"same");
    assert_ne!(a, b);
    assert_eq!(a.len(), 24 + 4 + 16);
}

#[test]
fn argon2_known_answer() {
    let k = derive_key(b"password", &[0x02; 16], &SMALL).unwrap();
    assert_eq!(
        hex(k.as_bytes()),
        "74918277366de18108628ffd064a70ba7976d61e72c89c22a835fc81897567e0"
    );
}

#[test]
fn kdf_defaults() {
    let d = KdfParams::default();
    assert_eq!((d.m_kib, d.t, d.p), (65536, 3, 1));
}

#[test]
fn passphrase_roundtrip_and_wrong_passphrase() {
    let sealed = seal_with_passphrase("a long passphrase", b"export data");
    assert_eq!(
        open_with_passphrase("a long passphrase", &sealed).unwrap(),
        b"export data"
    );
    assert!(matches!(
        open_with_passphrase("another passphrase", &sealed),
        Err(VaultError::Tampered)
    ));
    assert!(matches!(
        open_with_passphrase("x", &sealed[..20]),
        Err(VaultError::Malformed)
    ));
}

#[test]
fn absurd_kdf_params_rejected() {
    let sealed = seal_with_passphrase("a long passphrase", b"d");
    for (m, t, p) in [
        (u32::MAX, 3u32, 1u32),
        (65536, 0, 1),
        (65536, 3, 0),
        (65536, 1000, 1),
    ] {
        let mut bad = sealed.clone();
        bad[16..20].copy_from_slice(&m.to_be_bytes());
        bad[20..24].copy_from_slice(&t.to_be_bytes());
        bad[24..28].copy_from_slice(&p.to_be_bytes());
        assert!(matches!(
            open_with_passphrase("a long passphrase", &bad),
            Err(VaultError::Malformed)
        ));
    }
}

#[test]
fn client_minimum_is_the_default() {
    use opnterm_vault::KdfParams;
    let d = KdfParams::default();
    assert!(d.meets_client_minimum());
    assert!(
        KdfParams {
            m_kib: d.m_kib * 2,
            t: d.t + 1,
            p: 4
        }
        .meets_client_minimum()
    );
    assert!(
        !KdfParams {
            m_kib: d.m_kib - 1,
            ..d
        }
        .meets_client_minimum()
    );
    assert!(!KdfParams { t: d.t - 1, ..d }.meets_client_minimum());
    let cheap = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    assert!(!cheap.meets_client_minimum());
    assert!(cheap.at_least(&cheap));
}

#[test]
fn workspace_items_open_only_in_their_workspace() {
    let k = WorkspaceKey::generate();
    let (id, ws) = (Uuid::from_u128(21), Uuid::from_u128(22));
    let ct = k.encrypt_item(id, 3, ws, b"router");
    assert_eq!(k.decrypt_item(id, 3, ws, &ct).unwrap(), b"router");
    let refused = Err(VaultError::Tampered);
    assert_eq!(k.decrypt_item(id, 3, Uuid::from_u128(23), &ct), refused);
    assert_eq!(k.decrypt_item(id, 4, ws, &ct), refused);
    assert_eq!(k.decrypt_item(Uuid::from_u128(24), 3, ws, &ct), refused);
    let other = WorkspaceKey::generate();
    assert_eq!(other.decrypt_item(id, 3, ws, &ct), refused);
}

#[test]
fn account_and_workspace_seals_do_not_mix() {
    let k = WorkspaceKey::from_bytes([5; 32]);
    let (id, ws) = (Uuid::from_u128(21), Uuid::from_u128(22));
    let acct = Key32::from_bytes([5; 32]);
    let by_account = seal(&acct, &item_aad(id, 1), b"x");
    assert_eq!(
        k.decrypt_item(id, 1, ws, &by_account),
        Err(VaultError::Tampered)
    );
    let by_ws = k.encrypt_item(id, 1, ws, b"x");
    assert_eq!(
        open(&acct, &item_aad(id, 1), &by_ws),
        Err(VaultError::Tampered)
    );
    assert_eq!(&workspace_item_aad(id, 1, ws)[..24], &item_aad(id, 1)[..]);
    assert_eq!(&workspace_item_aad(id, 1, ws)[24..], ws.as_bytes());
}

#[test]
fn fingerprint_is_stable_and_hides_the_key() {
    let k = WorkspaceKey::from_bytes([7; 32]);
    assert_eq!(
        k.fingerprint(),
        WorkspaceKey::from_bytes([7; 32]).fingerprint()
    );
    assert_ne!(
        k.fingerprint(),
        WorkspaceKey::from_bytes([8; 32]).fingerprint()
    );
    assert!(k.fingerprint().starts_with("wk:"));
    assert_eq!(k.fingerprint().len(), 3 + 32);
    assert!(!k.fingerprint().contains(&"07".repeat(4)));
    assert_eq!(format!("{k:?}"), "WorkspaceKey(<redacted>)");
    assert_eq!(k.duplicate().as_bytes(), &[7; 32]);
}
