// SPDX-License-Identifier: GPL-3.0-or-later
//! "Unlock with my computer login" (macOS): the workspace's master password
//! kept as a generic-password item in the user's login keychain, so the app
//! can unlock the local workspace when the computer unlocks.
//!
//! This mirrors [`crate::biometric`] with three differences:
//!
//! - It uses the legacy login keychain, not the data-protection keychain: it
//!   needs no entitlement, so it works in an unsigned build. The item is
//!   readable only by the logged-in user's session (the login keychain is
//!   unlocked with the login), is not synced to iCloud, and stays on this
//!   device. The legacy API has no per-item "accessible when unlocked"
//!   attribute; the login keychain's own lock gives that behaviour.
//! - There is no fingerprint check: whoever uses the unlocked computer can
//!   read it. That is the trade-off the user opts into.
//! - Its own service name, so Touch ID's items are never touched.
//!
//! macOS may ask once to allow access after an update replaces the app.
//! The secret lives nowhere else (no file, no log) and every copy is
//! zeroized. Elsewhere the functions do nothing and report "not supported".

use uuid::Uuid;
use zeroize::Zeroizing;

/// Keychain service of the items. The account is the workspace id.
pub const SERVICE: &str = "io.github.stevy2191.opnterm.vault.login";

/// Why the item could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginError {
    /// Not supported here (not a Mac), or the keychain refuses the app.
    NotAvailable,
    /// There is no item for this workspace.
    Missing,
    Other(String),
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAvailable => write!(f, "the login keychain is not available"),
            Self::Missing => write!(f, "nothing is stored for this workspace"),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LoginError {}

const ERR_ITEM_NOT_FOUND: i32 = -25300;
const ERR_USER_CANCELED: i32 = -128;
const ERR_AUTH_FAILED: i32 = -25293;
const ERR_NOT_AVAILABLE: i32 = -25291;
const ERR_INTERACTION_NOT_ALLOWED: i32 = -25308;

/// Maps a keychain status to the error the app acts on.
pub fn classify(status: i32) -> LoginError {
    match status {
        ERR_ITEM_NOT_FOUND => LoginError::Missing,
        ERR_NOT_AVAILABLE | ERR_INTERACTION_NOT_ALLOWED => LoginError::NotAvailable,
        // The user said no to the "allow access" prompt.
        ERR_USER_CANCELED | ERR_AUTH_FAILED => LoginError::Other("access was denied".into()),
        other => LoginError::Other(format!("keychain error {other}")),
    }
}

fn account(workspace: Uuid) -> String {
    workspace.as_hyphenated().to_string()
}

/// Whether this build can keep the item (a Mac). The setting is not shown
/// anywhere else.
pub fn supported() -> bool {
    imp::SUPPORTED
}

/// Keeps `password` for `workspace`, replacing an older item.
pub fn store(workspace: Uuid, password: &str) -> Result<(), LoginError> {
    imp::store(SERVICE, &account(workspace), password)
}

/// Whether an item is kept for `workspace`. Never prompts.
pub fn has(workspace: Uuid) -> bool {
    imp::has(SERVICE, &account(workspace))
}

/// Reads the password. May show the system's one-time "allow access" prompt.
pub fn unlock(workspace: Uuid) -> Result<Zeroizing<String>, LoginError> {
    imp::read(SERVICE, &account(workspace))
}

/// Deletes the item (the setting was turned off, the password changed, or
/// the workspace went away). Idempotent.
pub fn forget(workspace: Uuid) {
    imp::forget(SERVICE, &account(workspace));
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{LoginError, classify};
    use security_framework::item::{ItemClass, ItemSearchOptions};
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password, generic_password, set_generic_password,
    };
    use zeroize::Zeroizing;

    pub const SUPPORTED: bool = true;

    pub fn store(service: &str, account: &str, password: &str) -> Result<(), LoginError> {
        // Updates in place when the item exists (the legacy keychain).
        set_generic_password(service, account, password.as_bytes()).map_err(|e| classify(e.code()))
    }

    pub fn read(service: &str, account: &str) -> Result<Zeroizing<String>, LoginError> {
        // No `use_protected_keychain`: the legacy login keychain.
        let options = PasswordOptions::new_generic_password(service, account);
        let bytes = Zeroizing::new(generic_password(options).map_err(|e| classify(e.code()))?);
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| LoginError::Other("the stored item is not text".into()))?;
        Ok(Zeroizing::new(text.to_owned()))
    }

    pub fn has(service: &str, account: &str) -> bool {
        // Attributes only: reading them never asks for access.
        ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(service)
            .account(account)
            .load_attributes(true)
            .limit(1)
            .search()
            .is_ok()
    }

    pub fn forget(service: &str, account: &str) {
        let _ = delete_generic_password(service, account);
    }
}

/// An in-memory stand-in so other crates' tests can exercise the flows.
#[cfg(all(not(target_os = "macos"), any(test, feature = "test-util")))]
mod imp {
    use super::LoginError;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use zeroize::Zeroizing;

    pub const SUPPORTED: bool = true;

    fn items() -> &'static Mutex<HashMap<(String, String), String>> {
        static ITEMS: OnceLock<Mutex<HashMap<(String, String), String>>> = OnceLock::new();
        ITEMS.get_or_init(Default::default)
    }

    fn key(s: &str, a: &str) -> (String, String) {
        (s.to_string(), a.to_string())
    }

    pub fn store(service: &str, account: &str, password: &str) -> Result<(), LoginError> {
        let mut m = items().lock().unwrap_or_else(|p| p.into_inner());
        m.insert(key(service, account), password.to_string());
        Ok(())
    }

    pub fn read(service: &str, account: &str) -> Result<Zeroizing<String>, LoginError> {
        let m = items().lock().unwrap_or_else(|p| p.into_inner());
        m.get(&key(service, account))
            .map(|p| Zeroizing::new(p.clone()))
            .ok_or(LoginError::Missing)
    }

    pub fn has(service: &str, account: &str) -> bool {
        let m = items().lock().unwrap_or_else(|p| p.into_inner());
        m.contains_key(&key(service, account))
    }

    pub fn forget(service: &str, account: &str) {
        let mut m = items().lock().unwrap_or_else(|p| p.into_inner());
        m.remove(&key(service, account));
    }
}

#[cfg(all(not(target_os = "macos"), not(any(test, feature = "test-util"))))]
mod imp {
    use super::LoginError;
    use zeroize::Zeroizing;

    pub const SUPPORTED: bool = false;

    pub fn store(_: &str, _: &str, _: &str) -> Result<(), LoginError> {
        Err(LoginError::NotAvailable)
    }

    pub fn read(_: &str, _: &str) -> Result<Zeroizing<String>, LoginError> {
        Err(LoginError::NotAvailable)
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
        assert_eq!(classify(-25300), LoginError::Missing);
        assert_eq!(classify(-25291), LoginError::NotAvailable);
        assert_eq!(classify(-25308), LoginError::NotAvailable);
        assert_eq!(
            classify(-128),
            LoginError::Other("access was denied".into())
        );
        assert_eq!(
            classify(-50),
            LoginError::Other("keychain error -50".into())
        );
    }

    #[test]
    fn service_differs_from_touch_ids_and_account_is_the_workspace_id() {
        assert_ne!(SERVICE, crate::biometric::SERVICE);
        assert_eq!(
            account(Uuid::from_u128(0x1234)),
            "00000000-0000-0000-0000-000000001234"
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn store_read_forget_round_trip() {
        let id = Uuid::new_v4();
        assert!(!has(id));
        assert!(matches!(unlock(id), Err(LoginError::Missing)));
        store(id, "correct horse battery").unwrap();
        assert!(has(id));
        assert_eq!(&*unlock(id).unwrap(), "correct horse battery");
        store(id, "second").unwrap();
        assert_eq!(&*unlock(id).unwrap(), "second");
        forget(id);
        forget(id);
        assert!(!has(id));
    }
}
