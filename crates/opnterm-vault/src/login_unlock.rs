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
//! macOS ties an item to the build that made it, and OpnTerm's builds share
//! no signing identity, so after an update it would ask "OpnTerm wants to
//! use your confidential information" for every item. OpnTerm never lets it
//! ask: such a read is refused ([`LoginError::Refused`]), the app asks for
//! the master password once, and the item is made anew for this build.
//!
//! The secret lives nowhere else (no file, no log) and every copy is
//! zeroized. Elsewhere the functions do nothing and report "not supported".

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, OnceLock};

use uuid::Uuid;
use zeroize::Zeroizing;

/// Keychain service of the items. The account is the workspace id.
pub const SERVICE: &str = "io.github.stevy2191.opnterm.vault.login";

/// Why the item could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginError {
    /// Not supported here (not a Mac), or there is no keychain.
    NotAvailable,
    /// macOS would have to ask first: an earlier version made the item, or
    /// the keychain is locked.
    Refused,
    /// There is no item for this workspace.
    Missing,
    Other(String),
}

impl std::fmt::Display for LoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAvailable => write!(f, "the login keychain is not available"),
            Self::Refused => write!(f, "macOS does not let this version read it"),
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
        ERR_NOT_AVAILABLE => LoginError::NotAvailable,
        ERR_INTERACTION_NOT_ALLOWED | ERR_USER_CANCELED | ERR_AUTH_FAILED => LoginError::Refused,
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

/// The workspaces whose item was refused since the app started.
fn refused() -> MutexGuard<'static, HashSet<Uuid>> {
    static REFUSED: OnceLock<Mutex<HashSet<Uuid>>> = OnceLock::new();
    let set = REFUSED.get_or_init(Default::default);
    set.lock().unwrap_or_else(|p| p.into_inner())
}

/// Whether reading the item of `workspace` was refused: the next master
/// password should be stored in its place.
pub fn was_refused(workspace: Uuid) -> bool {
    refused().contains(&workspace)
}

/// Keeps `password` for `workspace`, replacing an older item (also one an
/// earlier version made). Never prompts.
pub fn store(workspace: Uuid, password: &str) -> Result<(), LoginError> {
    imp::store(SERVICE, &account(workspace), password)?;
    refused().remove(&workspace);
    Ok(())
}

/// Whether an item is kept for `workspace`. Never prompts.
pub fn has(workspace: Uuid) -> bool {
    imp::has(SERVICE, &account(workspace))
}

/// Reads the password. Never prompts: [`LoginError::Refused`] instead.
pub fn unlock(workspace: Uuid) -> Result<Zeroizing<String>, LoginError> {
    let read = imp::read(SERVICE, &account(workspace));
    if read.as_ref().err() == Some(&LoginError::Refused) {
        refused().insert(workspace);
    }
    read
}

/// Deletes the item (the setting was turned off, the password changed, or
/// the workspace went away). Idempotent.
pub fn forget(workspace: Uuid) {
    imp::forget(SERVICE, &account(workspace));
    refused().remove(&workspace);
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{LoginError, classify};
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult};
    use security_framework::os::macos::keychain::SecKeychain;
    use security_framework::passwords::{PasswordOptions, generic_password, set_generic_password};
    use std::sync::Mutex;
    use zeroize::Zeroizing;

    pub const SUPPORTED: bool = true;

    /// Runs `f` with the keychain's prompts off: what would ask fails
    /// instead. The switch is the whole process's, so one at a time (else
    /// one call ending would switch prompts back on for another).
    fn quietly<T>(f: impl FnOnce() -> Result<T, LoginError>) -> Result<T, LoginError> {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
        let _quiet = SecKeychain::disable_user_interaction().map_err(|e| classify(e.code()))?;
        f()
    }

    pub fn store(service: &str, account: &str, password: &str) -> Result<(), LoginError> {
        quietly(|| add(service, account, password))
    }

    fn add(service: &str, account: &str, password: &str) -> Result<(), LoginError> {
        // Changed in place, an item would stay the earlier version's: saved,
        // but still refused. So the old one has to be gone first.
        remove(service, account)?;
        set_generic_password(service, account, password.as_bytes()).map_err(|e| classify(e.code()))
    }

    pub fn read(service: &str, account: &str) -> Result<Zeroizing<String>, LoginError> {
        // No `use_protected_keychain`: the legacy login keychain.
        let options = PasswordOptions::new_generic_password(service, account);
        let bytes = quietly(|| generic_password(options).map_err(|e| classify(e.code())))?;
        let bytes = Zeroizing::new(bytes);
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
        let _ = quietly(|| remove(service, account));
    }

    /// Deletes the item, whichever build made it. macOS refuses to delete
    /// another build's item by its name (`SecItemDelete`), but not the item
    /// itself, found by its attributes.
    fn remove(service: &str, account: &str) -> Result<(), LoginError> {
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(service)
            .account(account)
            .load_refs(true)
            .limit(Limit::All)
            .search();
        for item in found.unwrap_or_default() {
            if let SearchResult::Ref(Reference::KeychainItem(item)) = item {
                item.delete();
            }
        }
        // The delete above does not say how it went.
        if has(service, account) {
            return Err(LoginError::Refused);
        }
        Ok(())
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

    /// What another build's item holds here: macOS refuses it.
    const FOREIGN: &str = "\0another build's";

    /// The item becomes one an earlier version made.
    #[cfg(test)]
    pub fn made_by_another_build(service: &str, account: &str) {
        let _ = store(service, account, FOREIGN);
    }

    pub fn store(service: &str, account: &str, password: &str) -> Result<(), LoginError> {
        let mut m = items().lock().unwrap_or_else(|p| p.into_inner());
        m.insert(key(service, account), password.to_string());
        Ok(())
    }

    pub fn read(service: &str, account: &str) -> Result<Zeroizing<String>, LoginError> {
        let m = items().lock().unwrap_or_else(|p| p.into_inner());
        match m.get(&key(service, account)) {
            None => Err(LoginError::Missing),
            Some(p) if p == FOREIGN => Err(LoginError::Refused),
            Some(p) => Ok(Zeroizing::new(p.clone())),
        }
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
        // It would have had to ask, or was told no.
        assert_eq!(classify(-25308), LoginError::Refused);
        assert_eq!(classify(-25293), LoginError::Refused);
        assert_eq!(classify(-128), LoginError::Refused);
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
    fn an_item_of_an_earlier_version_is_refused_until_it_is_stored_again() {
        let id = Uuid::new_v4();
        store(id, "correct horse battery").unwrap();
        assert!(!was_refused(id));
        imp::made_by_another_build(SERVICE, &account(id));
        assert_eq!(unlock(id).err(), Some(LoginError::Refused));
        // Still there, and known to need the password once.
        assert!(has(id));
        assert!(was_refused(id));
        store(id, "correct horse battery").unwrap();
        assert!(!was_refused(id));
        assert_eq!(&*unlock(id).unwrap(), "correct horse battery");
        forget(id);
    }

    /// The real login keychain, with an item another program made, as an
    /// earlier version's is to macOS. A prompt would wait for a click: on
    /// GitHub's Mac this test would hang. Run by hand or by CI only, since
    /// it touches the user's keychain (a test service, cleaned up).
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "uses the real login keychain"]
    fn another_programs_item_is_refused_without_a_prompt_and_can_be_replaced() {
        const TEST: &str = "io.github.stevy2191.opnterm.test.login";
        let others = |id: &str| {
            let made = std::process::Command::new("/usr/bin/security")
                .args(["add-generic-password", "-s", TEST, "-a", id])
                .args(["-w", "made-up", "-T", "/usr/bin/security"])
                .status()
                .unwrap();
            assert!(made.success(), "could not make the test item");
            assert!(imp::has(TEST, id));
        };
        // This build's own item: kept, read, changed, read.
        let own = Uuid::new_v4().to_string();
        for text in ["one", "two"] {
            assert_eq!(imp::store(TEST, &own, text), Ok(()), "own item");
            assert_eq!(imp::read(TEST, &own).as_deref(), Ok(&text.to_string()));
        }
        imp::forget(TEST, &own);
        assert!(!imp::has(TEST, &own), "own item still there");
        // Another build's: refused, then replaced.
        let id = Uuid::new_v4().to_string();
        others(&id);
        assert_eq!(imp::read(TEST, &id).err(), Some(LoginError::Refused));
        assert_eq!(imp::store(TEST, &id, "made-up-too"), Ok(()), "replace");
        let read = imp::read(TEST, &id);
        assert_eq!(read.as_deref(), Ok(&"made-up-too".to_string()));
        imp::forget(TEST, &id);
        assert!(!imp::has(TEST, &id), "replaced item still there");
        // The setting turned off right after an update.
        others(&id);
        imp::forget(TEST, &id);
        assert!(!imp::has(TEST, &id), "the other build's item still there");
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
