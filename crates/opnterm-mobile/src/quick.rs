// SPDX-License-Identifier: GPL-3.0-or-later
//! The Quick connect sheet (#103): an address, a port, a user name and a
//! password or key; saved to the hosts, or kept in memory for this
//! connection only.

use opnterm_core::ids::CredentialId;
use opnterm_core::model::{Credential, CredentialChoice, CredentialKind, Protocol};
use opnterm_core::quick::QuickTarget;
use opnterm_core::secret::Secret;

use crate::core::{Core, HostInfo, HostInput, QUICK};
use crate::error::MobileError;
use crate::networks::NetworkChoice;

/// What the sheet holds.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuickInput {
    pub address: String,
    pub port: Option<u16>,
    /// "ssh", "telnet" or "winrm" (PowerShell, over HTTPS).
    pub protocol: String,
    pub username: String,
    /// A password, or empty to be asked.
    pub password: String,
    /// A private key (OpenSSH or PEM) instead of the password, or empty.
    pub private_key: String,
    pub passphrase: String,
    /// Save to my hosts: kept after connecting.
    pub save: bool,
}

#[uniffi::export]
impl Core {
    /// The host to connect for the Quick connect sheet: saved to the
    /// Local workspace (or the one given) when `save`, otherwise kept in
    /// memory until the app closes.
    pub fn quick_connect(
        &self,
        input: QuickInput,
        workspace_id: Option<String>,
    ) -> Result<HostInfo, MobileError> {
        let address = input.address.trim().to_string();
        if address.is_empty() {
            return Err(MobileError::Invalid("Enter a host or IP address".into()));
        }
        let protocol = match input.protocol.as_str() {
            "telnet" => Protocol::Telnet,
            "winrm" => Protocol::WinRm,
            _ => Protocol::Ssh,
        };
        let key = match protocol {
            // It signs in with a password only.
            Protocol::WinRm => String::new(),
            _ => input.private_key.trim().to_string(),
        };
        if !key.is_empty() {
            let pass = (!input.passphrase.is_empty()).then_some(input.passphrase.as_str());
            opnterm_ssh::keys::public_key_of(&key, pass).map_err(crate::keys::key_error)?;
        }
        if input.save {
            let id = self.save_host(HostInput {
                id: None,
                name: String::new(),
                address,
                port: input.port,
                protocol: input.protocol.clone(),
                username: input.username.clone(),
                password: (!input.password.is_empty()).then(|| input.password.clone()),
                network: NetworkChoice::Inherit,
                workspace_id,
                tmux: None,
                private_key: (!key.is_empty()).then(|| key.clone()),
                key_passphrase: (!key.is_empty()).then(|| input.passphrase.clone()),
                jump_host_id: None,
                about: None,
                credential_id: None,
                sections: None,
                winrm_http: None,
            })?;
            return self
                .hosts()?
                .into_iter()
                .find(|h| h.id == id)
                .ok_or(MobileError::NotFound);
        }
        let user = input.username.trim();
        let t = QuickTarget {
            user: (!user.is_empty()).then(|| user.to_string()),
            host: address,
            port: input.port.filter(|p| Some(*p) != protocol.default_port()),
            protocol,
            winrm: Default::default(),
        };
        let id = format!("{QUICK}{}", t.text());
        let mut info = self.quick_host(t.text()).ok_or(MobileError::Locked)?;
        info.id = id.clone();
        let data = self.data();
        let ws = Self::unlocked_local(&data)?;
        drop(data);
        let mut host = opnterm_core::quick::quick_host(&t, ws);
        let signs_in = matches!(protocol, Protocol::Ssh | Protocol::WinRm);
        if signs_in && (!input.password.is_empty() || !key.is_empty()) {
            let kind = if key.is_empty() {
                CredentialKind::VaultPassword {
                    password: Secret::from(input.password),
                }
            } else {
                CredentialKind::VaultKey {
                    private_key: Secret::from(key),
                    passphrase: (!input.passphrase.is_empty())
                        .then(|| Secret::from(input.passphrase)),
                }
            };
            host.settings.credential = CredentialChoice::Own(Box::new(Credential {
                notes: String::new(),
                id: CredentialId::new(),
                workspace: ws,
                name: format!("{} login", host.name),
                username: user.to_string(),
                domain: None,
                kind,
            }));
        }
        self.quick_hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, host);
        Ok(info)
    }
}
