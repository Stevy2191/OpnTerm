// SPDX-License-Identifier: GPL-3.0-or-later
//! Touch ID unlock of a workspace (macOS), mirroring Android's
//! `BiometricVault`.
//!
//! The workspace's master password is kept as a generic-password item in
//! the data-protection keychain, with the access control
//! `kSecAccessControlBiometryCurrentSet` and "this device only": it can be
//! read only right after a Touch ID check, never syncs, and stops working
//! when the Mac's enrolled fingerprints change. The password stays the
//! fallback; nothing here is the only way in. The secret lives nowhere
//! else (no file, no log) and every copy is zeroized.
//!
//! An unsigned development build is refused such items
//! (`errSecMissingEntitlement`): `store` then fails with `Other`, nothing is
//! kept, and the app carries on with the password.

use uuid::Uuid;
use zeroize::Zeroizing;

/// Keychain service of the items. The account is the workspace id.
pub const SERVICE: &str = "io.github.stevy2191.opnterm.vault";

/// Why Touch ID could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BioError {
    /// No Touch ID here (not a Mac, none enrolled, locked out, or the app
    /// is not allowed to keep such items).
    NotAvailable,
    /// The user dismissed the prompt or failed the check.
    Cancelled,
    /// The item is gone or no longer readable (fingerprints changed). The
    /// item has been forgotten; the password is needed again.
    Invalidated,
    Other(String),
}

impl std::fmt::Display for BioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAvailable => write!(f, "Touch ID is not available"),
            Self::Cancelled => write!(f, "Touch ID was cancelled"),
            Self::Invalidated => write!(f, "Touch ID needs the password again"),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BioError {}

// OSStatus codes (Security/SecBase.h, LocalAuthentication).
const ERR_USER_CANCELED: i32 = -128;
const ERR_NOT_AVAILABLE: i32 = -25291;
const ERR_AUTH_FAILED: i32 = -25293;
const ERR_ITEM_NOT_FOUND: i32 = -25300;
const ERR_INTERACTION_NOT_ALLOWED: i32 = -25308;
const ERR_MISSING_ENTITLEMENT: i32 = -34018;

/// Maps a keychain status to the error the app acts on. A missing item and
/// an unreadable one both mean "the biometry set changed": forget and use
/// the password. A failed or cancelled check is not that: it is retried.
pub fn classify(status: i32) -> BioError {
    match status {
        ERR_ITEM_NOT_FOUND => BioError::Invalidated,
        ERR_USER_CANCELED | ERR_AUTH_FAILED => BioError::Cancelled,
        ERR_NOT_AVAILABLE | ERR_INTERACTION_NOT_ALLOWED | ERR_MISSING_ENTITLEMENT => {
            BioError::NotAvailable
        }
        other => BioError::Other(format!("keychain error {other}")),
    }
}

fn account(workspace: Uuid) -> String {
    workspace.as_hyphenated().to_string()
}

/// Keeps `password` behind Touch ID for `workspace`, replacing an older item.
pub fn store(workspace: Uuid, password: &str) -> Result<(), BioError> {
    imp::store(SERVICE, &account(workspace), password)
}

/// Test-only service and account of the capability probe.
const PROBE_SERVICE: &str = "io.github.stevy2191.opnterm.vault.probe-test";
const PROBE_ACCOUNT: &str = "capability-probe-test";

/// Whether this build can keep a biometric-protected item at all (a signed
/// build with the keychain entitlement). Decided once per launch by storing
/// a throwaway item and deleting it right away; storing never prompts for a
/// fingerprint. Every Touch ID control is hidden when this is false.
pub fn supported() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let ok = imp::store(PROBE_SERVICE, PROBE_ACCOUNT, "probe").is_ok();
        imp::forget(PROBE_SERVICE, PROBE_ACCOUNT);
        ok
    })
}

/// Whether a Touch ID item is kept for `workspace`. Never prompts.
pub fn has(workspace: Uuid) -> bool {
    supported() && imp::has(SERVICE, &account(workspace))
}

/// Reads the password after a Touch ID check. `Invalidated` has already
/// forgotten the item when it returns.
///
/// `reason` is what the prompt should say. The system names the app itself;
/// the safe keychain bindings the workspace builds with cannot set the text,
/// so it is not shown yet.
pub fn unlock(workspace: Uuid, _reason: &str) -> Result<Zeroizing<String>, BioError> {
    let account = account(workspace);
    match imp::read(SERVICE, &account) {
        Err(BioError::Invalidated) => {
            imp::forget(SERVICE, &account);
            Err(BioError::Invalidated)
        }
        other => other,
    }
}

/// Deletes the item (Settings turned it off, the password changed, or the
/// workspace went away). Idempotent: nothing stored is not an error.
pub fn forget(workspace: Uuid) {
    imp::forget(SERVICE, &account(workspace));
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{BioError, classify};
    use security_framework::access_control::{ProtectionMode, SecAccessControl};
    use security_framework::item::{ItemClass, ItemSearchOptions};
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password_options, generic_password,
        set_generic_password_options,
    };
    use security_framework_sys::access_control::kSecAccessControlBiometryCurrentSet;
    use zeroize::Zeroizing;

    fn options(service: &str, account: &str) -> PasswordOptions {
        let mut o = PasswordOptions::new_generic_password(service, account);
        o.use_protected_keychain();
        o
    }

    pub fn store(service: &str, account: &str, password: &str) -> Result<(), BioError> {
        let control = SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
            kSecAccessControlBiometryCurrentSet,
        )
        .map_err(|e| classify(e.code()))?;
        // An older item has another access control: replace, never update.
        forget(service, account);
        let mut o = options(service, account);
        o.set_access_control(control);
        o.set_access_synchronized(Some(false));
        set_generic_password_options(password.as_bytes(), o).map_err(|e| classify(e.code()))
    }

    pub fn read(service: &str, account: &str) -> Result<Zeroizing<String>, BioError> {
        let bytes = Zeroizing::new(
            generic_password(options(service, account)).map_err(|e| classify(e.code()))?,
        );
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| BioError::Other("the stored item is not text".into()))?;
        Ok(Zeroizing::new(text.to_owned()))
    }

    pub fn has(service: &str, account: &str) -> bool {
        // Attributes only: reading them does not ask for a fingerprint.
        ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .ignore_legacy_keychains()
            .service(service)
            .account(account)
            .load_attributes(true)
            .limit(1)
            .search()
            .is_ok()
    }

    pub fn forget(service: &str, account: &str) {
        let _ = delete_generic_password_options(options(service, account));
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::BioError;
    use zeroize::Zeroizing;

    pub fn store(_: &str, _: &str, _: &str) -> Result<(), BioError> {
        Err(BioError::NotAvailable)
    }

    pub fn read(_: &str, _: &str) -> Result<Zeroizing<String>, BioError> {
        Err(BioError::NotAvailable)
    }

    pub fn has(_: &str, _: &str) -> bool {
        false
    }

    pub fn forget(_: &str, _: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_to_the_error_the_app_acts_on() {
        assert_eq!(classify(-25300), BioError::Invalidated);
        assert_eq!(classify(-128), BioError::Cancelled);
        assert_eq!(classify(-25293), BioError::Cancelled);
        assert_eq!(classify(-25291), BioError::NotAvailable);
        assert_eq!(classify(-25308), BioError::NotAvailable);
        assert_eq!(classify(-34018), BioError::NotAvailable);
        assert_eq!(classify(-50), BioError::Other("keychain error -50".into()));
    }

    #[test]
    fn account_is_the_workspace_id() {
        let id = Uuid::from_u128(0x1234);
        assert_eq!(account(id), "00000000-0000-0000-0000-000000001234");
    }

    #[test]
    fn forget_with_nothing_stored_is_harmless_and_repeatable() {
        let id = Uuid::new_v4();
        forget(id);
        forget(id);
        assert!(!has(id));
    }

    #[test]
    fn the_probe_never_leaves_an_item_behind() {
        let _ = supported();
        assert!(!imp::has(PROBE_SERVICE, PROBE_ACCOUNT));
    }

    #[test]
    fn nothing_stored_means_no_touch_id_and_no_prompt() {
        // A workspace that never enrolled: `has` is false, `forget` is a
        // no-op, and `unlock` ends with the password as the fallback.
        let id = Uuid::new_v4();
        assert!(!has(id));
        forget(id);
        assert!(matches!(
            unlock(id, "test"),
            Err(BioError::Invalidated | BioError::NotAvailable | BioError::Other(_))
        ));
        assert!(!has(id));
    }

    /// Real keychain round trip under a test service. Needs a signed build
    /// and a Touch ID prompt, so it runs only on request:
    /// `cargo test -p opnterm-vault biometric -- --ignored`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn keychain_round_trip_with_a_test_service() {
        let service = "io.github.stevy2191.opnterm.vault.test";
        let account = Uuid::new_v4().to_string();
        let r = imp::store(service, &account, "correct horse");
        eprintln!("store: {r:?}");
        if r.is_ok() {
            // I1: the search must look in the same keychain `store` used.
            assert!(imp::has(service, &account));
            assert_eq!(&*imp::read(service, &account).unwrap(), "correct horse");
        }
        imp::forget(service, &account);
        assert!(!imp::has(service, &account));
    }
}
