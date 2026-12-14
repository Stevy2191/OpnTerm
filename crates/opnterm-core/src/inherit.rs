// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings inheritance: host -> folders (nearest first) -> workspace -> app defaults.
use crate::algorithms::AlgorithmPolicy;
use crate::ids::{CredentialId, FolderId, HostId, NetworkId};
use crate::model::{
    Credential, CredentialChoice, CredentialKind, DeviceProfile, Folder, Host, HostSettings,
    Inheritable, Route, ServerSessions, Workspace,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Host,
    Folder(FolderId),
    Workspace,
    App,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sourced<T> {
    pub value: T,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedCredential {
    Saved(Credential),
    Own(Credential),
    AskEveryTime,
    MissingSaved(CredentialId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveSettings {
    pub credential: Sourced<ResolvedCredential>,
    pub device_profile: Sourced<DeviceProfile>,
    pub route: Sourced<Route>,
    pub algorithms: Sourced<AlgorithmPolicy>,
    pub keepalive_secs: Sourced<u32>,
    pub scrollback: Sourced<u32>,
    pub font_size: Sourced<f32>,
    pub log_session: Sourced<bool>,
    pub tmux: Sourced<bool>,
    pub sudo_autofill: Sourced<bool>,
    /// Collect Dashboard status and metrics for the host.
    pub metrics: Sourced<bool>,
    /// The host to connect through, if any (see [`crate::jump`]).
    pub jump_host: Sourced<Option<HostId>>,
    /// The command that carries the connection, if any (ProxyCommand).
    pub proxy_command: Sourced<Option<String>>,
    /// Whether the server may connect to the host by itself.
    pub server_sessions: Sourced<ServerSessions>,
    /// The WireGuard network to reach the host through, if any (see
    /// [`crate::network::network_route`]).
    pub network: Sourced<Option<NetworkId>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InheritField {
    Credential,
    DeviceProfile,
    Route,
    Algorithms,
    Keepalive,
    Scrollback,
    FontSize,
    LogSession,
    Tmux,
    SudoAutofill,
    Metrics,
    JumpHost,
    ProxyCommand,
    ServerSessions,
    Network,
}

/// Folder ancestry, nearest first. Stops at a missing folder or the first repeated id.
pub fn folder_chain(folders: &[Folder], start: Option<FolderId>) -> Vec<&Folder> {
    let mut chain: Vec<&Folder> = Vec::new();
    let mut next = start;
    while let Some(id) = next {
        if chain.iter().any(|f| f.id == id) {
            break;
        }
        let Some(f) = folders.iter().find(|f| f.id == id) else {
            break;
        };
        chain.push(f);
        next = f.parent;
    }
    chain
}

fn pick<T: Clone>(
    layers: &[(&HostSettings, Source)],
    get: impl Fn(&HostSettings) -> &Inheritable<T>,
) -> Sourced<T> {
    for (settings, source) in layers {
        if let Inheritable::Value(v) = get(settings) {
            return Sourced {
                value: v.clone(),
                source: *source,
            };
        }
    }
    // The last layer is always the app defaults, which set every field.
    unreachable!("app defaults set every inheritable field")
}

fn resolve_credential(
    layers: &[(&HostSettings, Source)],
    credentials: &[Credential],
) -> Sourced<ResolvedCredential> {
    for (settings, source) in layers {
        let value = match &settings.credential {
            CredentialChoice::Inherit => continue,
            CredentialChoice::Saved(id) => match credentials.iter().find(|c| c.id == *id) {
                None => ResolvedCredential::MissingSaved(*id),
                Some(c) if c.kind == CredentialKind::AskEveryTime => {
                    ResolvedCredential::AskEveryTime
                }
                Some(c) => ResolvedCredential::Saved(c.clone()),
            },
            CredentialChoice::Own(c) if c.kind == CredentialKind::AskEveryTime => {
                ResolvedCredential::AskEveryTime
            }
            CredentialChoice::Own(c) => ResolvedCredential::Own((**c).clone()),
        };
        return Sourced {
            value,
            source: *source,
        };
    }
    unreachable!("app defaults set a credential")
}

pub fn resolve(
    host: &Host,
    chain: &[&Folder],
    workspace: &Workspace,
    credentials: &[Credential],
) -> EffectiveSettings {
    let app = HostSettings::app_defaults();
    let mut layers: Vec<(&HostSettings, Source)> = vec![(&host.settings, Source::Host)];
    layers.extend(chain.iter().map(|f| (&f.defaults, Source::Folder(f.id))));
    layers.push((&workspace.defaults, Source::Workspace));
    layers.push((&app, Source::App));

    EffectiveSettings {
        credential: resolve_credential(&layers, credentials),
        device_profile: pick(&layers, |s| &s.device_profile),
        route: pick(&layers, |s| &s.route),
        algorithms: pick(&layers, |s| &s.algorithms),
        keepalive_secs: pick(&layers, |s| &s.keepalive_secs),
        scrollback: pick(&layers, |s| &s.scrollback),
        font_size: pick(&layers, |s| &s.font_size),
        log_session: pick(&layers, |s| &s.log_session),
        tmux: pick(&layers, |s| &s.tmux),
        sudo_autofill: pick(&layers, |s| &s.sudo_autofill),
        metrics: pick(&layers, |s| &s.metrics),
        jump_host: pick(&layers, |s| &s.jump_host),
        proxy_command: pick(&layers, |s| &s.proxy_command),
        server_sessions: pick(&layers, |s| &s.server_sessions),
        network: pick(&layers, |s| &s.network),
    }
}

/// The mounts and filesystem types `host` never alerts on: its own list,
/// else the nearest folder's, else `defaults` (the workspace's, or the
/// app's), else none.
pub fn ignore_mounts(host: &Host, folders: &[Folder], defaults: &HostSettings) -> Vec<String> {
    let chain = folder_chain(folders, host.folder);
    std::iter::once(&host.settings)
        .chain(chain.iter().map(|f| &f.defaults))
        .chain(std::iter::once(defaults))
        .find_map(|s| match &s.ignore_mounts {
            Inheritable::Value(v) => Some(v.clone()),
            Inheritable::Inherit => None,
        })
        .unwrap_or_default()
}

/// Whether Collect metrics is on for `host`: its own setting, else the
/// nearest folder's, else the app default (on). The host's Metrics
/// feature switch only picks the phone's list (#109), so it plays no
/// part. Workspace defaults are not in `folders`: a caller that has the
/// workspace uses [`resolve`] instead.
pub fn metrics_on(host: &Host, folders: &[Folder]) -> bool {
    let chain = folder_chain(folders, host.folder);
    std::iter::once(&host.settings)
        .chain(chain.iter().map(|f| &f.defaults))
        .find_map(|s| match s.metrics {
            Inheritable::Value(on) => Some(on),
            Inheritable::Inherit => None,
        })
        .unwrap_or(true)
}

/// The sudo password to offer for `host`: its own, else the nearest
/// folder's in `chain` (nearest first). The password is not an
/// [`Inheritable`] setting, so [`resolve`] does not carry it.
pub fn sudo_password(host: &Host, chain: &[&Folder]) -> Option<crate::secret::Secret> {
    std::iter::once(&host.settings)
        .chain(chain.iter().map(|f| &f.defaults))
        .find_map(|s| s.about.sudo_password.clone())
}

/// [`sudo_password`] for a host among all of its workspace's `folders`.
pub fn sudo_password_in(host: &Host, folders: &[Folder]) -> Option<crate::secret::Secret> {
    sudo_password(host, &folder_chain(folders, host.folder))
}

pub fn source_label(source: &Source, folders: &[Folder]) -> String {
    match source {
        Source::Host => "Set on this host".into(),
        Source::Folder(id) => match folders.iter().find(|f| f.id == *id) {
            Some(f) => format!("From folder “{}”", f.name),
            None => "From folder".into(),
        },
        Source::Workspace => "From workspace defaults".into(),
        Source::App => "App default".into(),
    }
}

pub fn clear_override(host: &mut Host, field: InheritField) {
    let s = &mut host.settings;
    match field {
        InheritField::Credential => s.credential = CredentialChoice::Inherit,
        InheritField::DeviceProfile => s.device_profile = Inheritable::Inherit,
        InheritField::Route => s.route = Inheritable::Inherit,
        InheritField::Algorithms => s.algorithms = Inheritable::Inherit,
        InheritField::Keepalive => s.keepalive_secs = Inheritable::Inherit,
        InheritField::Scrollback => s.scrollback = Inheritable::Inherit,
        InheritField::FontSize => s.font_size = Inheritable::Inherit,
        InheritField::LogSession => s.log_session = Inheritable::Inherit,
        InheritField::Tmux => s.tmux = Inheritable::Inherit,
        InheritField::SudoAutofill => s.sudo_autofill = Inheritable::Inherit,
        InheritField::Metrics => s.metrics = Inheritable::Inherit,
        InheritField::JumpHost => s.jump_host = Inheritable::Inherit,
        InheritField::ProxyCommand => s.proxy_command = Inheritable::Inherit,
        InheritField::ServerSessions => s.server_sessions = Inheritable::Inherit,
        InheritField::Network => s.network = Inheritable::Inherit,
    }
}
