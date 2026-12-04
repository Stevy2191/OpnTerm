// SPDX-License-Identifier: GPL-3.0-or-later
//! Workspace names: what a name may be.

/// Longest workspace name, in characters.
pub const MAX_WORKSPACE_NAME: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    BadCharacter,
}

impl NameError {
    pub fn text(self) -> &'static str {
        match self {
            Self::Empty => "Enter a name.",
            Self::TooLong => "Use at most 64 characters.",
            Self::BadCharacter => "The name can't contain control characters.",
        }
    }
}

impl std::fmt::Display for NameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.text())
    }
}

/// The name, trimmed: 1 to 64 characters, no control characters.
pub fn validate_workspace_name(name: &str) -> Result<String, NameError> {
    let n = name.trim();
    if n.is_empty() {
        return Err(NameError::Empty);
    }
    if n.chars().count() > MAX_WORKSPACE_NAME {
        return Err(NameError::TooLong);
    }
    if n.chars().any(char::is_control) {
        return Err(NameError::BadCharacter);
    }
    Ok(n.to_string())
}
