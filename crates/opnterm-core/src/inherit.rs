// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings inheritance: host -> folders (nearest first) -> the workspace's
//! defaults for the host's device type -> workspace -> app defaults.
use crate::algorithms::AlgorithmPolicy;
use crate::ids::SnippetId;
use crate::ids::{CredentialId, FolderId, HostId, NetworkId};
use crate::model::{
    ConfigSave, Credential, CredentialChoice, CredentialKind, DeviceProfile, Folder, Host,
    HostSettings, Inheritable, OnDrop, OnExit, Route, Workspace, WorkspaceKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Host,
    Folder(FolderId),
    /// The workspace's defaults for the host's device type.
    Kind,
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
    /// The WireGuard network to reach the host through, if any (see
    /// [`crate::network::network_route`]).
    pub network: Sourced<Option<NetworkId>>,
    pub ignore_mounts: Sourced<Vec<String>>,
    pub keepalive_max_misses: Sourced<u32>,
    pub agent_forwarding: Sourced<bool>,
    pub use_agent: Sourced<bool>,
    pub command_history: Sourced<bool>,
    pub on_drop: Sourced<OnDrop>,
    pub on_exit: Sourced<OnExit>,
    pub startup_snippet: Sourced<Option<SnippetId>>,
    pub config_save: Sourced<Option<ConfigSave>>,
    pub su_autofill: Sourced<bool>,
    pub status_check_secs: Sourced<Option<u32>>,
    pub main_mount: Sourced<Option<String>>,
    pub container_alerts: Sourced<bool>,
    pub job_alerts: Sourced<bool>,
    pub serial_line: Sourced<crate::serial::SerialLine>,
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
    Network,
    IgnoreMounts,
    KeepaliveMaxMisses,
    AgentForwarding,
    UseAgent,
    CommandHistory,
    OnDrop,
    OnExit,
    StartupSnippet,
    ConfigSave,
    SuAutofill,
    StatusCheckSecs,
    MainMount,
    ContainerAlerts,
    JobAlerts,
    SerialLine,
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

/// The key of a device type in [`HostSettings::kinds`]: the profile's id.
/// Hosts saved before profiles had ids hold the display name.
pub fn kind_key(device: &str) -> String {
    let key = device.trim().to_lowercase();
    match key.as_str() {
        "juniper junos" => "junos".into(),
        "unifi edgeswitch" => "edgeswitch".into(),
        _ => key.replace(' ', "-"),
    }
}

/// What `host` takes its settings from, nearest first, without the app's
/// defaults: itself, its folders (`chain`), the workspace's defaults for its
/// device type, then the workspace's (`defaults`). The device type is the
/// nearest one set; an auto-detected one is not known before connecting.
pub fn layers<'a>(
    host: &'a Host,
    chain: &[&'a Folder],
    defaults: &'a HostSettings,
) -> Vec<(&'a HostSettings, Source)> {
    let mut out = vec![(&host.settings, Source::Host)];
    out.extend(chain.iter().map(|f| (&f.defaults, Source::Folder(f.id))));
    let device = out
        .iter()
        .map(|(s, _)| *s)
        .chain(std::iter::once(defaults))
        .find_map(|s| s.device_profile.value());
    if let Some(DeviceProfile::Named(name)) = device
        && let Some(kind) = defaults.kinds.get(&kind_key(name))
    {
        out.push((kind, Source::Kind));
    }
    out.push((defaults, Source::Workspace));
    out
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

/// Whether a password is offered when sudo asks: the nearest layer that
/// says anything decides. One with a saved sudo password offers it.
fn offer_sudo(layers: &[(&HostSettings, Source)]) -> Sourced<bool> {
    for (s, source) in layers {
        let value = match &s.sudo_autofill {
            _ if s.about.sudo_password.is_some() => true,
            Inheritable::Value(v) => *v,
            Inheritable::Inherit => continue,
        };
        return Sourced {
            value,
            source: *source,
        };
    }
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
    let mut layers = layers(host, chain, &workspace.defaults);
    layers.push((&app, Source::App));

    EffectiveSettings {
        credential: resolve_credential(&layers, credentials),
        device_profile: pick(&layers, |s| &s.device_profile),
        route: match workspace.kind {
            WorkspaceKind::Server { .. } => Sourced {
                value: Route::ViaServer,
                source: Source::App,
            },
            // No server to go through.
            WorkspaceKind::Local => Sourced {
                value: Route::Direct,
                source: Source::App,
            },
        },
        algorithms: pick(&layers, |s| &s.algorithms),
        keepalive_secs: pick(&layers, |s| &s.keepalive_secs),
        scrollback: pick(&layers, |s| &s.scrollback),
        font_size: pick(&layers, |s| &s.font_size),
        log_session: pick(&layers, |s| &s.log_session),
        tmux: pick(&layers, |s| &s.tmux),
        sudo_autofill: offer_sudo(&layers),
        metrics: pick(&layers, |s| &s.metrics),
        jump_host: pick(&layers, |s| &s.jump_host),
        proxy_command: pick(&layers, |s| &s.proxy_command),
        network: pick(&layers, |s| &s.network),
        ignore_mounts: pick(&layers, |s| &s.ignore_mounts),
        keepalive_max_misses: pick(&layers, |s| &s.keepalive_max_misses),
        agent_forwarding: pick(&layers, |s| &s.agent_forwarding),
        use_agent: pick(&layers, |s| &s.use_agent),
        command_history: pick(&layers, |s| &s.command_history),
        on_drop: pick(&layers, |s| &s.on_drop),
        on_exit: pick(&layers, |s| &s.on_exit),
        startup_snippet: pick(&layers, |s| &s.startup_snippet),
        config_save: pick(&layers, |s| &s.config_save),
        su_autofill: pick(&layers, |s| &s.su_autofill),
        status_check_secs: pick(&layers, |s| &s.status_check_secs),
        main_mount: pick(&layers, |s| &s.main_mount),
        container_alerts: pick(&layers, |s| &s.container_alerts),
        job_alerts: pick(&layers, |s| &s.job_alerts),
        serial_line: pick(&layers, |s| &s.serial_line),
    }
}

/// What `host` inherits: every setting as it is with nothing set on the
/// host, still as a host of the type it has. A host with no type of its own
/// takes the one it inherits, so only its own type is carried over.
pub fn above(
    host: &Host,
    chain: &[&Folder],
    workspace: &Workspace,
    credentials: &[Credential],
) -> EffectiveSettings {
    let mut bare = Host {
        settings: HostSettings::default(),
        ..host.clone()
    };
    let device = resolve(&bare, chain, workspace, credentials).device_profile;
    bare.settings.device_profile = host.settings.device_profile.clone();
    EffectiveSettings {
        device_profile: device,
        ..resolve(&bare, chain, workspace, credentials)
    }
}

/// The Host defaults an editor of `kind` opens with: those of the device
/// type, or of every host (`None`), without the other types'.
pub fn defaults_for(defaults: &HostSettings, kind: Option<&str>) -> HostSettings {
    match kind {
        Some(k) => defaults
            .kinds
            .get(&kind_key(k))
            .cloned()
            .unwrap_or_default(),
        None => HostSettings {
            kinds: Default::default(),
            ..defaults.clone()
        },
    }
}

/// `defaults` with those of `kind` (`None`: of every host) replaced by
/// `edited`. The other types' stay as they are now.
pub fn with_defaults_for(
    defaults: &HostSettings,
    kind: Option<&str>,
    edited: HostSettings,
) -> HostSettings {
    match kind {
        Some(k) => {
            let mut out = defaults.clone();
            let key = kind_key(k);
            // Nothing set for a type nothing was ever set for.
            if edited != HostSettings::default() || out.kinds.contains_key(&key) {
                out.kinds.insert(key, edited);
            }
            out
        }
        None => HostSettings {
            kinds: defaults.kinds.clone(),
            ..edited
        },
    }
}

/// `workspace` as the Host defaults of `kind` see what is above them: a
/// device type's inherit from every host's, and those from the app alone.
pub fn above_defaults(workspace: &Workspace, kind: Option<&str>) -> Workspace {
    Workspace {
        defaults: match kind {
            Some(_) => defaults_for(&workspace.defaults, None),
            None => HostSettings::default(),
        },
        ..workspace.clone()
    }
}

/// Whether the hosts of `workspace` connect through its server. What the
/// server can't run connects from the device anyway:
/// [`crate::hub_target::server_runs`].
pub fn through_server(workspace: &Workspace) -> bool {
    matches!(workspace.kind, WorkspaceKind::Server { .. })
}

/// The mounts and filesystem types `host` never alerts on: its own list,
/// else the nearest folder's, else `defaults` (the workspace's, or the
/// app's), else none.
pub fn ignore_mounts(host: &Host, folders: &[Folder], defaults: &HostSettings) -> Vec<String> {
    let chain = folder_chain(folders, host.folder);
    layers(host, &chain, defaults)
        .into_iter()
        .find_map(|(s, _)| match &s.ignore_mounts {
            Inheritable::Value(v) => Some(v.clone()),
            Inheritable::Inherit => None,
        })
        .unwrap_or_default()
}

/// What monitoring does for one host, as resolved from the host, its
/// folders, the workspace defaults and the app (the "Monitoring" section).
/// The server works out the same values, so a host is judged the same
/// wherever it is checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorScope {
    pub metrics: bool,
    pub ignore_mounts: Vec<String>,
    /// Container alerts.
    pub containers: bool,
    /// Scheduled job alerts: a failed cron job or timer raises an alert.
    pub job_alerts: bool,
    /// The mount the DISK ring shows; `None` is the fullest.
    pub main_mount: Option<String>,
    /// Extra paths whose usage is reported (host-only).
    pub watch_paths: Vec<String>,
    /// Seconds between status checks; `None` is off.
    pub status_check_secs: Option<u32>,
}

/// [`MonitorScope`] of `host`: each setting is the host's own, else the
/// nearest folder's, else `defaults` (the workspace's), else the app's.
pub fn monitor_scope(host: &Host, folders: &[Folder], defaults: &HostSettings) -> MonitorScope {
    let chain = folder_chain(folders, host.folder);
    let app = HostSettings::app_defaults();
    let mut layers = layers(host, &chain, defaults);
    layers.push((&app, Source::App));
    MonitorScope {
        metrics: pick(&layers, |s| &s.metrics).value,
        ignore_mounts: pick(&layers, |s| &s.ignore_mounts).value,
        containers: pick(&layers, |s| &s.container_alerts).value,
        job_alerts: pick(&layers, |s| &s.job_alerts).value,
        main_mount: pick(&layers, |s| &s.main_mount).value,
        watch_paths: host.settings.watch_paths.clone(),
        status_check_secs: pick(&layers, |s| &s.status_check_secs).value,
    }
}

/// The sudo password to offer for `host`: its own, else the nearest
/// folder's in `chain` (nearest first). The password is not an
/// [`Inheritable`] setting, so [`resolve`] does not carry it.
pub fn sudo_password(host: &Host, chain: &[&Folder]) -> Option<crate::secret::Secret> {
    std::iter::once(&host.settings)
        .chain(chain.iter().map(|f| &f.defaults))
        .find_map(|s| s.about.sudo_password.clone())
}

/// Whose sudo password [`sudo_password`] gives: the host's or a folder's.
pub fn sudo_password_source(host: &Host, chain: &[&Folder]) -> Option<Source> {
    std::iter::once((&host.settings, Source::Host))
        .chain(chain.iter().map(|f| (&f.defaults, Source::Folder(f.id))))
        .find_map(|(s, source)| s.about.sudo_password.is_some().then_some(source))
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
        Source::Kind => "From device type defaults".into(),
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
        InheritField::Network => s.network = Inheritable::Inherit,
        InheritField::IgnoreMounts => s.ignore_mounts = Inheritable::Inherit,
        InheritField::KeepaliveMaxMisses => s.keepalive_max_misses = Inheritable::Inherit,
        InheritField::AgentForwarding => s.agent_forwarding = Inheritable::Inherit,
        InheritField::UseAgent => s.use_agent = Inheritable::Inherit,
        InheritField::CommandHistory => s.command_history = Inheritable::Inherit,
        InheritField::OnDrop => s.on_drop = Inheritable::Inherit,
        InheritField::OnExit => s.on_exit = Inheritable::Inherit,
        InheritField::StartupSnippet => s.startup_snippet = Inheritable::Inherit,
        InheritField::ConfigSave => s.config_save = Inheritable::Inherit,
        InheritField::SuAutofill => s.su_autofill = Inheritable::Inherit,
        InheritField::StatusCheckSecs => s.status_check_secs = Inheritable::Inherit,
        InheritField::MainMount => s.main_mount = Inheritable::Inherit,
        InheritField::ContainerAlerts => s.container_alerts = Inheritable::Inherit,
        InheritField::JobAlerts => s.job_alerts = Inheritable::Inherit,
        InheritField::SerialLine => s.serial_line = Inheritable::Inherit,
    }
}
