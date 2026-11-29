// SPDX-License-Identifier: GPL-3.0-or-later
pub const MIN_PASSWORD_CHARS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordIssue {
    TooShort { min: usize },
    Mismatch,
}

pub fn check_new_password(pw: &str, confirm: &str) -> Result<(), PasswordIssue> {
    if pw.chars().count() < MIN_PASSWORD_CHARS {
        return Err(PasswordIssue::TooShort {
            min: MIN_PASSWORD_CHARS,
        });
    }
    if pw != confirm {
        return Err(PasswordIssue::Mismatch);
    }
    Ok(())
}
