// SPDX-License-Identifier: GPL-3.0-or-later
use hkdf::Hkdf;
use opnterm_vault::*;
use proptest::prelude::*;
use sha2::Sha256;
use uuid::Uuid;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};
const PW: &str = "correct horse battery staple";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hkdf32(master: &[u8; 32], info: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(None, master)
        .expand(info, &mut out)
        .unwrap();
    out
}

#[test]
fn hkdf_rfc5869_case1() {
    let ikm = [0x0bu8; 22];
    let salt: Vec<u8> = (0x00..=0x0c).collect();
    let info: Vec<u8> = (0xf0..=0xf9).collect();
    let mut okm = [0u8; 42];
    Hkdf::<Sha256>::new(Some(&salt), &ikm)
        .expand(&info, &mut okm)
        .unwrap();
    assert_eq!(
        hex(&okm),
        "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
    );
}

#[test]
fn server_keys_kat() {
    let salt = [7u8; 16];
    let keys = derive_server_keys(PW, &salt, &KDF).unwrap();
    // Independent computation: argon2 + hkdf primitives called directly.
    let p = argon2::Params::new(64, 1, 1, Some(32)).unwrap();
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p);
    let mut master = [0u8; 32];
    a.hash_password_into(PW.as_bytes(), &salt, &mut master)
        .unwrap();
    assert_eq!(keys.vault.as_bytes(), &hkdf32(&master, b"opnterm vault"));
    assert_eq!(keys.auth.as_bytes(), &hkdf32(&master, b"opnterm auth"));
    // Regression pin (cross-checked by the independent computation above).
    assert_eq!(
        hex(keys.vault.as_bytes()),
        "79a09d99f80ae9e871d046ef32f42a7b9895000e19e92a3f77a1de87c24dc684"
    );
    assert_eq!(
        hex(keys.auth.as_bytes()),
        "6512b5302a1841b2b8d23d6d2c790fe3c70bc6532375f79406b11b431b73855d"
    );
}

#[test]
fn vault_and_auth_keys_differ() {
    let k = derive_server_keys(PW, &[1u8; 16], &KDF).unwrap();
    assert_ne!(k.vault.as_bytes(), k.auth.as_bytes());
}

#[test]
fn rejects_insane_params() {
    let bad = KdfParams {
        m_kib: u32::MAX,
        t: 1,
        p: 1,
    };
    assert_eq!(
        derive_server_keys(PW, &[0u8; 16], &bad).unwrap_err(),
        VaultError::Malformed
    );
}

#[test]
fn server_vault_roundtrip() {
    let (v, h, _r, _a) = create_server_vault(PW, KDF).unwrap();
    assert_eq!(h.format, SERVER_FORMAT);
    assert!(h.is_server());
    let id = Uuid::new_v4();
    let sealed = v.encrypt_item(id, 1, b"x");
    let v2 = h.unlock(PW).unwrap();
    assert_eq!(v2.decrypt_item(id, 1, &sealed).unwrap(), b"x");
    let (v3, _a) = h.unlock_server(PW).unwrap();
    assert_eq!(v3.decrypt_item(id, 1, &sealed).unwrap(), b"x");
}

#[test]
fn unlock_server_returns_same_auth_key_as_create() {
    let (_v, h, _r, a) = create_server_vault(PW, KDF).unwrap();
    let (_v2, a2) = h.unlock_server(PW).unwrap();
    assert_eq!(a.as_bytes(), a2.as_bytes());
    assert_eq!(a.as_bytes(), auth_key_for(PW, &h).unwrap().as_bytes());
    assert_eq!(
        a.as_bytes(),
        derive_auth_key(PW, &h.salt, &h.kdf).unwrap().as_bytes()
    );
}

#[test]
fn wrong_password_server() {
    let (_v, h, _r, _a) = create_server_vault(PW, KDF).unwrap();
    assert_eq!(h.unlock("nope").unwrap_err(), VaultError::WrongPassword);
    assert_eq!(
        h.unlock_server("nope").unwrap_err(),
        VaultError::WrongPassword
    );
}

#[test]
fn recovery_unlocks_server_vault() {
    let (v, h, r, _a) = create_server_vault(PW, KDF).unwrap();
    let id = Uuid::new_v4();
    let sealed = v.encrypt_item(id, 2, b"s");
    let v2 = h.unlock_with_recovery(&r).unwrap();
    assert_eq!(v2.decrypt_item(id, 2, &sealed).unwrap(), b"s");
}

#[test]
fn change_server_password() {
    let (v, h, r, old_auth) = create_server_vault(PW, KDF).unwrap();
    let (h2, new_auth) = v.change_server_password(&h, "new pw").unwrap();
    assert_eq!(h2.format, SERVER_FORMAT);
    assert_ne!(h2.salt, h.salt);
    assert_eq!(h2.by_recovery, h.by_recovery);
    assert!(h2.unlock(PW).is_err());
    let id = Uuid::new_v4();
    let sealed = v.encrypt_item(id, 1, b"x");
    assert_eq!(
        h2.unlock("new pw")
            .unwrap()
            .decrypt_item(id, 1, &sealed)
            .unwrap(),
        b"x"
    );
    assert!(h2.unlock_with_recovery(&r).is_ok());
    assert_eq!(
        new_auth.as_bytes(),
        derive_auth_key("new pw", &h2.salt, &h2.kdf)
            .unwrap()
            .as_bytes()
    );
    assert_ne!(new_auth.as_bytes(), old_auth.as_bytes());
}

#[test]
fn local_vault_unchanged() {
    let (_v, h, _r) = create_vault(PW, KDF).unwrap();
    assert_eq!(h.format, LOCAL_FORMAT);
    assert!(!h.is_server());
    assert!(h.unlock(PW).is_ok());
    assert_eq!(h.unlock_server(PW).unwrap_err(), VaultError::Malformed);
    let mut h3 = h.clone();
    h3.format = 3;
    assert_eq!(h3.unlock(PW).unwrap_err(), VaultError::Malformed);
}

#[test]
fn local_format1_fixture_unlocks() {
    // Serialized once from create_vault (format 1); must keep unlocking forever.
    let json = r#"{"format":1,"kdf":{"m_kib":64,"t":1,"p":1},"salt":[22,15,62,42,214,96,130,240,162,224,120,12,70,107,30,88],"by_password":[32,231,68,14,156,250,158,95,176,163,84,129,108,146,50,161,107,237,242,129,244,98,193,216,48,83,134,216,180,71,101,56,96,8,81,71,120,197,158,222,140,175,107,46,114,179,212,145,33,242,111,19,163,49,65,226,235,196,83,77,91,176,54,192,105,174,14,61,24,1,246,36],"by_recovery":[55,25,40,103,110,15,195,209,108,173,63,185,89,246,143,1,236,227,224,208,52,125,79,207,10,33,16,205,88,28,245,155,155,239,85,6,173,1,216,160,54,224,51,251,246,197,50,70,223,105,216,216,10,113,23,32,239,233,248,101,99,106,102,123,110,21,60,161,133,66,20,178]}"#;
    let h: VaultHeader = serde_json::from_str(json).unwrap();
    assert_eq!(h.format, 1);
    assert!(h.unlock(PW).is_ok());
}

#[test]
fn auth_key_cannot_unlock() {
    let (_v, h, _r, a) = create_server_vault(PW, KDF).unwrap();
    let as_key = Key32::from_bytes(*a.as_bytes());
    let err = open(&as_key, b"opnterm-account-key-v1", &h.by_password).unwrap_err();
    assert!(matches!(
        err,
        VaultError::Tampered | VaultError::WrongPassword
    ));
}

#[test]
fn auth_key_debug_redacted() {
    let k = derive_server_keys(PW, &[1u8; 16], &KDF).unwrap();
    assert!(!format!("{k:?}").contains(&hex(k.auth.as_bytes())));
    assert!(format!("{:?}", k.auth).contains("redacted"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]
    #[test]
    fn roundtrip_any_password(pw in ".{0,64}") {
        let tiny = KdfParams { m_kib: 8, t: 1, p: 1 };
        let (v, h, _r, a) = create_server_vault(&pw, tiny).unwrap();
        let id = Uuid::new_v4();
        let sealed = v.encrypt_item(id, 1, b"data");
        let (v2, a2) = h.unlock_server(&pw).unwrap();
        prop_assert_eq!(v2.decrypt_item(id, 1, &sealed).unwrap(), b"data".to_vec());
        prop_assert_eq!(a.as_bytes(), a2.as_bytes());
        let k = derive_server_keys(&pw, &h.salt, &h.kdf).unwrap();
        prop_assert_ne!(k.vault.as_bytes(), k.auth.as_bytes());
    }
}

#[test]
fn unlock_with_server_keys_uses_derived_vault_key() {
    let (v, h, _r, _a) = create_server_vault(PW, KDF).unwrap();
    let id = Uuid::new_v4();
    let sealed = v.encrypt_item(id, 1, b"x");
    let keys = derive_server_keys(PW, &h.salt, &h.kdf).unwrap();
    let v2 = h.unlock_with_server_keys(&keys).unwrap();
    assert_eq!(v2.decrypt_item(id, 1, &sealed).unwrap(), b"x");
    let wrong = derive_server_keys("nope", &h.salt, &h.kdf).unwrap();
    assert_eq!(
        h.unlock_with_server_keys(&wrong).unwrap_err(),
        VaultError::WrongPassword
    );
}

#[test]
fn unlock_with_server_keys_refuses_local_header() {
    let (_v, h, _r) = create_vault(PW, KDF).unwrap();
    let keys = derive_server_keys(PW, &h.salt, &h.kdf).unwrap();
    assert_eq!(
        h.unlock_with_server_keys(&keys).unwrap_err(),
        VaultError::Malformed
    );
}

#[test]
fn local_change_password_refuses_server_header() {
    // A server vault's password changes through `change_server_password`
    // (the server must get the new auth key); a local re-seal would turn
    // it into a format-1 header the server account no longer matches.
    let (v, h, _r, _a) = create_server_vault(PW, KDF).unwrap();
    assert_eq!(
        v.change_password(&h, "a new password").unwrap_err(),
        VaultError::Malformed
    );
}

#[test]
fn change_server_password_with_new_params() {
    let (v, h, r, _) = create_server_vault(PW, KDF).unwrap();
    let stronger = KdfParams {
        m_kib: 128,
        t: 2,
        p: 1,
    };
    let (h2, new_auth) = v
        .change_server_password_with(&h, "new pw", stronger)
        .unwrap();
    assert_eq!(h2.kdf, stronger);
    assert_ne!(h2.salt, h.salt);
    assert_eq!(h2.by_recovery, h.by_recovery);
    assert!(h2.unlock("new pw").is_ok());
    assert!(h2.unlock_with_recovery(&r).is_ok());
    assert_eq!(
        new_auth.as_bytes(),
        derive_auth_key("new pw", &h2.salt, &stronger)
            .unwrap()
            .as_bytes()
    );
    // Not-sane parameters are refused, and a local header too.
    let bad = KdfParams {
        m_kib: 0,
        t: 0,
        p: 0,
    };
    assert!(v.change_server_password_with(&h, "x", bad).is_err());
    let (lv, lh, _) = create_vault(PW, KDF).unwrap();
    assert!(lv.change_server_password_with(&lh, "x", KDF).is_err());
}

#[test]
fn passkey_sealed_keys_open_only_with_the_same_prf_and_owner() {
    let salt = [7u8; 16];
    let keys = derive_server_keys(PW, &salt, &KDF).unwrap();
    let prf = [42u8; 32];
    let owner = Uuid::from_u128(1);
    let sealed = seal_server_keys(&prf, owner.as_bytes(), &keys).unwrap();
    // The format: an HKDF key from the PRF output, and the AAD naming it.
    let wrap = Key32::from_bytes(hkdf32(&prf, b"opnterm passkey unlock"));
    let aad = [b"opnterm passkey keys v1".as_slice(), owner.as_bytes()].concat();
    let both = open(&wrap, &aad, &sealed).unwrap();
    assert_eq!(&both[..32], keys.vault.as_bytes());
    assert_eq!(&both[32..], keys.auth.as_bytes());

    let back = open_server_keys(&prf, owner.as_bytes(), &sealed).unwrap();
    assert_eq!(back.vault.as_bytes(), keys.vault.as_bytes());
    assert_eq!(back.auth.as_bytes(), keys.auth.as_bytes());
    // Unlocks the vault the password made.
    let (_, header, _, _) = create_server_vault(PW, KDF).unwrap();
    let theirs = derive_server_keys(PW, &header.salt, &header.kdf).unwrap();
    let sealed2 = seal_server_keys(&prf, owner.as_bytes(), &theirs).unwrap();
    let opened = open_server_keys(&prf, owner.as_bytes(), &sealed2).unwrap();
    assert!(header.unlock_with_server_keys(&opened).is_ok());

    // Another passkey, another account, a changed byte: refused.
    let other = [43u8; 32];
    assert_eq!(
        open_server_keys(&other, owner.as_bytes(), &sealed).err(),
        Some(VaultError::Tampered)
    );
    assert_eq!(
        open_server_keys(&prf, Uuid::from_u128(2).as_bytes(), &sealed).err(),
        Some(VaultError::Tampered)
    );
    let mut bent = sealed.clone();
    let last = bent.len() - 1;
    bent[last] ^= 1;
    assert_eq!(
        open_server_keys(&prf, owner.as_bytes(), &bent).err(),
        Some(VaultError::Tampered)
    );
    // A PRF output shorter than WebAuthn's is not taken.
    assert_eq!(
        seal_server_keys(&prf[..16], owner.as_bytes(), &keys).err(),
        Some(VaultError::Malformed)
    );
}
