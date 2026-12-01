// SPDX-License-Identifier: GPL-3.0-or-later
//! Proxy commands (like OpenSSH's ProxyCommand): a command run on this
//! computer whose input and output carry the connection to a host, for
//! example `cloudflared access ssh --hostname %h`.
//!
//! The command runs through `/bin/sh -c` after its tokens are replaced:
//! `%h` (the host's address), `%p` (its port), `%r` (the user name) and
//! `%%`. The values put in are limited to characters that mean nothing to
//! the shell, so a host's address can never add commands of its own.

/// The longest command accepted.
pub const MAX_COMMAND_LEN: usize = 4096;

/// Why a proxy command cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyCommandError {
    Empty,
    TooLong,
    /// Line breaks and other control characters.
    ControlCharacter,
    /// A `%` token other than `%h`, `%p`, `%r` and `%%` (shown as written).
    UnknownToken(String),
    /// The value for a token has characters that are not allowed in it
    /// (the token, e.g. `%h`).
    UnsafeValue(&'static str),
    /// `%r` is used, but there is no user name (Telnet).
    NoUser,
}

impl std::fmt::Display for ProxyCommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("enter the command"),
            Self::TooLong => write!(f, "the command is longer than {MAX_COMMAND_LEN} characters"),
            Self::ControlCharacter => f.write_str("the command must be on one line"),
            Self::UnknownToken(t) => write!(
                f,
                "the command uses {t}; only %h (address), %p (port), %r (user) and %% work"
            ),
            Self::UnsafeValue("%h") => {
                f.write_str("the host address has characters that cannot be passed to a command")
            }
            Self::UnsafeValue("%r") => {
                f.write_str("the user name has characters that cannot be passed to a command")
            }
            Self::UnsafeValue(t) => write!(f, "the value for {t} cannot be passed to a command"),
            Self::NoUser => {
                f.write_str("the command uses %r, but this connection has no user name")
            }
        }
    }
}

impl std::error::Error for ProxyCommandError {}

/// Checks a command as typed (before its tokens are replaced).
pub fn validate_proxy_command(command: &str) -> Result<(), ProxyCommandError> {
    let command = command.trim();
    if command.is_empty() {
        return Err(ProxyCommandError::Empty);
    }
    if command.len() > MAX_COMMAND_LEN {
        return Err(ProxyCommandError::TooLong);
    }
    if command.chars().any(char::is_control) {
        return Err(ProxyCommandError::ControlCharacter);
    }
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        match chars.next() {
            Some('h' | 'p' | 'r' | '%') => {}
            Some(other) => return Err(ProxyCommandError::UnknownToken(format!("%{other}"))),
            None => return Err(ProxyCommandError::UnknownToken("%".into())),
        }
    }
    Ok(())
}

/// A host address safe to put in a command: letters, digits, `.`, `-`,
/// `_` and `:` (IPv6).
fn safe_address(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
}

/// A user name safe to put in a command.
fn safe_user(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@' | '+'))
}

/// The command to run, with its tokens replaced.
pub fn expand_proxy_command(
    command: &str,
    address: &str,
    port: u16,
    user: Option<&str>,
) -> Result<String, ProxyCommandError> {
    validate_proxy_command(command)?;
    let mut out = String::new();
    let mut chars = command.trim().chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            Some('h') => {
                let a = address.trim();
                if !safe_address(a) {
                    return Err(ProxyCommandError::UnsafeValue("%h"));
                }
                out.push_str(a);
            }
            Some('p') => out.push_str(&port.to_string()),
            Some('r') => {
                let u = user.ok_or(ProxyCommandError::NoUser)?;
                if !safe_user(u) {
                    return Err(ProxyCommandError::UnsafeValue("%r"));
                }
                out.push_str(u);
            }
            // validate_proxy_command refused anything else.
            _ => unreachable!("checked above"),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks() {
        assert_eq!(validate_proxy_command("ssh -W %h:%p gw"), Ok(()));
        assert_eq!(validate_proxy_command("echo 100%%"), Ok(()));
        assert_eq!(validate_proxy_command("  "), Err(ProxyCommandError::Empty));
        assert_eq!(
            validate_proxy_command("nc %h %p\nrm x"),
            Err(ProxyCommandError::ControlCharacter)
        );
        assert_eq!(
            validate_proxy_command("ssh -W %h:%p %n"),
            Err(ProxyCommandError::UnknownToken("%n".into()))
        );
        assert_eq!(
            validate_proxy_command("nc %h 1%"),
            Err(ProxyCommandError::UnknownToken("%".into()))
        );
        assert_eq!(
            validate_proxy_command(&"x".repeat(MAX_COMMAND_LEN + 1)),
            Err(ProxyCommandError::TooLong)
        );
        assert_eq!(
            ProxyCommandError::UnknownToken("%n".into()).to_string(),
            "the command uses %n; only %h (address), %p (port), %r (user) and %% work"
        );
    }

    #[test]
    fn expansion() {
        assert_eq!(
            expand_proxy_command("ssh -l %r -W %h:%p gw 100%%", "db.lan", 2222, Some("ops")),
            Ok("ssh -l ops -W db.lan:2222 gw 100%".into())
        );
        assert_eq!(
            expand_proxy_command("nc %h %p", "fd00::1", 22, None),
            Ok("nc fd00::1 22".into())
        );
        assert_eq!(
            expand_proxy_command("nc %h %p", "x;rm -rf ~", 22, None),
            Err(ProxyCommandError::UnsafeValue("%h"))
        );
        assert_eq!(
            expand_proxy_command("nc %h %p", "-oProxyCommand=x", 22, None),
            Err(ProxyCommandError::UnsafeValue("%h"))
        );
        assert_eq!(
            expand_proxy_command("ssh %r@gw", "h", 22, Some("$(id)")),
            Err(ProxyCommandError::UnsafeValue("%r"))
        );
        assert_eq!(
            expand_proxy_command("ssh %r@gw", "h", 22, None),
            Err(ProxyCommandError::NoUser)
        );
        // Without the token, the values are not checked.
        assert_eq!(
            expand_proxy_command("nc gw 22", "anything goes", 22, None),
            Ok("nc gw 22".into())
        );
    }
}
