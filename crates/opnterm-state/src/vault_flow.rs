// SPDX-License-Identifier: GPL-3.0-or-later
//! First-run setup and unlock: what the dialogs show and which step comes
//! next. Key derivation itself runs elsewhere (on the app's runtime); these
//! state machines only take its results.

use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::{Workspace, WorkspaceKind};
use opnterm_core::words::THIS_COMPUTER_TITLE;
use opnterm_vault::{RecoveryKey, VaultError};

use crate::unlock::{PasswordIssue, check_new_password};

/// What the app shows at start-up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    /// No workspace yet: create the Local workspace and its vault.
    FirstRun,
    /// The only workspace: ask for its master password.
    Unlock(WorkspaceId),
    /// Several workspaces: nothing is asked; the Dashboard lists them
    /// ([`workspace_choices`]) and the user picks the one to unlock.
    Choose,
}

pub fn startup(workspaces: &[Workspace]) -> Startup {
    match workspaces {
        [] => Startup::FirstRun,
        [only] => Startup::Unlock(only.id),
        _ => Startup::Choose,
    }
}

/// Whether start-up opens the Dashboard tab. "On start, open: Dashboard"
/// does, and "Where I left off" until a workspace is unlocked (#147); with several workspaces and another choice, the locked
/// ones are unlocked from the sidebar instead (#130).
pub fn start_opens_dashboard(start: crate::StartScreen) -> bool {
    use crate::StartScreen as S;
    matches!(start, S::Dashboard | S::LastTabs)
}

/// One workspace as the Dashboard offers it while every workspace is
/// locked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceChoice {
    pub id: WorkspaceId,
    pub name: String,
    /// Where it lives: "This computer", or "you@example.com · server.example".
    pub place: String,
    pub unlocked: bool,
}

/// The workspaces to choose from, in the sidebar's order: this
/// computer's first, then each server account's.
pub fn workspace_choices(data: &crate::appdata::AppData) -> Vec<WorkspaceChoice> {
    let mut out: Vec<WorkspaceChoice> = data
        .workspaces()
        .iter()
        .map(|w| {
            let place = match &w.kind {
                WorkspaceKind::Local => THIS_COMPUTER_TITLE.to_string(),
                WorkspaceKind::Server { url } => {
                    let host = crate::sidebar::server_host(url);
                    match data.account_of(w.id).and_then(|a| data.account(a)) {
                        Some(a) => format!("{} \u{b7} {host}", a.email),
                        None => host,
                    }
                }
            };
            WorkspaceChoice {
                id: w.id,
                name: w.name.clone(),
                place,
                unlocked: data.is_unlocked(w.id),
            }
        })
        .collect();
    // Stable: the store's order within each group.
    out.sort_by_key(|c| {
        data.workspace(c.id)
            .is_some_and(|w| !matches!(w.kind, WorkspaceKind::Local))
    });
    out
}

/// Locking (⌘L or the auto-lock) does nothing while first-run setup is
/// open: the setup dialog holds the only copy of the recovery key and must
/// not be closed, and nothing is unlocked yet anyway.
pub fn lock_allowed(setup_open: bool, any_unlocked: bool) -> bool {
    !setup_open && any_unlocked
}

/// What a start-up failure window says.
pub fn startup_error_text(e: &crate::appdata::DataError) -> String {
    use opnterm_core::store::StoreError;
    match e {
        crate::appdata::DataError::Store(StoreError::NewerFormat { .. }) => {
            "This data was made by a newer version of OpnTerm. Update OpnTerm to open it.".into()
        }
        e => format!("OpnTerm could not open its data: {e}"),
    }
}

/// The text for a rejected new password.
pub fn password_issue_text(issue: PasswordIssue) -> String {
    match issue {
        PasswordIssue::TooShort { min } => {
            format!("Use at least {min} characters.")
        }
        PasswordIssue::Mismatch => "The two passwords do not match.".into(),
    }
}

/// Text for a failed unlock. Never says more than "wrong" for a wrong
/// password or key.
pub fn unlock_error_text(e: &VaultError, with_recovery: bool) -> String {
    match e {
        VaultError::WrongPassword | VaultError::Tampered => {
            if with_recovery {
                "That recovery key does not unlock this vault.".into()
            } else {
                "Wrong password. Try again.".into()
            }
        }
        VaultError::Malformed | VaultError::Kdf(_) => {
            "The vault data is damaged and cannot be unlocked.".into()
        }
    }
}

// ----- first run -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStep {
    /// Choose the master password.
    Password,
    /// The vault is being created.
    Creating,
    /// Show the recovery key; Continue needs "I've stored it".
    Recovery { stored: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupFlow {
    pub step: SetupStep,
    pub error: Option<String>,
}

impl Default for SetupFlow {
    fn default() -> Self {
        SetupFlow {
            step: SetupStep::Password,
            error: None,
        }
    }
}

impl SetupFlow {
    /// Checks the new password. `true`: create the vault now.
    pub fn submit(&mut self, password: &str, confirm: &str) -> bool {
        if self.step != SetupStep::Password {
            return false;
        }
        match check_new_password(password, confirm) {
            Ok(()) => {
                self.error = None;
                self.step = SetupStep::Creating;
                true
            }
            Err(issue) => {
                self.error = Some(password_issue_text(issue));
                false
            }
        }
    }

    /// The vault was created (`Ok`) or creating it failed.
    pub fn created(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.error = None;
                self.step = SetupStep::Recovery { stored: false };
            }
            Err(e) => {
                self.error = Some(format!("Could not create the vault: {e}"));
                self.step = SetupStep::Password;
            }
        }
    }

    pub fn toggle_stored(&mut self) {
        if let SetupStep::Recovery { stored } = &mut self.step {
            *stored = !*stored;
        }
    }

    pub fn can_continue(&self) -> bool {
        self.step == SetupStep::Recovery { stored: true }
    }
}

/// The recovery key as a text file the user can keep.
pub fn recovery_file_text(display: &str, workspace: &str) -> String {
    format!(
        "OpnTerm recovery key for the workspace \u{201c}{workspace}\u{201d}\n\n{display}\n\n\
         Keep this somewhere safe and offline. It unlocks the vault if you forget\n\
         the master password. Anyone who has it can read your saved passwords.\n"
    )
}

// ----- unlock -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlockStep {
    /// Master password.
    Password,
    /// Recovery key.
    Recovery,
    /// Unlocked with the recovery key: a new master password is required.
    NewPassword,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnlockFlow {
    pub step: UnlockStep,
    /// A derivation or save is running; input is ignored.
    pub busy: bool,
    pub error: Option<String>,
}

impl Default for UnlockFlow {
    fn default() -> Self {
        UnlockFlow {
            step: UnlockStep::Password,
            busy: false,
            error: None,
        }
    }
}

impl UnlockFlow {
    /// `true`: derive the key from `password` now.
    pub fn submit_password(&mut self, password: &str) -> bool {
        if self.busy || self.step != UnlockStep::Password {
            return false;
        }
        if password.is_empty() {
            self.error = Some("Enter your master password.".into());
            return false;
        }
        self.error = None;
        self.busy = true;
        true
    }

    pub fn use_recovery(&mut self) {
        if !self.busy && self.step == UnlockStep::Password {
            self.step = UnlockStep::Recovery;
            self.error = None;
        }
    }

    pub fn use_password(&mut self) {
        if !self.busy && self.step == UnlockStep::Recovery {
            self.step = UnlockStep::Password;
            self.error = None;
        }
    }

    /// Parses a typed recovery key. `Some`: try it now.
    pub fn submit_recovery(&mut self, text: &str) -> Option<RecoveryKey> {
        if self.busy || self.step != UnlockStep::Recovery {
            return None;
        }
        match RecoveryKey::parse(text) {
            Ok(k) => {
                self.error = None;
                self.busy = true;
                Some(k)
            }
            Err(_) => {
                self.error = Some("That is not a valid recovery key. Check it for typos.".into());
                None
            }
        }
    }

    /// The result of trying the password or recovery key. Returns `true`
    /// when the vault is unlocked and the dialog can close (password), and
    /// `false` otherwise (an error, or the new-password step).
    pub fn unlock_result(&mut self, result: Result<(), VaultError>) -> bool {
        self.busy = false;
        match (result, self.step) {
            (Ok(()), UnlockStep::Recovery) => {
                self.error = None;
                self.step = UnlockStep::NewPassword;
                false
            }
            (Ok(()), _) => {
                self.error = None;
                true
            }
            (Err(e), step) => {
                self.error = Some(unlock_error_text(&e, step == UnlockStep::Recovery));
                false
            }
        }
    }

    /// Checks the forced new password. `true`: re-seal the vault now.
    pub fn submit_new_password(&mut self, password: &str, confirm: &str) -> bool {
        if self.busy || self.step != UnlockStep::NewPassword {
            return false;
        }
        match check_new_password(password, confirm) {
            Ok(()) => {
                self.error = None;
                self.busy = true;
                true
            }
            Err(issue) => {
                self.error = Some(password_issue_text(issue));
                false
            }
        }
    }

    /// The new password was saved (`Ok`) or saving failed.
    pub fn new_password_result(&mut self, result: Result<(), String>) -> bool {
        self.busy = false;
        match result {
            Ok(()) => {
                self.error = None;
                true
            }
            Err(e) => {
                self.error = Some(format!("Could not save the new password: {e}"));
                false
            }
        }
    }
}

// ----- change password (Settings) -----

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangePasswordFlow {
    pub busy: bool,
    pub error: Option<String>,
    pub done: bool,
}

impl ChangePasswordFlow {
    /// `true`: verify `current` and re-seal with `new` now.
    pub fn submit(&mut self, current: &str, new: &str, confirm: &str) -> bool {
        if self.busy || self.done {
            return false;
        }
        if current.is_empty() {
            self.error = Some("Enter your current master password.".into());
            return false;
        }
        if let Err(issue) = check_new_password(new, confirm) {
            self.error = Some(password_issue_text(issue));
            return false;
        }
        self.error = None;
        self.busy = true;
        true
    }

    pub fn result(&mut self, result: Result<(), ChangePasswordError>) {
        self.busy = false;
        match result {
            Ok(()) => {
                self.error = None;
                self.done = true;
            }
            Err(ChangePasswordError::Vault(e)) => {
                self.error = Some(match e {
                    VaultError::WrongPassword | VaultError::Tampered => {
                        "The current password is wrong.".into()
                    }
                    e => unlock_error_text(&e, false),
                })
            }
            Err(ChangePasswordError::Save(e)) => {
                self.error = Some(format!("Could not save the new password: {e}"))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangePasswordError {
    Vault(VaultError),
    Save(String),
}

#[cfg(test)]
mod start_tab_tests {
    use super::*;
    use crate::StartScreen;

    #[test]
    fn only_the_dashboard_choice_opens_the_dashboard() {
        assert!(start_opens_dashboard(StartScreen::Dashboard));
        assert!(start_opens_dashboard(StartScreen::LastTabs));
        assert!(!start_opens_dashboard(StartScreen::LocalShell));
        assert!(!start_opens_dashboard(StartScreen::Nothing));
    }
}
