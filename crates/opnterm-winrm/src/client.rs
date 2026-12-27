// SPDX-License-Identifier: GPL-3.0-or-later
//! The WinRM library's client, set up the one way OpnTerm uses it.

use opnterm_core::secret::Secret;
use psrp_rs::{PsrpError, RunspacePool, RunspacePoolBuilder, WinrmPsrpTransport};
use winrm_rs::{
    AuthMethod, EncryptionMode, SecretString, SoapError, WinrmClient, WinrmConfig,
    WinrmCredentials, WinrmError,
};

use crate::WinRmError;
use crate::error::no_answer;
use crate::tunnel::{Tunnel, library_name};

pub struct WinRmOptions {
    pub address: String,
    pub port: u16,
    pub https: bool,
    pub username: String,
    pub domain: Option<String>,
    pub password: Secret,
    /// The certificate to accept, 64 lower-case hex digits. Needed with
    /// `https`.
    pub pin: Option<String>,
}

impl WinRmOptions {
    /// The user and the domain; `DOMAIN\user` holds both.
    fn account(&self) -> (&str, &str) {
        match (&self.domain, self.username.split_once('\\')) {
            (Some(domain), _) => (&self.username, domain),
            (None, Some((domain, user))) => (user, domain),
            (None, None) => (&self.username, ""),
        }
    }
}

/// A client whose every connection goes through `tunnel`.
pub fn build(options: &WinRmOptions, tunnel: &Tunnel) -> Result<WinrmClient, WinRmError> {
    let mut config = if options.https {
        WinrmConfig::https()
    } else {
        WinrmConfig::http()
    };
    config.port = Some(options.port);
    config.accept_invalid_certs = false;
    config.auth_method = AuthMethod::Ntlm;
    config.encryption = EncryptionMode::Auto;
    config.max_retries = 0;
    config.proxy = Some(SecretString::from(tunnel.proxy_url().expose()));
    let (user, domain) = options.account();
    let mut builder = WinrmClient::builder(config).credentials(WinrmCredentials::new(
        user,
        options.password.expose(),
        domain,
    ));
    if options.https {
        let pin = options.pin.as_deref().ok_or_else(|| {
            WinRmError::Io("The host's certificate has not been accepted.".into())
        })?;
        builder = builder.pin_server_certificate_sha256(pin);
    }
    builder
        .build()
        .map_err(|e| explain(&e.into(), options, tunnel))
}

/// The settings every runspace pool starts from.
pub fn pool() -> RunspacePoolBuilder {
    RunspacePoolBuilder::new()
}

/// Signs in and opens `builder`'s pool.
pub async fn open<'c>(
    client: &'c WinrmClient,
    options: &WinRmOptions,
    tunnel: &Tunnel,
    builder: RunspacePoolBuilder,
) -> Result<RunspacePool<WinrmPsrpTransport<'c>>, WinRmError> {
    builder
        .open_winrm(client, &library_name(&options.address))
        .await
        .map_err(|e| explain(&e, options, tunnel))
}

/// What the library's error means for a person.
///
/// The library has no kinds for a changed certificate or a host without NTLM,
/// only texts. Its version is fixed in `Cargo.toml` and tests cover both.
pub(crate) fn explain(error: &PsrpError, options: &WinRmOptions, tunnel: &Tunnel) -> WinRmError {
    if let PsrpError::Winrm(error) = error {
        match error {
            WinrmError::Authentication(text) if text.contains("pinned certificate check") => {
                return WinRmError::CertificateChanged;
            }
            WinrmError::AuthRejected(text) if text.contains("does not accept NTLM") => {
                return WinRmError::NtlmOff;
            }
            WinrmError::AuthRejected(_) => return WinRmError::SignIn,
            WinrmError::Soap(SoapError::Fault { code, .. })
                if code == "5" || code.contains("AccessDenied") =>
            {
                return WinRmError::NotAllowed;
            }
            WinrmError::Http(e) if e.is_connect() => {
                if let Some(e) = tunnel.dial_error() {
                    return if no_answer(&e) {
                        WinRmError::NoAnswer {
                            https: options.https,
                        }
                    } else {
                        WinRmError::Io(e.to_string())
                    };
                }
            }
            _ => {}
        }
    }
    WinRmError::Io(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(username: &str, domain: Option<&str>) -> WinRmOptions {
        WinRmOptions {
            address: "win-01".into(),
            port: 5986,
            https: true,
            username: username.into(),
            domain: domain.map(Into::into),
            password: "made-up".into(),
            pin: None,
        }
    }

    #[test]
    fn a_domain_in_the_username_is_split() {
        let of = |u, d| {
            let options = options(u, d);
            let (user, domain) = options.account();
            (user.to_owned(), domain.to_owned())
        };
        assert_eq!(of("CORP\\admin", None), ("admin".into(), "CORP".into()));
        assert_eq!(of("admin", Some("CORP")), ("admin".into(), "CORP".into()));
        assert_eq!(of("admin", None), ("admin".into(), String::new()));
        assert_eq!(
            of("admin@corp.example", None),
            ("admin@corp.example".into(), String::new())
        );
    }
}
