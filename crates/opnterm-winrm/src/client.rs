// SPDX-License-Identifier: GPL-3.0-or-later
//! The WinRM library's client, set up the one way OpnTerm uses it.

use opnterm_core::secret::Secret;
use psrp_rs::{PsrpError, ReceiveLimits, RunspacePool, RunspacePoolBuilder, WinrmPsrpTransport};
use winrm_rs::{
    AuthMethod, EncryptionMode, SecretString, SoapError, WinrmClient, WinrmConfig,
    WinrmCredentials, WinrmError,
};

use crate::error::no_answer;
use crate::host::HostSide;
use crate::tunnel::{Tunnel, library_name};
use crate::watch::Watched;
use crate::{BoxFuture, WinRmError};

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
pub(crate) fn build(options: &WinRmOptions, tunnel: &Tunnel) -> Result<WinrmClient, WinRmError> {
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

/// The settings every runspace pool has: one runspace, so that one command
/// runs at a time, and limits on what the host can make us keep.
pub(crate) fn pool(side: &HostSide) -> RunspacePoolBuilder {
    let limits = ReceiveLimits::default()
        .with_max_message_size(16 * 1024 * 1024)
        .with_max_pipeline_size(256 * 1024 * 1024);
    RunspacePoolBuilder::new()
        .host_arc(side.host.clone())
        .host_info(side.host.host_info())
        .receive_limits(limits)
}

pub(crate) type Pool<'c> = RunspacePool<Watched<WinrmPsrpTransport<'c>>>;

/// Signs in and opens a runspace pool.
///
/// Boxed: the compiler can't otherwise see that a task may hold it.
pub(crate) fn open<'a, 'c: 'a>(
    client: &'c WinrmClient,
    options: &'a WinRmOptions,
    tunnel: &'a Tunnel,
    side: &'a HostSide,
) -> BoxFuture<'a, Result<Pool<'c>, WinRmError>> {
    let opening = async {
        // What `RunspacePoolBuilder::open_winrm` does, with `Watched` between.
        let info = side.host.host_info();
        let (id, creation) =
            RunspacePool::<WinrmPsrpTransport<'_>>::build_creation_fragments_with_host_info(
                1, 1, &info,
            )?;
        let host = library_name(&options.address);
        let transport = WinrmPsrpTransport::open(client, &host, &creation).await?;
        let transport = Watched::new(transport, side.calls.clone());
        pool(side).open_from_transport(transport, id).await
    };
    Box::pin(async { opening.await.map_err(|e| explain(&e, options, tunnel)) })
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
