// SPDX-License-Identifier: GPL-3.0-or-later
//! "Unlock with my computer login" (Settings > Security, off by default): the
//! rules for when the local workspace locks and unlocks with the computer.
//!
//! The decisions live here so they can be tested; the app feeds in what the
//! system reports (`opnterm-sysevents`) and acts on the answer. The secret
//! itself is kept by `opnterm_vault::login_unlock`.

use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::WorkspaceKind;

use crate::appdata::AppData;

/// Shown on the unlock dialog when the keychain item could not be read.
pub const FALLBACK_NOTE: &str =
    "Could not unlock with your computer login. Enter your master password.";

/// What the computer did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComputerEvent {
    /// About to sleep.
    WillSleep,
    /// The screen locked, or the user switched to another account.
    ScreenLocked,
    /// The screen unlocked.
    ScreenUnlocked,
    /// Woke from sleep (a wake-up check or the system's notification).
    Woke,
}

/// What the app should do about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginAction {
    Nothing,
    /// Lock the vaults now, without waiting.
    Lock,
    /// Unlock the local workspace from the keychain item.
    Unlock,
}

/// Follows whether the screen is locked, so a wake-up behind the lock
/// screen does not unlock early.
#[derive(Debug, Default)]
pub struct LoginTracker {
    screen_locked: bool,
}

impl LoginTracker {
    /// `login_unlock` is the new setting, `lock_on_sleep` the existing one.
    /// Locking happens when either is on; unlocking only with `login_unlock`.
    pub fn on_event(
        &mut self,
        event: ComputerEvent,
        login_unlock: bool,
        lock_on_sleep: bool,
    ) -> LoginAction {
        let lock = if login_unlock || lock_on_sleep {
            LoginAction::Lock
        } else {
            LoginAction::Nothing
        };
        match event {
            ComputerEvent::WillSleep => lock,
            ComputerEvent::ScreenLocked => {
                self.screen_locked = true;
                lock
            }
            ComputerEvent::ScreenUnlocked => {
                self.screen_locked = false;
                if login_unlock {
                    LoginAction::Unlock
                } else {
                    LoginAction::Nothing
                }
            }
            // Sleeping without a lock screen: waking is the unlock. Behind
            // a lock screen the screen-unlocked event does it.
            ComputerEvent::Woke => {
                if login_unlock && !self.screen_locked {
                    LoginAction::Unlock
                } else {
                    LoginAction::Nothing
                }
            }
        }
    }
}

/// Whether the app should try the keychain at start.
pub fn unlock_at_start(login_unlock: bool, has_item: bool) -> bool {
    login_unlock && has_item
}

/// What to do at start when the setting is on and the read failed: ask for
/// the password and say why. The setting stays on.
pub fn start_note(login_unlock: bool, read_failed: bool) -> Option<&'static str> {
    (login_unlock && read_failed).then_some(FALLBACK_NOTE)
}

impl AppData {
    /// The workspaces this feature applies to: local ones only. A server
    /// account's workspaces never use it.
    pub fn login_unlock_workspaces(&self) -> Vec<WorkspaceId> {
        self.workspaces()
            .iter()
            .filter(|w| matches!(w.kind, WorkspaceKind::Local) && self.account_of(w.id).is_none())
            .map(|w| w.id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ComputerEvent::*;
    use LoginAction::*;

    fn run(events: &[ComputerEvent], login: bool, sleep: bool) -> Vec<LoginAction> {
        let mut t = LoginTracker::default();
        events
            .iter()
            .map(|e| t.on_event(*e, login, sleep))
            .collect()
    }

    #[test]
    fn off_behaves_like_lock_on_sleep_alone() {
        assert_eq!(
            run(
                &[WillSleep, ScreenLocked, ScreenUnlocked, Woke],
                false,
                true
            ),
            [Lock, Lock, Nothing, Nothing]
        );
        assert_eq!(
            run(
                &[WillSleep, ScreenLocked, ScreenUnlocked, Woke],
                false,
                false
            ),
            [Nothing; 4]
        );
    }

    #[test]
    fn on_locks_even_when_lock_on_sleep_is_off() {
        assert_eq!(run(&[WillSleep, ScreenLocked], true, false), [Lock, Lock]);
    }

    #[test]
    fn screen_unlock_unlocks_only_when_on() {
        assert_eq!(run(&[ScreenUnlocked], true, false), [Unlock]);
        assert_eq!(run(&[ScreenUnlocked], false, true), [Nothing]);
    }

    #[test]
    fn wake_behind_the_lock_screen_waits_for_the_screen_unlock() {
        assert_eq!(
            run(&[ScreenLocked, WillSleep, Woke, ScreenUnlocked], true, true),
            [Lock, Lock, Nothing, Unlock]
        );
    }

    #[test]
    fn wake_without_a_lock_screen_unlocks() {
        assert_eq!(run(&[WillSleep, Woke], true, true), [Lock, Unlock]);
        assert_eq!(run(&[WillSleep, Woke], false, true), [Lock, Nothing]);
    }

    #[test]
    fn start_unlocks_only_with_the_setting_and_an_item() {
        assert!(unlock_at_start(true, true));
        assert!(!unlock_at_start(true, false));
        assert!(!unlock_at_start(false, true));
    }

    #[test]
    fn a_failed_read_shows_a_note_and_never_without_the_setting() {
        assert_eq!(start_note(true, true), Some(FALLBACK_NOTE));
        assert_eq!(start_note(true, false), None);
        assert_eq!(start_note(false, true), None);
        assert!(!FALLBACK_NOTE.contains("Mac"));
    }
}
