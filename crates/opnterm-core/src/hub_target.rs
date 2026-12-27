// SPDX-License-Identifier: GPL-3.0-or-later
//! What a server needs to connect to a host by itself, worked out from the
//! host's workspace: its address and login, the keys trusted for it, and
//! the hosts to go through. The apps and the server (#131) use the same
//! code, so a host means the same everywhere.

use crate::algorithms::AlgorithmPolicy;
use crate::forms::FieldError;
use crate::forward::PortForward;
use crate::ids::WorkspaceId;
use crate::inherit::{
    EffectiveSettings, ResolvedCredential, folder_chain, resolve, through_server,
};
use crate::jump::{JumpError, JumpHop, jump_chain};
use crate::model::{CredentialKind, Host, Protocol, WinRmLink, Workspace};
use crate::repo::{KnownHostEntry, WorkspaceSnapshot};
use opnterm_proto::server_sessions as ss;
use opnterm_proto::sharing::is_guest_workspace;
use zeroize::Zeroizing;

/// What the server connects for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetUse {
    /// A session someone opens. A host with port forwards is left to the
    /// device, where they run.
    Session,
    /// A tunnel, a check or a scheduled snippet: nobody's device is part
    /// of it.
    Unattended,
}

/// `host`'s settings with what its folders and the workspace pass down.
pub fn effective(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> EffectiveSettings {
    let chain = folder_chain(&snap.folders, host.folder);
    resolve(host, &chain, ws, &snap.credentials)
}

/// The hosts to go through to reach `host`, each with its own settings.
pub fn jump_hops(
    host: &Host,
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
) -> Result<Vec<JumpHop>, JumpError> {
    let chain = jump_chain(host, &snap.hosts, |h| {
        effective(h, snap, ws).jump_host.value
    })?;
    Ok(chain
        .into_iter()
        .map(|h| JumpHop {
            host: h.clone(),
            settings: effective(h, snap, ws),
        })
        .collect())
}

/// What the server needs to run `host` by itself, or why it can't.
pub fn target_for(
    host: &Host,
    snap: &WorkspaceSnapshot,
    ws: &Workspace,
    use_: TargetUse,
) -> Result<ss::Target, String> {
    if use_ == TargetUse::Session && starts_forwards(host) {
        return Err(has_forwards(&host.name));
    }
    target_through(
        host,
        &effective(host, snap, ws),
        &jump_hops(host, snap, ws),
        &snap.known_hosts,
    )
}

/// Whether only the server connects to the hosts of `ws`: they are other
/// people's, shared one by one (#131), and no device has their login.
pub fn server_only(ws: WorkspaceId) -> bool {
    is_guest_workspace(ws.0)
}

/// Said when such a host would be connected to from the device.
pub const SERVER_ONLY: &str = "only the server connects to a host that someone shared with you";

/// Whether the server makes `host`'s connections: its workspace is on one,
/// and the server can sign in to it by itself. `settings`
/// and `jumps`: from [`effective`] and [`jump_hops`]. A terminal on a
/// device that starts the host's port forwards stays on that device (see
/// [`starts_forwards`]).
pub fn server_runs(
    host: &Host,
    settings: &EffectiveSettings,
    jumps: &Result<Vec<JumpHop>, JumpError>,
    ws: &Workspace,
) -> bool {
    server_only(ws.id) || through_server(ws) && target_through(host, settings, jumps, &[]).is_ok()
}

/// Whether opening a terminal on `host` starts port forwards on the device.
pub fn starts_forwards(host: &Host) -> bool {
    // Only SSH starts forwards.
    host.protocol == Protocol::Ssh && !PortForward::active(&host.settings.forwards).is_empty()
}

/// Why a session of a host with port forwards stays on the device.
pub fn has_forwards(name: &str) -> String {
    format!("{name} has port forwards, which run on this computer")
}

/// [`target_for`] from settings and jump hosts already worked out.
pub fn target_through(
    host: &Host,
    settings: &EffectiveSettings,
    jumps: &Result<Vec<JumpHop>, JumpError>,
    known: &[KnownHostEntry],
) -> Result<ss::Target, String> {
    let jumps = jumps.as_ref().map_err(|e| e.to_string())?;
    // Only the first connection runs a proxy command.
    let first_proxy = match jumps.first() {
        Some(j) => j
            .settings
            .proxy_command
            .value
            .is_some()
            .then(|| j.host.name.clone()),
        None => settings
            .proxy_command
            .value
            .is_some()
            .then(|| host.name.clone()),
    };
    if let Some(h) = first_proxy {
        return Err(format!(
            "{h} connects through a proxy command, which runs on this computer"
        ));
    }
    let mut jump = None;
    for j in jumps {
        if j.host.protocol != Protocol::Ssh {
            return Err(format!("the jump host {} is not an SSH host", j.host.name));
        }
        jump = Some(sealed_hop(&j.host, &j.settings, known, jump)?);
    }
    sealed_hop(host, settings, known, jump)
}

/// One hop of a server session's target.
fn sealed_hop(
    host: &Host,
    settings: &EffectiveSettings,
    known: &[KnownHostEntry],
    jump: Option<ss::Target>,
) -> Result<ss::Target, String> {
    let name = &host.name;
    let protocol = match host.protocol {
        Protocol::Ssh => ss::Protocol::Ssh,
        Protocol::Telnet => ss::Protocol::Telnet,
        Protocol::WinRm => ss::Protocol::WinRm,
        p => {
            return Err(format!(
                "{name} uses {}, which the server doesn\u{2019}t run",
                p.label()
            ));
        }
    };
    let port = host
        .effective_port()
        .ok_or_else(|| format!("{name} has no port"))?;
    let address = host.address.trim().to_string();
    let (username, domain, secret) = if protocol == ss::Protocol::Telnet {
        (String::new(), None, ss::Secret::None)
    } else {
        let cred = match &settings.credential.value {
            ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => c,
            ResolvedCredential::AskEveryTime => {
                return Err(format!(
                    "{name} has no saved login, so the server can\u{2019}t sign in to it"
                ));
            }
            ResolvedCredential::MissingSaved(_) => {
                return Err(format!("the saved credential of {name} is missing"));
            }
        };
        if protocol == ss::Protocol::WinRm
            && matches!(
                cred.kind,
                CredentialKind::VaultKey { .. } | CredentialKind::Agent { .. }
            )
        {
            return Err(format!(
                "{name} can\u{2019}t sign in with a key: {}",
                FieldError::PasswordNeeded.message()
            ));
        }
        if cred.kind.secret_missing() {
            return Err(format!(
                "the credential of {name} has no password or key saved"
            ));
        }
        let secret = match &cred.kind {
            CredentialKind::VaultPassword { password } => ss::Secret::Password {
                password: Zeroizing::new(password.expose().to_string()),
            },
            CredentialKind::VaultKey {
                private_key,
                passphrase,
            } => ss::Secret::Key {
                private_key: Zeroizing::new(private_key.expose().to_string()),
                passphrase: passphrase
                    .as_ref()
                    .map(|p| Zeroizing::new(p.expose().to_string())),
            },
            CredentialKind::Agent { .. } => {
                return Err(format!(
                    "{name} signs in with the SSH agent on this computer, which the server \
                     can\u{2019}t use"
                ));
            }
            CredentialKind::AskEveryTime => {
                return Err(format!(
                    "{name} has no saved login, so the server can\u{2019}t sign in to it"
                ));
            }
        };
        let domain = cred
            .domain
            .clone()
            .filter(|d| protocol == ss::Protocol::WinRm && !d.trim().is_empty());
        (cred.username.clone(), domain, secret)
    };
    let mine: Vec<KnownHostEntry> = known
        .iter()
        .filter(|k| k.port == port && k.host.eq_ignore_ascii_case(&address))
        .cloned()
        .collect();
    Ok(ss::Target {
        protocol,
        address,
        port,
        username,
        secret,
        known_hosts: known_keys(&mine),
        jump: jump.map(Box::new),
        // Only SSH has any.
        algorithms: match protocol {
            ss::Protocol::WinRm => Vec::new(),
            _ => algorithm_names(&settings.algorithms.value),
        },
        winrm_http: protocol == ss::Protocol::WinRm && host.settings.winrm == WinRmLink::Http,
        domain,
    })
}

/// The trusted keys, as handed over.
pub fn known_keys(entries: &[KnownHostEntry]) -> Vec<ss::KnownKey> {
    entries
        .iter()
        .map(|e| ss::KnownKey {
            host: e.host.clone(),
            port: e.port,
            algorithm: e.algorithm.clone(),
            fingerprint_sha256: e.fingerprint_sha256.clone(),
        })
        .collect()
}

/// A host's SSH algorithms, by name, as handed over (the server reads
/// them back with serde).
pub fn algorithm_names(policy: &AlgorithmPolicy) -> Vec<String> {
    policy
        .enabled
        .iter()
        .filter_map(|a| match serde_json::to_value(a) {
            Ok(serde_json::Value::String(s)) => Some(s),
            _ => None,
        })
        .collect()
}
