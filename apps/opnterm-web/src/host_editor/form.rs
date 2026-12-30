// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings every layer edits (a host, a folder's Host settings, the
//! workspace's Host defaults), as the editor's signals. A setting that can
//! inherit holds "inherit" until a value is picked; building the settings
//! back writes `Inherit` for those, so saving without a change writes no
//! new override.

use crate::editors::parse_id;
use leptos::html;
use leptos::prelude::*;
use opnterm_web_core::core::algorithms::AlgorithmPolicy;
use opnterm_web_core::core::credentials::{CredentialDraft, SignInKind};
use opnterm_web_core::core::destinations::{check_config_folder, check_config_name};
use opnterm_web_core::core::forms::{
    inheritable_text, parse_font_size, parse_inheritable, parse_scrollback,
};
use opnterm_web_core::core::forward::PortForward;
use opnterm_web_core::core::ids::{
    CredentialId, DestinationId, HostId, NetworkId, SnippetId, WorkspaceId,
};
use opnterm_web_core::core::model::{
    ConfigSave, CredentialChoice, DeviceProfile, HostSettings, Inheritable, OnDrop, OnExit,
    QuickAction, Route,
};
use opnterm_web_core::editing::{algorithms_problem, main_mount_setting};
use opnterm_web_core::look;

/// What the native editor calls a host's own login.
pub(crate) const OWN_CREDENTIAL_NAME: &str = "Just this host";

#[derive(Clone, Copy)]
pub(crate) struct Form {
    /// "inherit", "saved" or "own".
    pub cred: RwSignal<String>,
    pub saved: RwSignal<String>,
    pub own_user: RwSignal<String>,
    /// "password" or "ask".
    pub own_kind: RwSignal<String>,
    pub own_pw: NodeRef<html::Input>,
    /// The host's own login already stores a password.
    pub own_has_pw: bool,
    /// "inherit", "direct" or a host id.
    pub jump: RwSignal<String>,
    /// "inherit", "on" or "off", for each of these.
    pub tmux: RwSignal<String>,
    pub metrics: RwSignal<String>,
    pub log: RwSignal<String>,
    pub sudo: RwSignal<String>,
    pub su: RwSignal<String>,
    pub use_agent: RwSignal<String>,
    pub agent_fwd: RwSignal<String>,
    pub history: RwSignal<String>,
    pub container_alerts: RwSignal<String>,
    pub job_alerts: RwSignal<String>,
    /// "inherit", "auto" or "p:" and a profile id.
    pub device: RwSignal<String>,
    /// A profile set in the apps that the browser does not have: kept.
    pub device_kept: StoredValue<Option<String>>,
    /// "inherit", "direct" or "server".
    pub route: RwSignal<String>,
    /// "inherit", "show" or "reconnect".
    pub on_drop: RwSignal<String>,
    /// "inherit", "close" or "keep".
    pub on_exit: RwSignal<String>,
    /// "inherit", "none" or a snippet id.
    pub startup: RwSignal<String>,
    /// Save configs to: "inherit", "none" or a destination id, the folder
    /// in it and the file name.
    pub configs: RwSignal<String>,
    pub config_folder: RwSignal<String>,
    pub config_name: RwSignal<String>,
    /// The destination's name, kept with it.
    pub config_label: RwSignal<String>,
    /// As it was set: its destination may be on another computer.
    pub config_kept: StoredValue<Option<ConfigSave>>,
    /// "inherit", "off" or the seconds between checks.
    pub status: RwSignal<String>,
    /// "inherit", "none" or a network id.
    pub network: RwSignal<String>,
    /// "inherit", "none" or "command".
    pub proxy_mode: RwSignal<String>,
    pub proxy_text: RwSignal<String>,
    /// "inherit", "custom" (the set in `alg_set`).
    pub algorithms: RwSignal<String>,
    pub alg_set: RwSignal<AlgorithmPolicy>,
    /// Numbers, or empty to inherit.
    pub scrollback: RwSignal<String>,
    pub font_size: RwSignal<String>,
    pub keepalive: RwSignal<String>,
    pub misses: RwSignal<String>,
    /// The main disk, or empty to inherit.
    pub main_mount: RwSignal<String>,
    /// The main disk was set to "the fullest" on another device: kept.
    pub main_none: RwSignal<bool>,
    pub ignore: RwSignal<Inheritable<Vec<String>>>,
    pub ignore_input: RwSignal<String>,
    pub watch: RwSignal<Vec<String>>,
    pub watch_input: RwSignal<String>,
    pub env: RwSignal<Vec<(String, String)>>,
    pub env_input: RwSignal<String>,
    pub actions: RwSignal<Vec<QuickAction>>,
    pub action_label: RwSignal<String>,
    pub action_command: RwSignal<String>,
    /// The host's port forwards: each can be switched off here.
    pub forwards: RwSignal<Vec<PortForward>>,
}

pub(crate) fn tri_value(v: &Inheritable<bool>) -> &'static str {
    match v {
        Inheritable::Inherit => "inherit",
        Inheritable::Value(true) => "on",
        Inheritable::Value(false) => "off",
    }
}

fn tri_of(s: &str) -> Inheritable<bool> {
    match s {
        "on" => Inheritable::Value(true),
        "off" => Inheritable::Value(false),
        _ => Inheritable::Inherit,
    }
}

pub(crate) fn device_value(d: &DeviceProfile) -> String {
    match d {
        DeviceProfile::Auto => "auto".into(),
        DeviceProfile::Named(k) => format!("p:{k}"),
    }
}

pub(crate) fn route_value(r: Route) -> &'static str {
    match r {
        Route::Direct => "direct",
        Route::ViaServer => "server",
    }
}

pub(crate) fn on_drop_value(v: OnDrop) -> &'static str {
    match v {
        OnDrop::ShowReconnect => "show",
        OnDrop::Reconnect => "reconnect",
    }
}

pub(crate) fn on_exit_value(v: OnExit) -> &'static str {
    match v {
        OnExit::CloseTab => "close",
        OnExit::KeepTab => "keep",
    }
}

fn kind_of(s: &str) -> SignInKind {
    match s {
        "key" => SignInKind::Key,
        "ask" => SignInKind::AskEveryTime,
        "agent" => SignInKind::Agent,
        _ => SignInKind::Password,
    }
}

/// The text of an inheritable choice for a signal.
fn text_of<T>(v: &Inheritable<T>, f: impl Fn(&T) -> String) -> String {
    match v {
        Inheritable::Inherit => "inherit".into(),
        Inheritable::Value(x) => f(x),
    }
}

impl Form {
    pub fn new(s: &HostSettings) -> Self {
        let (cred, saved, own_user, own_kind, own_has_pw) = match &s.credential {
            CredentialChoice::Inherit => (
                "inherit",
                String::new(),
                String::new(),
                SignInKind::Password,
                false,
            ),
            CredentialChoice::Saved(id) => (
                "saved",
                id.0.to_string(),
                String::new(),
                SignInKind::Password,
                false,
            ),
            CredentialChoice::Own(c) => (
                "own",
                String::new(),
                c.username.clone(),
                SignInKind::of(&c.kind),
                !c.kind.secret_missing() && matches!(SignInKind::of(&c.kind), SignInKind::Password),
            ),
        };
        let jump = match &s.jump_host {
            Inheritable::Inherit => "inherit".to_string(),
            Inheritable::Value(None) => "direct".to_string(),
            Inheritable::Value(Some(h)) => h.0.to_string(),
        };
        let (device, device_kept) = match &s.device_profile {
            Inheritable::Inherit => ("inherit".to_string(), None),
            Inheritable::Value(d) => (
                device_value(d),
                match d {
                    DeviceProfile::Named(k) if look::profile_name(k).is_none() => Some(k.clone()),
                    _ => None,
                },
            ),
        };
        let own_kind = if own_kind == SignInKind::AskEveryTime {
            "ask"
        } else {
            "password"
        };
        let (proxy_mode, proxy_text) = match &s.proxy_command {
            Inheritable::Inherit => ("inherit", String::new()),
            Inheritable::Value(None) => ("none", String::new()),
            Inheritable::Value(Some(c)) => ("command", c.clone()),
        };
        let config_kept = match &s.config_save {
            Inheritable::Value(c) => c.clone(),
            Inheritable::Inherit => None,
        };
        let sg = |v: String| RwSignal::new(v);
        Form {
            cred: sg(cred.into()),
            saved: sg(saved),
            own_user: sg(own_user),
            own_kind: sg(own_kind.into()),
            own_pw: NodeRef::new(),
            own_has_pw,
            jump: sg(jump),
            tmux: sg(tri_value(&s.tmux).into()),
            metrics: sg(tri_value(&s.metrics).into()),
            log: sg(tri_value(&s.log_session).into()),
            sudo: sg(tri_value(&s.sudo_autofill).into()),
            su: sg(tri_value(&s.su_autofill).into()),
            use_agent: sg(tri_value(&s.use_agent).into()),
            agent_fwd: sg(tri_value(&s.agent_forwarding).into()),
            history: sg(tri_value(&s.command_history).into()),
            container_alerts: sg(tri_value(&s.container_alerts).into()),
            job_alerts: sg(tri_value(&s.job_alerts).into()),
            device: sg(device),
            device_kept: StoredValue::new(device_kept),
            route: sg(text_of(&s.route, |v| route_value(*v).into())),
            on_drop: sg(text_of(&s.on_drop, |v| on_drop_value(*v).into())),
            on_exit: sg(text_of(&s.on_exit, |v| on_exit_value(*v).into())),
            startup: sg(text_of(&s.startup_snippet, |v| match v {
                None => "none".into(),
                Some(id) => id.0.to_string(),
            })),
            configs: sg(text_of(&s.config_save, |v| match v {
                None => "none".into(),
                Some(c) => c.destination.0.to_string(),
            })),
            config_folder: sg(config_kept
                .as_ref()
                .map(|c| c.folder.clone())
                .unwrap_or_default()),
            config_name: sg(config_kept
                .as_ref()
                .map(|c| c.name.clone())
                .unwrap_or_default()),
            config_label: sg(config_kept
                .as_ref()
                .map(|c| c.label.clone())
                .unwrap_or_default()),
            config_kept: StoredValue::new(config_kept),
            status: sg(text_of(&s.status_check_secs, |v| match v {
                None => "off".into(),
                Some(n) => n.to_string(),
            })),
            network: sg(text_of(&s.network, |v| match v {
                None => "none".into(),
                Some(id) => id.0.to_string(),
            })),
            proxy_mode: sg(proxy_mode.into()),
            proxy_text: sg(proxy_text),
            algorithms: sg(match &s.algorithms {
                Inheritable::Inherit => "inherit".into(),
                Inheritable::Value(_) => "custom".into(),
            }),
            alg_set: RwSignal::new(match &s.algorithms {
                Inheritable::Value(p) => p.clone(),
                Inheritable::Inherit => AlgorithmPolicy::modern(),
            }),
            scrollback: sg(inheritable_text(&s.scrollback)),
            font_size: sg(inheritable_text(&s.font_size)),
            keepalive: sg(inheritable_text(&s.keepalive_secs)),
            misses: sg(inheritable_text(&s.keepalive_max_misses)),
            main_mount: sg(match &s.main_mount {
                Inheritable::Value(Some(m)) => m.clone(),
                _ => String::new(),
            }),
            main_none: RwSignal::new(matches!(s.main_mount, Inheritable::Value(None))),
            ignore: RwSignal::new(s.ignore_mounts.clone()),
            ignore_input: sg(String::new()),
            watch: RwSignal::new(s.watch_paths.clone()),
            watch_input: sg(String::new()),
            env: RwSignal::new(s.env.clone()),
            env_input: sg(String::new()),
            actions: RwSignal::new(s.quick_actions.clone()),
            action_label: sg(String::new()),
            action_command: sg(String::new()),
            forwards: RwSignal::new(s.forwards.clone()),
        }
    }

    /// `base` with this form's settings; the others are kept as they are.
    pub fn build(&self, base: &HostSettings, ws: WorkspaceId) -> Result<HostSettings, String> {
        let mut out = base.clone();
        out.credential = match self.cred.get_untracked().as_str() {
            "saved" => CredentialChoice::Saved(CredentialId(
                parse_id(&self.saved.get_untracked()).ok_or("Choose a saved credential.")?,
            )),
            "own" => {
                let old = match &base.credential {
                    CredentialChoice::Own(c) => Some((**c).clone()),
                    _ => None,
                };
                let draft = CredentialDraft {
                    name: OWN_CREDENTIAL_NAME.into(),
                    username: self.own_user.get_untracked(),
                    sign_in: kind_of(&self.own_kind.get_untracked()),
                    password: self
                        .own_pw
                        .get_untracked()
                        .map(|i| i.value())
                        .unwrap_or_default(),
                    ..CredentialDraft::default()
                };
                let c = draft
                    .to_credential(old.as_ref(), ws)
                    .map_err(|e| e.iter().map(|e| e.message()).collect::<Vec<_>>().join(" "))?;
                CredentialChoice::Own(Box::new(c))
            }
            _ => CredentialChoice::Inherit,
        };
        out.jump_host = match self.jump.get_untracked().as_str() {
            "inherit" => Inheritable::Inherit,
            "direct" => Inheritable::Value(None),
            id => Inheritable::Value(Some(HostId(
                parse_id(id).ok_or("Choose a host to connect through.")?,
            ))),
        };
        out.tmux = tri_of(&self.tmux.get_untracked());
        out.metrics = tri_of(&self.metrics.get_untracked());
        out.log_session = tri_of(&self.log.get_untracked());
        out.sudo_autofill = tri_of(&self.sudo.get_untracked());
        out.su_autofill = tri_of(&self.su.get_untracked());
        out.use_agent = tri_of(&self.use_agent.get_untracked());
        out.agent_forwarding = tri_of(&self.agent_fwd.get_untracked());
        out.command_history = tri_of(&self.history.get_untracked());
        out.container_alerts = tri_of(&self.container_alerts.get_untracked());
        out.job_alerts = tri_of(&self.job_alerts.get_untracked());
        out.device_profile = device_of(&self.device.get_untracked());
        out.route = match self.route.get_untracked().as_str() {
            "direct" => Inheritable::Value(Route::Direct),
            "server" => Inheritable::Value(Route::ViaServer),
            _ => Inheritable::Inherit,
        };
        out.on_drop = match self.on_drop.get_untracked().as_str() {
            "show" => Inheritable::Value(OnDrop::ShowReconnect),
            "reconnect" => Inheritable::Value(OnDrop::Reconnect),
            _ => Inheritable::Inherit,
        };
        out.on_exit = match self.on_exit.get_untracked().as_str() {
            "close" => Inheritable::Value(OnExit::CloseTab),
            "keep" => Inheritable::Value(OnExit::KeepTab),
            _ => Inheritable::Inherit,
        };
        out.startup_snippet = match self.startup.get_untracked().as_str() {
            "inherit" => Inheritable::Inherit,
            "none" => Inheritable::Value(None),
            id => Inheritable::Value(Some(SnippetId(
                parse_id(id).ok_or("Choose a startup snippet.")?,
            ))),
        };
        out.config_save = match self.configs.get_untracked().as_str() {
            "inherit" => Inheritable::Inherit,
            "none" => Inheritable::Value(None),
            id => {
                let destination =
                    DestinationId(parse_id(id).ok_or("Choose where configs are saved.")?);
                Inheritable::Value(Some(ConfigSave {
                    destination,
                    label: self.config_label.get_untracked(),
                    folder: check_config_folder(&self.config_folder.get_untracked())?,
                    name: check_config_name(&self.config_name.get_untracked())?,
                }))
            }
        };
        out.status_check_secs = match self.status.get_untracked().as_str() {
            "inherit" => Inheritable::Inherit,
            "off" => Inheritable::Value(None),
            n => Inheritable::Value(Some(
                n.parse()
                    .map_err(|_| "Choose how often to check the status.")?,
            )),
        };
        out.network = match self.network.get_untracked().as_str() {
            "inherit" => Inheritable::Inherit,
            "none" => Inheritable::Value(None),
            id => Inheritable::Value(Some(NetworkId(parse_id(id).ok_or("Choose a network.")?))),
        };
        out.proxy_command = match self.proxy_mode.get_untracked().as_str() {
            "none" => Inheritable::Value(None),
            "command" => {
                let c = self.proxy_text.get_untracked().trim().to_string();
                if c.is_empty() {
                    return Err("Enter the proxy command, or choose None.".into());
                }
                Inheritable::Value(Some(c))
            }
            _ => Inheritable::Inherit,
        };
        out.algorithms = match self.algorithms.get_untracked().as_str() {
            "custom" => {
                let p = self.alg_set.get_untracked();
                if let Some(e) = algorithms_problem(&p) {
                    return Err(e);
                }
                Inheritable::Value(p)
            }
            _ => Inheritable::Inherit,
        };
        out.scrollback = parse_scrollback(&self.scrollback.get_untracked())
            .map_err(|_| "Scrollback must be a whole number of lines, up to 1000000.")?;
        out.font_size = parse_font_size(&self.font_size.get_untracked())
            .map_err(|_| "Font size must be a number from 6 to 72.")?;
        out.keepalive_secs = parse_inheritable::<u32>(&self.keepalive.get_untracked())
            .map_err(|_| "Keepalive must be a whole number of seconds.")?;
        out.keepalive_max_misses =
            opnterm_web_core::core::forms::parse_misses(&self.misses.get_untracked())
                .map_err(|_| opnterm_web_core::core::forms::MISSES_INVALID)?;
        out.main_mount = main_mount_setting(
            &self.main_mount.get_untracked(),
            self.main_none.get_untracked(),
        );
        out.ignore_mounts = self.ignore.get_untracked();
        if let Inheritable::Value(l) = &out.ignore_mounts
            && let Some(e) = opnterm_web_core::core::forms::ignore_mounts_error(l)
        {
            return Err(e);
        }
        out.watch_paths = self.watch.get_untracked();
        out.env = self.env.get_untracked();
        out.quick_actions = self.actions.get_untracked();
        out.forwards = self.forwards.get_untracked();
        Ok(out)
    }

    /// The Device type chosen, followed.
    pub fn device_setting(&self) -> Inheritable<DeviceProfile> {
        self.device.with(|d| device_of(d))
    }

    /// Empties the password field. Called once a save is done, when the
    /// editor may be gone: then there is nothing to empty.
    pub fn clear_secrets(&self) {
        if let Some(i) = self.own_pw.try_get_untracked().flatten() {
            i.set_value("");
        }
    }
}

/// The setting behind the Device type choice `v`.
fn device_of(v: &str) -> Inheritable<DeviceProfile> {
    match v {
        "auto" => Inheritable::Value(DeviceProfile::Auto),
        other => match other.strip_prefix("p:") {
            Some(k) => Inheritable::Value(DeviceProfile::Named(k.to_string())),
            None => Inheritable::Inherit,
        },
    }
}
