// SPDX-License-Identifier: GPL-3.0-or-later
//! "Forgot master password" for a server account: the email, the recovery
//! key and a new master password (and a two-factor code when the account has
//! two-factor sign-in on), then the new recovery key the reset made, shown
//! once. The reset itself (`opnterm_sync::reset_with_recovery_key`) runs on
//! the app's runtime; this only checks the input and takes its result.

use opnterm_proto::normalize_email;
use opnterm_sync::SyncError;

use crate::unlock::check_new_password;
use crate::vault_flow::password_issue_text;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecoverStep {
    /// Email, recovery key, new password (and code).
    #[default]
    Form,
    /// The password was reset: the new recovery key, shown once.
    NewKey,
}

#[derive(Debug, Default)]
pub struct RecoverFlow {
    pub step: RecoverStep,
    pub busy: bool,
    pub error: Option<String>,
    /// The server said the account has two-factor sign-in: show the code
    /// field.
    pub needs_code: bool,
}

/// Checked input for the reset.
#[derive(Debug, PartialEq, Eq)]
pub struct RecoverInput {
    /// Normalized.
    pub email: String,
    pub code: Option<String>,
}

impl RecoverFlow {
    /// Checks the form; `Some` means the reset may start (busy until
    /// [`Self::reset_result`]).
    pub fn submit(
        &mut self,
        email: &str,
        recovery_key: &str,
        password: &str,
        confirm: &str,
        code: &str,
    ) -> Option<RecoverInput> {
        if self.busy || self.step != RecoverStep::Form {
            return None;
        }
        let Some(email) = normalize_email(email) else {
            self.error = Some(SyncError::BadEmail.user_message());
            return None;
        };
        if recovery_key.trim().is_empty() {
            self.error = Some("Enter your recovery key.".into());
            return None;
        }
        if let Err(issue) = check_new_password(password, confirm) {
            self.error = Some(password_issue_text(issue));
            return None;
        }
        let code = Some(code.trim().to_string()).filter(|c| !c.is_empty());
        if self.needs_code && code.is_none() {
            self.error = Some(SyncError::TwoFactorCodeNeeded.user_message());
            return None;
        }
        self.error = None;
        self.busy = true;
        Some(RecoverInput { email, code })
    }

    /// The reset's answer. `true`: done, the new recovery key is to be shown.
    pub fn reset_result(&mut self, r: Result<(), SyncError>) -> bool {
        self.busy = false;
        match r {
            Ok(()) => {
                self.error = None;
                self.step = RecoverStep::NewKey;
                true
            }
            Err(e) => {
                if e == SyncError::TwoFactorCodeNeeded {
                    self.needs_code = true;
                }
                self.error = Some(e.user_message());
                false
            }
        }
    }

    /// The new recovery key is on screen: the dialog must not close (or the
    /// app lock) until it was stored.
    pub fn shows_one_time_secret(&self) -> bool {
        self.step == RecoverStep::NewKey
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PW: &str = "a new long master password";

    #[test]
    fn checks_the_form_before_any_work() {
        let mut f = RecoverFlow::default();
        assert_eq!(f.submit("not an email", "KEY", PW, PW, ""), None);
        assert!(f.error.is_some());
        assert_eq!(f.submit("me@example.com", "  ", PW, PW, ""), None);
        assert_eq!(f.error.as_deref(), Some("Enter your recovery key."));
        assert_eq!(
            f.submit("me@example.com", "KEY", "short", "short", ""),
            None
        );
        assert_eq!(f.error.as_deref(), Some("Use at least 12 characters."));
        assert_eq!(f.submit("me@example.com", "KEY", PW, "other", ""), None);
        assert_eq!(f.error.as_deref(), Some("The two passwords do not match."));
        assert!(!f.busy);
        let input = f.submit(" Me@Example.com ", "KEY", PW, PW, " ").unwrap();
        assert_eq!(input.email, "me@example.com");
        assert_eq!(input.code, None);
        assert!(f.busy && f.error.is_none());
        // Not twice while it runs.
        assert_eq!(f.submit("me@example.com", "KEY", PW, PW, ""), None);
    }

    #[test]
    fn asks_for_a_code_when_the_server_wants_one() {
        let mut f = RecoverFlow::default();
        f.submit("me@example.com", "KEY", PW, PW, "").unwrap();
        assert!(!f.reset_result(Err(SyncError::TwoFactorCodeNeeded)));
        assert!(f.needs_code && !f.busy);
        assert_eq!(f.step, RecoverStep::Form);
        // Now a code is required.
        assert_eq!(f.submit("me@example.com", "KEY", PW, PW, ""), None);
        let input = f
            .submit("me@example.com", "KEY", PW, PW, "123 456")
            .unwrap();
        assert_eq!(input.code.as_deref(), Some("123 456"));
    }

    #[test]
    fn a_wrong_key_says_so_and_a_reset_shows_the_new_key() {
        let mut f = RecoverFlow::default();
        f.submit("me@example.com", "KEY", PW, PW, "").unwrap();
        assert!(!f.reset_result(Err(SyncError::RecoveryKeyWrong)));
        assert_eq!(f.error, Some(SyncError::RecoveryKeyWrong.user_message()));
        assert!(!f.shows_one_time_secret());
        f.submit("me@example.com", "KEY", PW, PW, "").unwrap();
        assert!(f.reset_result(Ok(())));
        assert_eq!(f.step, RecoverStep::NewKey);
        assert!(f.shows_one_time_secret() && f.error.is_none());
        // The form is done.
        assert_eq!(f.submit("me@example.com", "KEY", PW, PW, ""), None);
    }
}
