// SPDX-License-Identifier: GPL-3.0-or-later
use std::fmt;

/// Why a Windows host can't be used. The texts are the ones the apps show.
/// None of them holds a password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WinRmError {
    NoAnswer { https: bool },
    CertificateChanged,
    SignIn,
    NotAllowed,
    NtlmOff,
    Io(String),
}

impl fmt::Display for WinRmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoAnswer { https: true } => {
                "Nothing answered on the HTTPS port. Windows Server listens only on HTTP \
                 until a certificate is set up."
            }
            Self::NoAnswer { https: false } => {
                "Nothing answered on the HTTP port. Check that PowerShell remoting is on \
                 and that the firewall lets it in."
            }
            Self::CertificateChanged => {
                "The host's certificate is not the one you accepted. Nothing was sent."
            }
            Self::SignIn => {
                "Windows refused the sign-in. Check the username, the domain and the password."
            }
            Self::NotAllowed => {
                "Windows accepted the password but refused the session. A local account other \
                 than Administrator needs the LocalAccountTokenFilterPolicy setting, or \
                 membership of Remote Management Users."
            }
            Self::NtlmOff => {
                "This host does not accept NTLM sign-in, and OpnTerm does not support \
                 Kerberos yet."
            }
            Self::Io(text) => text,
        })
    }
}

impl std::error::Error for WinRmError {}

/// True for the errors of a host where nothing answered.
pub(crate) fn no_answer(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{ConnectionRefused, HostUnreachable, NetworkUnreachable, TimedOut};
    matches!(
        error.kind(),
        ConnectionRefused | HostUnreachable | NetworkUnreachable | TimedOut
    )
}

#[cfg(test)]
mod tests {
    use super::WinRmError::*;

    #[test]
    fn the_texts_say_what_to_do() {
        for (error, text) in [
            (
                NoAnswer { https: true },
                "Nothing answered on the HTTPS port. Windows Server listens only on HTTP until a certificate is set up.",
            ),
            (
                SignIn,
                "Windows refused the sign-in. Check the username, the domain and the password.",
            ),
            (
                NotAllowed,
                "Windows accepted the password but refused the session. A local account other than Administrator needs the LocalAccountTokenFilterPolicy setting, or membership of Remote Management Users.",
            ),
            (
                NtlmOff,
                "This host does not accept NTLM sign-in, and OpnTerm does not support Kerberos yet.",
            ),
        ] {
            assert_eq!(error.to_string(), text);
        }
    }
}
