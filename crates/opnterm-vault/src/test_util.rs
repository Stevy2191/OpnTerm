// SPDX-License-Identifier: GPL-3.0-or-later
//! Test hooks (feature `test-util`, never enabled in the app): count Argon2
//! runs and expose raw key bytes, so other crates' tests can check how often
//! a flow derives keys and that no key appears in what it sends.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::{RecoveryKey, UnlockedVault};

static DERIVATIONS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn count_derivation() {
    DERIVATIONS.fetch_add(1, Ordering::SeqCst);
}

/// Argon2id runs in this process so far (all threads).
pub fn derivations() -> u64 {
    DERIVATIONS.load(Ordering::SeqCst)
}

/// The account key of an unlocked vault.
pub fn account_key_bytes(v: &UnlockedVault) -> [u8; 32] {
    *v.account_key.as_bytes()
}

/// The 32 raw bytes of a recovery key.
pub fn recovery_key_bytes(r: &RecoveryKey) -> [u8; 32] {
    *r.key().as_bytes()
}
