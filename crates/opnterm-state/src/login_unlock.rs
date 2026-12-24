// SPDX-License-Identifier: GPL-3.0-or-later
//! "Unlock with my computer login" (Settings > Security, off by default): the
//! rules for when the workspaces lock and unlock with the computer.
//!
//! The decisions live here so they can be tested; the app feeds in what the
//! system reports (`opnterm-sysevents`) and acts on the answer. The secret
//! itself is kept by `opnterm_vault::login_unlock`.

use opnterm_core::ids::WorkspaceId;

use crate::appdata::AppData;

/// Shown on the unlock dialog when the keychain item could not be read.
pub const FALLBACK_NOTE: &str =
    "Could not unlock with your computer login. Enter your master password.";

/// Shown there after an update: macOS lets only the version that kept the
/// password read it, so it is asked once and kept again.
pub const UPDATED_NOTE: &str = "OpnTerm was updated. Enter your master password once; after that \
     your computer login unlocks it again.";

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
    /// Unlock the workspaces from their keychain items.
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
/// the password and say why (`refused`: macOS did not let this version read
/// it). The setting stays on.
pub fn start_note(login_unlock: bool, read_failed: bool, refused: bool) -> Option<&'static str> {
    (login_unlock && read_failed).then_some(if refused { UPDATED_NOTE } else { FALLBACK_NOTE })
}

/// Whether to keep the master password just typed, for the next time: the
/// setting is on, the workspace is not left out, and there is no item yet or
/// macOS `refused` it.
pub fn keep_password(login_unlock: bool, left_out: bool, has_item: bool, refused: bool) -> bool {
    login_unlock && !left_out && (!has_item || refused)
}

impl AppData {
    /// The workspace whose keychain item unlocks `ws`: `ws` itself, or for
    /// a server workspace the first workspace of its account (an account's
    /// workspaces share one vault and one master password).
    pub fn login_unlock_key(&self, ws: WorkspaceId) -> WorkspaceId {
        self.account_of(ws)
            .and_then(|a| self.workspaces_of(a).first().copied())
            .unwrap_or(ws)
    }

    /// What this feature unlocks on this device: every workspace, local
    /// and server, one entry per server account (see
    /// [`Self::login_unlock_key`]), less those the user left out (`skip`).
    pub fn login_unlock_workspaces(&self, skip: &[WorkspaceId]) -> Vec<WorkspaceId> {
        let mut out: Vec<WorkspaceId> = Vec::new();
        for w in self.workspaces() {
            let key = self.login_unlock_key(w.id);
            if !out.contains(&key) && !skip.contains(&key) {
                out.push(key);
            }
        }
        out
    }

    /// The names of the workspaces that `key` unlocks, for the Security
    /// page ("Home lab, Work" for a server account with two).
    pub fn login_unlock_label(&self, key: WorkspaceId) -> String {
        self.workspaces()
            .iter()
            .filter(|w| self.login_unlock_key(w.id) == key)
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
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
        assert_eq!(start_note(true, true, false), Some(FALLBACK_NOTE));
        assert_eq!(start_note(true, false, false), None);
        assert_eq!(start_note(false, true, false), None);
        assert!(!FALLBACK_NOTE.contains("Mac"));
        // After an update the password is asked once, and the note says so.
        assert_eq!(start_note(true, true, true), Some(UPDATED_NOTE));
        assert_eq!(start_note(false, true, true), None);
    }

    #[test]
    fn the_password_is_kept_when_there_is_none_or_it_was_refused() {
        // (setting on, left out, has an item, the item was refused)
        assert!(keep_password(true, false, false, false));
        assert!(!keep_password(true, false, true, false));
        assert!(keep_password(true, false, true, true));
        assert!(!keep_password(true, true, true, true));
        assert!(!keep_password(false, false, false, true));
    }
}
