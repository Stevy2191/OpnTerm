// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_vault::*;
use std::time::{Duration, Instant};
use uuid::Uuid;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

#[test]
fn create_then_unlock() {
    let (v, h, _r) = create_vault("correct horse battery", KDF).unwrap();
    let id = Uuid::new_v4();
    let sealed = v.encrypt_item(id, 1, b"x");
    let v2 = h.unlock("correct horse battery").unwrap();
    assert_eq!(v2.decrypt_item(id, 1, &sealed).unwrap(), b"x");
    let u = PasswordUnlocker::new("correct horse battery".into());
    assert!(u.unlock(&h).is_ok());
}

#[test]
fn wrong_password_is_wrong_password() {
    let (_v, h, _r) = create_vault("correct horse battery", KDF).unwrap();
    assert_eq!(h.unlock("nope").unwrap_err(), VaultError::WrongPassword);
}

#[test]
fn rejects_bad_header_params_and_format() {
    let (_v, mut h, _r) = create_vault("pw", KDF).unwrap();
    let mut bad = h.clone();
    bad.kdf.m_kib = u32::MAX;
    assert_eq!(bad.unlock("pw").unwrap_err(), VaultError::Malformed);
    h.format = 3;
    assert_eq!(h.unlock("pw").unwrap_err(), VaultError::Malformed);
}

#[test]
fn recovery_key_unlocks() {
    let (v, h, r) = create_vault("pw", KDF).unwrap();
    let id = Uuid::new_v4();
    let sealed = v.encrypt_item(id, 3, b"secret");
    let v2 = h.unlock_with_recovery(&r).unwrap();
    assert_eq!(v2.decrypt_item(id, 3, &sealed).unwrap(), b"secret");
    let other = RecoveryKey::generate();
    assert!(h.unlock_with_recovery(&other).is_err());
}

#[test]
fn recovery_display_parse_roundtrip() {
    let (v, h, r) = create_vault("pw", KDF).unwrap();
    let d = r.to_display();
    assert_eq!(d.replace('-', "").len(), 53);
    assert!(d.split('-').all(|g| g.len() <= 4));
    let p = RecoveryKey::parse(&d).unwrap();
    assert!(h.unlock_with_recovery(&p).is_ok());
    let messy = d.to_lowercase().replace('-', " ");
    let p2 = RecoveryKey::parse(&messy).unwrap();
    assert_eq!(p2.to_display(), d);
    drop(v);
}

#[test]
fn recovery_checksum_rejects_typo() {
    let r = RecoveryKey::generate();
    let d = r.to_display();
    let mut chars: Vec<char> = d.chars().collect();
    // The last char holds checksum bits, so any change is rejected deterministically.
    let last = chars.len() - 1;
    chars[last] = if chars[last] == '2' { '4' } else { '2' };
    let typo: String = chars.into_iter().collect();
    assert_eq!(
        RecoveryKey::parse(&typo).unwrap_err(),
        VaultError::Malformed
    );
    assert_eq!(
        RecoveryKey::parse("ABCD").unwrap_err(),
        VaultError::Malformed
    );
}

#[test]
fn change_password_keeps_recovery() {
    let (v, h, r) = create_vault("old", KDF).unwrap();
    let h2 = v.change_password(&h, "new").unwrap();
    assert_eq!(h2.by_recovery, h.by_recovery);
    assert_eq!(h2.unlock("old").unwrap_err(), VaultError::WrongPassword);
    assert!(h2.unlock("new").is_ok());
    assert!(h2.unlock_with_recovery(&r).is_ok());
}

#[test]
fn item_encrypt_decrypt() {
    let (v, _h, _r) = create_vault("pw", KDF).unwrap();
    let id = Uuid::new_v4();
    let s = v.encrypt_item(id, 1, b"data");
    assert_eq!(v.decrypt_item(id, 1, &s).unwrap(), b"data");
    assert_eq!(v.decrypt_item(id, 2, &s).unwrap_err(), VaultError::Tampered);
    assert_eq!(
        v.decrypt_item(Uuid::new_v4(), 1, &s).unwrap_err(),
        VaultError::Tampered
    );
    assert!(!format!("{v:?}").contains("data"));
}

#[test]
fn history_entries_have_their_own_key() {
    let (v, _h, _r) = create_vault("pw", KDF).unwrap();
    let (other, _h, _r) = create_vault("pw", KDF).unwrap();
    let id = Uuid::new_v4();
    let s = v.encrypt_history(id, b"run");
    assert_eq!(v.decrypt_history(id, &s).unwrap(), b"run");
    // Not for another entry, another account, or as a synced item.
    assert!(v.decrypt_history(Uuid::new_v4(), &s).is_err());
    assert!(other.decrypt_history(id, &s).is_err());
    assert!(v.decrypt_item(id, 0, &s).is_err());
    let item = v.encrypt_item(id, 0, b"run");
    assert!(v.decrypt_history(id, &item).is_err());
}

#[test]
fn autolock_after_timeout() {
    let t0 = Instant::now();
    let mut a = AutoLock::new(Duration::from_secs(15 * 60));
    a.touch(t0);
    assert!(!a.should_lock(t0 + Duration::from_secs(14 * 60 + 59)));
    assert!(a.should_lock(t0 + Duration::from_secs(15 * 60)));
    a.touch(t0 + Duration::from_secs(900));
    assert!(!a.should_lock(t0 + Duration::from_secs(901)));
    assert_eq!(AutoLock::default().timeout(), Duration::from_secs(900));
}

#[test]
fn autolock_zero_timeout_never_locks() {
    let t0 = Instant::now();
    let mut a = AutoLock::new(Duration::ZERO);
    a.touch(t0);
    assert!(!a.should_lock(t0));
    assert!(!a.should_lock(t0 + Duration::from_secs(365 * 24 * 3600)));
}

#[test]
fn header_json_roundtrip() {
    let (_v, h, _r) = create_vault("pw", KDF).unwrap();
    let json = serde_json::to_string(&h).unwrap();
    let back: VaultHeader = serde_json::from_str(&json).unwrap();
    assert_eq!(back, h);
    assert!(back.unlock("pw").is_ok());
}

#[test]
fn argon2_incompatible_params_are_malformed_and_do_not_panic() {
    let (_v, h, r) = create_vault("pw", KDF).unwrap();
    let mut bad = h.clone();
    bad.kdf = KdfParams {
        m_kib: 64,
        t: 1,
        p: 16,
    };
    assert_eq!(bad.unlock("pw").unwrap_err(), VaultError::Malformed);
    assert_eq!(
        bad.unlock_with_recovery(&r).unwrap_err(),
        VaultError::Malformed
    );
    // Unlock via the good header, then change password against the bad header.
    let v = h.unlock_with_recovery(&r).unwrap();
    let h2 = v.change_password(&bad, "new password").unwrap();
    assert!(h2.unlock("new password").is_ok());
}

#[test]
fn sleep_detector_sees_wall_clock_gaps() {
    use opnterm_vault::SleepDetector;
    use std::time::{Instant, SystemTime};
    let (m0, w0) = (Instant::now(), SystemTime::now());
    let s = Duration::from_secs;
    let mut d = SleepDetector::new(m0, w0);
    // Awake: both clocks move together (a little drift is fine).
    assert!(!d.observe(m0 + s(5), w0 + s(6)));
    assert!(!d.observe(m0 + s(10), w0 + s(11) + SleepDetector::GAP));
    // Asleep for an hour: the monotonic clock barely moved.
    assert!(d.observe(m0 + s(15), w0 + s(3600)));
    // Awake again after that.
    assert!(!d.observe(m0 + s(20), w0 + s(3605)));
    // The wall clock set back: never a sleep.
    assert!(!d.observe(m0 + s(25), w0));
}
