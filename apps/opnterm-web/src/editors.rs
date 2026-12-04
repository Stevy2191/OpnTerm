// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing the vault: hosts, folders, saved credentials, snippets and the
//! workspace's defaults, and the conflict notices sync leaves.
//!
//! Each editor reads what it edits once, when it opens, and saves through
//! `Ctx::change`, which shows the change at once and syncs it (as the apps
//! do: merged with other devices' changes, field by field). Secrets are
//! never put back into a form: a password or key field starts empty, and
//! left empty it keeps what is saved.

use crate::app::{Ctx, Pane, Section};
use crate::text::{
    conflict_reason_text, delete_credential_text, delete_folder_text, delete_text, restore_label,
    unsynced_note,
};
use leptos::html;
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::algorithms::AlgorithmPolicy;
use opnterm_web_core::core::credentials::{CredentialDraft, SignInKind, private_key_label};
use opnterm_web_core::core::forms::HostForm;
use opnterm_web_core::core::ids::{CredentialId, FolderId, HostId, SnippetId, WorkspaceId};
use opnterm_web_core::core::model::{
    Credential, CredentialChoice, DeviceProfile, Folder, HostSettings, Inheritable, Protocol,
    ServerSessions, Snippet, SortMode,
};
use opnterm_web_core::core::order::OrderKey;
use opnterm_web_core::edit::Change;
use opnterm_web_core::editing::{
    Layer, check_jump, credential_choices, credential_rows, folder_contents, folder_paths,
    inherited, jump_targets, next_order_key, next_snippet_key,
};
use opnterm_web_core::look;
use uuid::Uuid;
use wasm_bindgen::JsCast;

/// What the native editor calls a host's own login.
const OWN_CREDENTIAL_NAME: &str = "Just this host";

fn parse_id(s: &str) -> Option<Uuid> {
    Uuid::parse_str(s).ok()
}

/// Shown instead of an editor whose item is gone.
fn gone(what: &'static str) -> AnyView {
    view! { <p class="muted">{format!("This {what} was deleted.")}</p> }.into_any()
}

fn locked() -> AnyView {
    view! { <p class="muted">"The vault is locked."</p> }.into_any()
}

/// The settings every layer edits: login, "Connect through", tmux.
#[derive(Clone, Copy)]
struct Settings {
    /// "inherit", "saved" or "own".
    cred: RwSignal<String>,
    saved: RwSignal<String>,
    own_user: RwSignal<String>,
    own_kind: RwSignal<SignInKind>,
    own_pw: NodeRef<html::Input>,
    /// The host's own login already stores a password.
    own_has_pw: bool,
    /// "inherit", "direct" or a host id.
    jump: RwSignal<String>,
    /// "inherit", "on" or "off".
    tmux: RwSignal<String>,
    /// "inherit", "auto" or "p:" and a profile id.
    device: RwSignal<String>,
    /// A profile set in the apps that the browser does not have: kept.
    device_kept: StoredValue<Option<String>>,
    /// "inherit", "off", "per_session" or "stored".
    server: RwSignal<String>,
    /// "inherit", "on" or "off".
    metrics: RwSignal<String>,
    /// "inherit", "modern", "legacy" or "custom" (a set made in the apps,
    /// kept as it is).
    algorithms: RwSignal<String>,
}

fn tri_value(v: &Inheritable<bool>) -> &'static str {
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

fn algorithms_value(v: &Inheritable<AlgorithmPolicy>) -> &'static str {
    match v {
        Inheritable::Inherit => "inherit",
        Inheritable::Value(p) if *p == AlgorithmPolicy::modern() => "modern",
        Inheritable::Value(p) if *p == AlgorithmPolicy::with_legacy() => "legacy",
        Inheritable::Value(_) => "custom",
    }
}

fn server_value(v: &Inheritable<ServerSessions>) -> &'static str {
    match v {
        Inheritable::Inherit => "inherit",
        Inheritable::Value(ServerSessions::Off) => "off",
        Inheritable::Value(ServerSessions::PerSession) => "per_session",
        Inheritable::Value(ServerSessions::Stored) => "stored",
    }
}

fn server_of(s: &str) -> Inheritable<ServerSessions> {
    match s {
        "off" => Inheritable::Value(ServerSessions::Off),
        "per_session" => Inheritable::Value(ServerSessions::PerSession),
        "stored" => Inheritable::Value(ServerSessions::Stored),
        _ => Inheritable::Inherit,
    }
}

impl Settings {
    fn new(s: &HostSettings) -> Self {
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
        let tmux = match s.tmux {
            Inheritable::Inherit => "inherit",
            Inheritable::Value(true) => "on",
            Inheritable::Value(false) => "off",
        };
        let (device, device_kept) = match &s.device_profile {
            Inheritable::Inherit => ("inherit".to_string(), None),
            Inheritable::Value(DeviceProfile::Auto) => ("auto".to_string(), None),
            Inheritable::Value(DeviceProfile::Named(k)) => (
                format!("p:{k}"),
                look::profile_name(k).is_none().then(|| k.clone()),
            ),
        };
        Settings {
            cred: RwSignal::new(cred.into()),
            saved: RwSignal::new(saved),
            own_user: RwSignal::new(own_user),
            own_kind: RwSignal::new(own_kind),
            own_pw: NodeRef::new(),
            own_has_pw,
            jump: RwSignal::new(jump),
            tmux: RwSignal::new(tmux.into()),
            device: RwSignal::new(device),
            device_kept: StoredValue::new(device_kept),
            server: RwSignal::new(server_value(&s.server_sessions).into()),
            metrics: RwSignal::new(tri_value(&s.metrics).into()),
            algorithms: RwSignal::new(algorithms_value(&s.algorithms).into()),
        }
    }

    /// `base` with this form's settings; the others are kept as they are.
    fn build(&self, base: &HostSettings, ws: WorkspaceId) -> Result<HostSettings, String> {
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
                    sign_in: self.own_kind.get_untracked(),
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
        let device = self.device.get_untracked();
        out.device_profile = match device.as_str() {
            "auto" => Inheritable::Value(DeviceProfile::Auto),
            "inherit" => Inheritable::Inherit,
            other => match other.strip_prefix("p:") {
                Some(k) => Inheritable::Value(DeviceProfile::Named(k.to_string())),
                None => Inheritable::Inherit,
            },
        };
        out.server_sessions = server_of(&self.server.get_untracked());
        out.metrics = tri_of(&self.metrics.get_untracked());
        out.algorithms = match self.algorithms.get_untracked().as_str() {
            "modern" => Inheritable::Value(AlgorithmPolicy::modern()),
            "legacy" => Inheritable::Value(AlgorithmPolicy::with_legacy()),
            // A custom set stays as it was.
            "custom" => base.algorithms.clone(),
            _ => Inheritable::Inherit,
        };
        Ok(out)
    }

    /// Empties the password field. Called once a save is done, when the
    /// editor may be gone (the pane rebuilt by a sync meanwhile): then
    /// there is nothing to empty.
    fn clear_secrets(&self) {
        if let Some(i) = self.own_pw.try_get_untracked().flatten() {
            i.set_value("");
        }
    }
}

/// A `<select>` bound to `value`.
fn choice(
    label: &'static str,
    value: RwSignal<String>,
    options: impl Fn() -> Vec<(String, String)> + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <label>
            {label}
            <select
                prop:value=move || value.get()
                on:change=move |ev| value.set(event_target_value(&ev))
            >
                {move || {
                    let current = value.get();
                    options()
                        .into_iter()
                        .map(|(v, text)| {
                            let selected = v == current;
                            view! { <option value=v selected=selected>{text}</option> }
                        })
                        .collect_view()
                }}
            </select>
        </label>
    }
}

/// Login, "Connect through" and "Start in tmux", with what each would
/// inherit.
#[component]
fn SettingsFields(
    settings: Settings,
    #[prop(into)] layer: Signal<Layer>,
    /// Hosts can have a login of their own.
    own: bool,
    me: Option<HostId>,
) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let inh = Memo::new(move |_| {
        let at = layer.get();
        ctx.with_ws(|w| inherited(w, at))
    });
    // Follows the vault: a credential made below shows at once.
    let creds = move || ctx.with_ws_tracked(credential_choices).unwrap_or_default();
    let targets = ctx.with_ws(|w| jump_targets(w, me)).unwrap_or_default();
    let top = matches!(layer.get_untracked(), Layer::Workspace);
    let inherit_word = if top { "App default" } else { "Inherit" };
    let cred_modes = move || {
        let i = inh.get().map(|i| i.credential).unwrap_or_default();
        let mut v = vec![
            ("inherit".to_string(), format!("{inherit_word}: {i}")),
            ("saved".to_string(), "A saved credential".to_string()),
        ];
        if own {
            v.push(("own".to_string(), OWN_CREDENTIAL_NAME.to_string()));
        }
        v
    };
    let saved_options = move || {
        let mut v = vec![(String::new(), "Choose\u{2026}".to_string())];
        v.extend(creds().into_iter().map(|(id, t)| (id.0.to_string(), t)));
        v
    };
    let jump_options = move || {
        let i = inh.get().map(|i| i.jump).unwrap_or_default();
        let mut v = vec![
            ("inherit".to_string(), format!("{inherit_word}: {i}")),
            ("direct".to_string(), "Direct connection".to_string()),
        ];
        v.extend(targets.iter().map(|(id, t)| (id.0.to_string(), t.clone())));
        v
    };
    let tmux_options = move || {
        let i = inh.get().map(|i| i.tmux).unwrap_or_default();
        vec![
            ("inherit".to_string(), format!("{inherit_word}: {i}")),
            ("on".to_string(), "On".to_string()),
            ("off".to_string(), "Off".to_string()),
        ]
    };
    let kept = settings.device_kept.get_value();
    let device_options = move || {
        let i = inh.get().map(|i| i.device).unwrap_or_default();
        let mut v = vec![
            ("inherit".to_string(), format!("{inherit_word}: {i}")),
            ("auto".to_string(), "Auto-detect".to_string()),
        ];
        v.extend(
            look::profile_choices()
                .into_iter()
                .map(|(id, name)| (format!("p:{id}"), name)),
        );
        if let Some(k) = &kept {
            v.push((format!("p:{k}"), format!("{k} (made in the apps)")));
        }
        v
    };
    let server_options = move || {
        let i = inh.get().map(|i| i.server_sessions).unwrap_or_default();
        vec![
            ("inherit".to_string(), format!("{inherit_word}: {i}")),
            ("off".to_string(), ServerSessions::Off.label().to_string()),
            (
                "per_session".to_string(),
                ServerSessions::PerSession.label().to_string(),
            ),
            (
                "stored".to_string(),
                ServerSessions::Stored.label().to_string(),
            ),
        ]
    };
    // The effective choice for a select value (Inherit: what it inherits).
    let effective = move |v: &str| match server_of(v) {
        Inheritable::Value(x) => x,
        Inheritable::Inherit => inh
            .get_untracked()
            .map(|i| i.server_sessions_value)
            .unwrap_or(ServerSessions::Off),
    };
    let server_note = move || effective(&settings.server.get()).explanation().to_string();
    let metrics_options = move || {
        let i = inh.get().map(|i| i.metrics).unwrap_or_default();
        vec![
            ("inherit".to_string(), format!("{inherit_word}: {i}")),
            ("on".to_string(), "On".to_string()),
            ("off".to_string(), "Off".to_string()),
        ]
    };
    // Whether metrics end up on (Inherit: what it inherits).
    let metrics_on = move |v: &str| match tri_of(v) {
        Inheritable::Value(on) => on,
        Inheritable::Inherit => inh.get_untracked().is_some_and(|i| i.metrics_value),
    };
    let metrics_note = move || {
        let on = metrics_on(&settings.metrics.get());
        let kept = effective(&settings.server.get()) == ServerSessions::Stored;
        match (on, kept) {
            (true, true) => "The server checks this host and shows its status, CPU, memory, \
                             disk and Docker on the Dashboard. It gets the credential when you \
                             next connect, so connect once after saving."
                .to_string(),
            (true, false) => "Not checked yet: the server can only check a host whose \
                              credential it keeps (Run sessions on the server: Credential \
                              kept on the server)."
                .to_string(),
            (false, _) => "Off: the server does not check this host for the Dashboard.".to_string(),
        }
    };
    let custom_algorithms = settings.algorithms.get_untracked() == "custom";
    let algorithm_options = move || {
        let i = inh.get().map(|i| i.algorithms).unwrap_or_default();
        let mut v = vec![
            ("inherit".to_string(), format!("{inherit_word}: {i}")),
            ("modern".to_string(), "Modern only".to_string()),
            (
                "legacy".to_string(),
                "Also older ones (less secure)".to_string(),
            ),
        ];
        if custom_algorithms {
            v.push((
                "custom".to_string(),
                "A custom set (made in the apps)".to_string(),
            ));
        }
        v
    };
    let s = settings;
    view! {
        <fieldset>
            <legend>"Sign in"</legend>
            {choice("Login", s.cred, cred_modes)}
            <Show when=move || s.cred.get() == "saved">
                {choice("Saved credential", s.saved, saved_options)}
                <NewCredentialInline chosen=s.saved />
            </Show>
            <Show when=move || s.cred.get() == "own">
                <div class="row2">
                    <label>
                        "Username"
                        <input
                            type="text"
                            autocomplete="off"
                            prop:value=move || s.own_user.get()
                            on:input=move |ev| s.own_user.set(event_target_value(&ev))
                        />
                    </label>
                    <label>
                        "Signs in with"
                        <select on:change=move |ev| {
                            s.own_kind.set(if event_target_value(&ev) == "ask" {
                                SignInKind::AskEveryTime
                            } else {
                                SignInKind::Password
                            })
                        }>
                            <option value="password" selected=move || s.own_kind.get() != SignInKind::AskEveryTime>
                                "Password"
                            </option>
                            <option value="ask" selected=move || s.own_kind.get() == SignInKind::AskEveryTime>
                                "Ask every time"
                            </option>
                        </select>
                    </label>
                </div>
                <Show when=move || s.own_kind.get() == SignInKind::Password>
                    <label>
                        "Password"
                        <input
                            type="password"
                            autocomplete="new-password"
                            node_ref=s.own_pw
                            placeholder=if s.own_has_pw { "Saved. Leave empty to keep it." } else { "" }
                        />
                    </label>
                </Show>
            </Show>
        </fieldset>
        <fieldset>
            <legend>"Connection"</legend>
            {choice("Connect through", s.jump, jump_options)}
            {choice("Start in tmux", s.tmux, tmux_options)}
            {choice("Device type (highlighting)", s.device, device_options)}
            {choice("SSH algorithms", s.algorithms, algorithm_options)}
            <Show when=move || s.algorithms.get() == "legacy">
                <p class="muted small">
                    "Older algorithms (such as ssh-rsa with SHA-1, CBC ciphers and HMAC-SHA1) \
                     let old switches and routers connect, but are weaker. Allow them only for \
                     hosts that need them."
                </p>
            </Show>
        </fieldset>
        <fieldset>
            <legend>"Server sessions"</legend>
            <label>
                "Run sessions on the server"
                <select
                    prop:value=move || s.server.get()
                    on:change=move |ev| {
                        let next = event_target_value(&ev);
                        let prev = s.server.get_untracked();
                        let (before, after) = (effective(&prev), effective(&next));
                        let ok = !after.hands_over_more(before)
                            || after
                                .confirmation(!own)
                                .is_none_or(|(title, body, _)| {
                                    browser::confirm(&format!("{title}\n\n{body}"))
                                });
                        if ok {
                            s.server.set(next);
                        } else {
                            // Setting it again puts the select back.
                            s.server.set(prev);
                        }
                    }
                >
                    {move || {
                        let current = s.server.get();
                        server_options()
                            .into_iter()
                            .map(|(v, text)| {
                                let selected = v == current;
                                view! { <option value=v selected=selected>{text}</option> }
                            })
                            .collect_view()
                    }}
                </select>
            </label>
            <p class="muted small">{server_note}</p>
            <label>
                "Collect metrics"
                <select
                    prop:value=move || s.metrics.get()
                    on:change=move |ev| {
                        let next = event_target_value(&ev);
                        s.metrics.set(next.clone());
                        // Metrics need the credential kept on the server:
                        // offer it in the same step (with the usual question).
                        let server = effective(&s.server.get_untracked());
                        if metrics_on(&next) && server != ServerSessions::Stored {
                            let ok = ServerSessions::Stored
                                .confirmation(!own)
                                .is_none_or(|(title, body, _)| {
                                    browser::confirm(&format!(
                                        "Collect metrics needs the credential kept on the \
                                         server.\n\n{title}\n\n{body}"
                                    ))
                                });
                            if ok {
                                s.server.set("stored".into());
                            }
                        }
                    }
                >
                    {move || {
                        let current = s.metrics.get();
                        metrics_options()
                            .into_iter()
                            .map(|(v, text)| {
                                let selected = v == current;
                                view! { <option value=v selected=selected>{text}</option> }
                            })
                            .collect_view()
                    }}
                </select>
            </label>
            <p class="muted small">{metrics_note}</p>
        </fieldset>
    }
}

fn protocol_value(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "ssh",
        Protocol::Telnet => "telnet",
        Protocol::Serial => "serial",
        Protocol::Rdp => "rdp",
        Protocol::Vnc => "vnc",
    }
}

fn protocol_of(s: &str) -> Protocol {
    match s {
        "telnet" => Protocol::Telnet,
        "serial" => Protocol::Serial,
        "rdp" => Protocol::Rdp,
        "vnc" => Protocol::Vnc,
        _ => Protocol::Ssh,
    }
}

fn folder_options(ctx: Ctx, except: Option<FolderId>) -> Vec<(String, String)> {
    let mut v = vec![(String::new(), "No folder (top level)".to_string())];
    v.extend(
        ctx.with_ws(|w| folder_paths(w, except))
            .unwrap_or_default()
            .into_iter()
            .map(|(id, p)| (id.0.to_string(), p)),
    );
    v
}

/// The error line and the Save / Cancel / Delete buttons.
fn form_end(
    error: RwSignal<Option<String>>,
    saving: RwSignal<bool>,
    cancel: impl Fn() + 'static,
    delete: Option<Box<dyn Fn()>>,
) -> impl IntoView {
    view! {
        <Show when=move || error.get().is_some()>
            <p class="err" role="alert">{move || error.get()}</p>
        </Show>
        <div class="actions">
            <button type="submit" disabled=move || saving.get()>
                {move || if saving.get() { "Saving\u{2026}" } else { "Save" }}
            </button>
            <button type="button" class="secondary" on:click=move |_| cancel()>"Cancel"</button>
            {delete.map(|d| view! {
                <span class="spacer"></span>
                <button type="button" class="danger" on:click=move |_| d()>"Delete"</button>
            })}
        </div>
    }
}

fn errors_text<E: Copy>(errs: &[E], message: impl Fn(E) -> &'static str) -> String {
    errs.iter()
        .map(|e| message(*e))
        .collect::<Vec<_>>()
        .join(" ")
}

#[component]
pub fn HostEditor(id: Option<HostId>, folder: Option<FolderId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let Some((ws, base)) = ctx.with_ws(|w| (w.id(), id.and_then(|i| w.host(i).cloned()))) else {
        return locked();
    };
    if id.is_some() && base.is_none() {
        return gone("host");
    }
    let form = base
        .as_ref()
        .map_or_else(|| HostForm::new_in(folder), HostForm::from_host);
    let host_id = base.as_ref().map_or_else(HostId::new, |b| b.id);
    let name = RwSignal::new(form.name.clone());
    let address = RwSignal::new(form.address.clone());
    let port = RwSignal::new(form.port.clone());
    let port_touched = RwSignal::new(form.port_touched);
    let protocol = RwSignal::new(protocol_value(form.protocol).to_string());
    let in_folder = RwSignal::new(form.folder.map(|f| f.0.to_string()).unwrap_or_default());
    let settings = Settings::new(&form.settings);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let folder_now = move || parse_id(&in_folder.get()).map(FolderId);
    let layer = Signal::derive(move || Layer::Host {
        id: host_id,
        folder: folder_now(),
    });
    let mut protocols = vec![
        ("ssh".to_string(), "SSH".to_string()),
        ("telnet".to_string(), "Telnet".to_string()),
    ];
    if !form.protocol.available_in_this_release() {
        let p = protocol_value(form.protocol);
        protocols.push((
            p.to_string(),
            opnterm_web_core::view::protocol_label(form.protocol).to_string(),
        ));
    }
    // The port follows the protocol until it is edited (not when the
    // editor opens: an existing host keeps what it has).
    Effect::new(move |prev: Option<String>| {
        let now = protocol.get();
        if prev.as_ref().is_some_and(|p| *p != now) && !port_touched.get_untracked() {
            let p = protocol_of(&now);
            port.set(p.default_port().map(|p| p.to_string()).unwrap_or_default());
        }
        now
    });
    let base_settings = form.settings.clone();
    let save_base = base.clone();
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        error.set(None);
        let s = match settings.build(&base_settings, ws) {
            Ok(s) => s,
            Err(e) => return error.set(Some(e)),
        };
        let f = HostForm {
            name: name.get_untracked(),
            address: address.get_untracked(),
            port: port.get_untracked(),
            protocol: protocol_of(&protocol.get_untracked()),
            folder: parse_id(&in_folder.get_untracked()).map(FolderId),
            settings: s,
            port_touched: port_touched.get_untracked(),
        };
        let mut host = match f.to_host(save_base.as_ref(), ws) {
            Ok(h) => h,
            Err(errs) => return error.set(Some(errors_text(&errs, |e| e.message()))),
        };
        host.id = host_id;
        if save_base.as_ref().is_none_or(|b| b.folder != host.folder) {
            host.order_key = ctx
                .with_ws(|w| next_order_key(w, host.folder, false))
                .unwrap_or_else(OrderKey::first);
        }
        if let Some(Err(e)) = ctx.with_ws(|w| check_jump(w, &host)) {
            return error.set(Some(e));
        }
        saving.set(true);
        let here = ctx.pane.get_untracked();
        ctx.change(Change::Host(Box::new(host)), move |r| {
            saving.set(false);
            match r {
                Ok(()) => {
                    settings.clear_secrets();
                    ctx.move_from(here, Pane::Host(host_id));
                }
                Err(e) => error.set(Some(format!("Not saved: {e}."))),
            }
        });
    };
    let existing = base.is_some();
    let cancel = move || {
        ctx.pane.set(if existing {
            Pane::Host(host_id)
        } else {
            Pane::Empty
        })
    };
    let delete = base.as_ref().map(|b| {
        let n = b.name.clone();
        Box::new(move || {
            if !browser::confirm(&delete_text("host", &n)) {
                return;
            }
            let here = ctx.pane.get_untracked();
            ctx.change(Change::Delete(ws, host_id.0), move |r| match r {
                Ok(()) => ctx.move_from(here, Pane::Empty),
                Err(e) => error.set(Some(format!("Not deleted: {e}."))),
            });
        }) as Box<dyn Fn()>
    });
    let me = base.as_ref().map(|b| b.id);
    view! {
        <h2>{if existing { "Edit host" } else { "New host" }}</h2>
        <form class="editor" on:submit=save>
            <label>
                "Name"
                <input
                    type="text"
                    required
                    autocomplete="off"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))
                />
            </label>
            <div class="row2">
                {choice("Protocol", protocol, move || protocols.clone())}
                {choice("Folder", in_folder, move || folder_options(ctx, None))}
            </div>
            <NewFolderInline chosen=in_folder />
            <div class="row2 wide-first">
                <label>
                    "Address"
                    <input
                        type="text"
                        autocomplete="off"
                        spellcheck="false"
                        prop:value=move || address.get()
                        on:input=move |ev| address.set(event_target_value(&ev))
                    />
                </label>
                <label>
                    "Port"
                    <input
                        type="text"
                        inputmode="numeric"
                        autocomplete="off"
                        prop:value=move || port.get()
                        on:input=move |ev| {
                            port_touched.set(true);
                            port.set(event_target_value(&ev));
                        }
                    />
                </label>
            </div>
            <SettingsFields settings=settings layer=layer own=true me=me />
            <p class="muted small">
                "Port forwards, terminal and other settings are edited in the apps; saving \
                 here keeps them."
            </p>
            {form_end(error, saving, cancel, delete)}
        </form>
    }
    .into_any()
}

/// "New folder…" under a folder picker: makes a folder inside the one
/// chosen (or at the top level) and chooses it, without leaving the form
/// it is in.
#[component]
fn NewFolderInline(chosen: RwSignal<String>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let open = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let create = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let n = name.get_untracked().trim().to_string();
        if n.is_empty() {
            return error.set(Some("Enter a name for the folder.".into()));
        }
        let Some(ws) = ctx.with_ws(|w| w.id()) else {
            return;
        };
        let parent = parse_id(&chosen.get_untracked()).map(FolderId);
        let id = FolderId::new();
        let f = Folder {
            id,
            workspace: ws,
            parent,
            name: n,
            sort_mode: SortMode::Custom,
            order_key: ctx
                .with_ws(|w| next_order_key(w, parent, true))
                .unwrap_or_else(OrderKey::first),
            defaults: HostSettings::default(),
        };
        saving.set(true);
        ctx.change(Change::Folder(Box::new(f)), move |r| {
            // The form may be gone by now (closed meanwhile).
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    ctx.expanded.update(|e| {
                        e.insert(id);
                    });
                    let _ = chosen.try_set(id.0.to_string());
                    let _ = name.try_set(String::new());
                    let _ = open.try_set(false);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not created: {e}.")));
                }
            }
        });
    };
    let inside = move || {
        let current = chosen.get();
        folder_options(ctx, None)
            .into_iter()
            .find(|(v, _)| *v == current)
            .filter(|(v, _)| !v.is_empty())
            .map_or_else(
                || "At the top level.".to_string(),
                |(_, path)| format!("Inside \u{201c}{path}\u{201d}."),
            )
    };
    view! {
        <Show
            when=move || open.get()
            fallback=move || view! {
                <div class="actions">
                    <button type="button" class="secondary small" on:click=move |_| open.set(true)>
                        "New folder\u{2026}"
                    </button>
                </div>
            }
        >
            <div class="inline-new">
                <label>
                    "New folder"
                    <input
                        type="text"
                        autocomplete="off"
                        prop:value=move || name.get()
                        on:input=move |ev| name.set(event_target_value(&ev))
                        // Enter makes the folder, not the host.
                        on:keydown=move |ev: leptos::ev::KeyboardEvent| {
                            if ev.key() == "Enter" {
                                ev.prevent_default();
                                create();
                            }
                        }
                    />
                </label>
                <p class="muted small">{inside}</p>
                <Show when=move || error.get().is_some()>
                    <p class="err" role="alert">{move || error.get()}</p>
                </Show>
                <div class="actions">
                    <button type="button" disabled=move || saving.get() on:click=move |_| create()>
                        {move || if saving.get() { "Creating\u{2026}" } else { "Create folder" }}
                    </button>
                    <button
                        type="button"
                        class="secondary"
                        on:click=move |_| {
                            error.set(None);
                            open.set(false);
                        }
                    >
                        "Cancel"
                    </button>
                </div>
            </div>
        </Show>
    }
}

/// "New credential…" under the saved-credential picker: a password (or
/// ask every time) credential, saved and chosen without leaving the form.
/// Keys are added under Credentials (a key file needs the full editor).
#[component]
fn NewCredentialInline(chosen: RwSignal<String>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let open = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let username = RwSignal::new(String::new());
    let kind = RwSignal::new(SignInKind::Password);
    let pw: NodeRef<html::Input> = NodeRef::new();
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let none_yet = move || {
        ctx.with_ws_tracked(credential_choices)
            .is_none_or(|c| c.is_empty())
    };
    let close = move || {
        error.set(None);
        name.set(String::new());
        username.set(String::new());
        if let Some(i) = pw.get_untracked() {
            i.set_value("");
        }
        open.set(false);
    };
    let create = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let Some(ws) = ctx.with_ws(|w| w.id()) else {
            return;
        };
        let draft = CredentialDraft {
            name: name.get_untracked(),
            username: username.get_untracked(),
            sign_in: kind.get_untracked(),
            password: pw.get_untracked().map(|i| i.value()).unwrap_or_default(),
            ..CredentialDraft::default()
        };
        let c: Credential = match draft.to_credential(None, ws) {
            Ok(c) => c,
            Err(errs) => return error.set(Some(errors_text(&errs, |e| e.message()))),
        };
        let id = c.id;
        saving.set(true);
        ctx.change(Change::Credential(Box::new(c)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    let _ = chosen.try_set(id.0.to_string());
                    if let Some(i) = pw.try_get_untracked().flatten() {
                        i.set_value("");
                    }
                    let _ = name.try_set(String::new());
                    let _ = username.try_set(String::new());
                    let _ = open.try_set(false);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not created: {e}.")));
                }
            }
        });
    };
    // Enter makes the credential, not the host or folder.
    let enter = move |ev: leptos::ev::KeyboardEvent| {
        if ev.key() == "Enter" {
            ev.prevent_default();
            create();
        }
    };
    view! {
        <Show
            when=move || open.get()
            fallback=move || view! {
                <Show when=none_yet>
                    <p class="muted small">"No saved credentials yet."</p>
                </Show>
                <div class="actions">
                    <button type="button" class="secondary small" on:click=move |_| open.set(true)>
                        "New credential\u{2026}"
                    </button>
                </div>
            }
        >
            <div class="inline-new">
                <label>
                    "Credential name"
                    <input
                        type="text"
                        autocomplete="off"
                        prop:value=move || name.get()
                        on:input=move |ev| name.set(event_target_value(&ev))
                        on:keydown=enter
                    />
                </label>
                <div class="row2">
                    <label>
                        "Username"
                        <input
                            type="text"
                            autocomplete="off"
                            prop:value=move || username.get()
                            on:input=move |ev| username.set(event_target_value(&ev))
                            on:keydown=enter
                        />
                    </label>
                    <label>
                        "Signs in with"
                        <select on:change=move |ev| {
                            kind.set(if event_target_value(&ev) == "ask" {
                                SignInKind::AskEveryTime
                            } else {
                                SignInKind::Password
                            })
                        }>
                            <option value="password" selected=move || kind.get() != SignInKind::AskEveryTime>
                                "Password"
                            </option>
                            <option value="ask" selected=move || kind.get() == SignInKind::AskEveryTime>
                                "Ask every time"
                            </option>
                        </select>
                    </label>
                </div>
                <Show when=move || kind.get() == SignInKind::Password>
                    <label>
                        "Password"
                        <input type="password" autocomplete="new-password" node_ref=pw on:keydown=enter />
                    </label>
                </Show>
                <p class="muted small">"For a private key, add the credential under Credentials."</p>
                <Show when=move || error.get().is_some()>
                    <p class="err" role="alert">{move || error.get()}</p>
                </Show>
                <div class="actions">
                    <button type="button" disabled=move || saving.get() on:click=move |_| create()>
                        {move || if saving.get() { "Creating\u{2026}" } else { "Create credential" }}
                    </button>
                    <button type="button" class="secondary" on:click=move |_| close()>"Cancel"</button>
                </div>
            </div>
        </Show>
    }
}

#[component]
pub fn FolderEditor(id: Option<FolderId>, parent: Option<FolderId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let Some((ws, base)) = ctx.with_ws(|w| (w.id(), id.and_then(|i| w.folder(i).cloned()))) else {
        return locked();
    };
    if id.is_some() && base.is_none() {
        return gone("folder");
    }
    let folder_id = base.as_ref().map_or_else(FolderId::new, |b| b.id);
    let name = RwSignal::new(base.as_ref().map(|b| b.name.clone()).unwrap_or_default());
    let start_parent = base.as_ref().map_or(parent, |b| b.parent);
    let in_parent = RwSignal::new(start_parent.map(|f| f.0.to_string()).unwrap_or_default());
    let sort = RwSignal::new(
        match base.as_ref().map(|b| b.sort_mode) {
            Some(SortMode::Alphabetical) => "alpha",
            _ => "custom",
        }
        .to_string(),
    );
    let defaults = base
        .as_ref()
        .map(|b| b.defaults.clone())
        .unwrap_or_default();
    let settings = Settings::new(&defaults);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let layer = Signal::derive(move || Layer::Folder {
        parent: parse_id(&in_parent.get()).map(FolderId),
    });
    let save_base = base.clone();
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        error.set(None);
        let n = name.get_untracked().trim().to_string();
        if n.is_empty() {
            return error.set(Some("Enter a name.".into()));
        }
        let d = match settings.build(&defaults, ws) {
            Ok(d) => d,
            Err(e) => return error.set(Some(e)),
        };
        let parent = parse_id(&in_parent.get_untracked()).map(FolderId);
        let order_key = match &save_base {
            Some(b) if b.parent == parent => b.order_key.clone(),
            _ => ctx
                .with_ws(|w| next_order_key(w, parent, true))
                .unwrap_or_else(OrderKey::first),
        };
        let f = Folder {
            id: folder_id,
            workspace: ws,
            parent,
            name: n,
            sort_mode: if sort.get_untracked() == "alpha" {
                SortMode::Alphabetical
            } else {
                SortMode::Custom
            },
            order_key,
            defaults: d,
        };
        saving.set(true);
        let here = ctx.pane.get_untracked();
        ctx.change(Change::Folder(Box::new(f)), move |r| {
            saving.set(false);
            match r {
                Ok(()) => {
                    ctx.expanded.update(|e| {
                        e.insert(folder_id);
                    });
                    ctx.move_from(here, Pane::Empty);
                }
                Err(e) => error.set(Some(format!("Not saved: {e}."))),
            }
        });
    };
    let delete = base.as_ref().map(|b| {
        let n = b.name.clone();
        Box::new(move || {
            let (folders, hosts) = ctx
                .with_ws(|w| folder_contents(w, folder_id))
                .unwrap_or_default();
            if !browser::confirm(&delete_folder_text(&n, folders, hosts)) {
                return;
            }
            let here = ctx.pane.get_untracked();
            ctx.change(Change::DeleteFolder(ws, folder_id), move |r| match r {
                Ok(()) => ctx.move_from(here, Pane::Empty),
                Err(e) => error.set(Some(format!("Not deleted: {e}."))),
            });
        }) as Box<dyn Fn()>
    });
    let existing = base.is_some();
    view! {
        <h2>{if existing { "Edit folder" } else { "New folder" }}</h2>
        <form class="editor" on:submit=save>
            <label>
                "Name"
                <input
                    type="text"
                    required
                    autocomplete="off"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))
                />
            </label>
            <div class="row2">
                {choice("Inside", in_parent, move || folder_options(ctx, Some(folder_id)))}
                {choice("Order", sort, || vec![
                    ("custom".to_string(), "As arranged".to_string()),
                    ("alpha".to_string(), "Alphabetical".to_string()),
                ])}
            </div>
            <p class="muted small">"Hosts in this folder (and folders inside it) get these unless they set their own."</p>
            <SettingsFields settings=settings layer=layer own=false me=None />
            {form_end(error, saving, move || ctx.pane.set(Pane::Empty), delete)}
        </form>
    }
    .into_any()
}

/// The saved credentials, in the list on the left.
#[component]
pub fn CredentialList() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let rows = move || ctx.with_ws_tracked(credential_rows).unwrap_or_default();
    view! {
        <div class="toolbar">
            <button class="secondary" on:click=move |_| ctx.pane.set(Pane::Credential(None))>
                "New credential"
            </button>
        </div>
        <ul class="rows">
            {move || {
                rows()
                    .into_iter()
                    .map(|r| {
                        let id = r.id;
                        view! {
                            <li>
                                <button
                                    class="row host d0"
                                    class:selected=move || ctx.pane.get() == Pane::Credential(Some(id))
                                    on:click=move |_| ctx.pane.set(Pane::Credential(Some(id)))
                                >
                                    <span class="name">{r.name}</span>
                                    <span class="muted small">
                                        {format!("{} \u{b7} {}", r.signs_in, r.used_by)}
                                    </span>
                                </button>
                            </li>
                        }
                    })
                    .collect_view()
            }}
        </ul>
        <Show when=move || rows().is_empty()>
            <p class="muted small empty">
                "No saved credentials. One credential can sign in to many hosts, or to every \
                 host in a folder."
            </p>
        </Show>
    }
}

#[component]
pub fn CredentialEditor(id: Option<CredentialId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let Some((ws, base)) = ctx.with_ws(|w| {
        (
            w.id(),
            id.and_then(|i| w.credentials.iter().find(|c| c.id == i).cloned()),
        )
    }) else {
        return locked();
    };
    if id.is_some() && base.is_none() {
        return gone("credential");
    }
    let start = base
        .as_ref()
        .map(CredentialDraft::from_credential)
        .unwrap_or_default();
    let name = RwSignal::new(start.name.clone());
    let username = RwSignal::new(start.username.clone());
    let domain = RwSignal::new(start.domain.clone());
    let kind = RwSignal::new(start.sign_in);
    let pw: NodeRef<html::Input> = NodeRef::new();
    let key: NodeRef<html::Textarea> = NodeRef::new();
    let pass: NodeRef<html::Input> = NodeRef::new();
    let key_note = RwSignal::new(None::<String>);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let keeps = |k: SignInKind| {
        let d = CredentialDraft {
            sign_in: k,
            ..CredentialDraft::default()
        };
        d.keeps_secret(base.as_ref())
    };
    let keeps_pw = keeps(SignInKind::Password);
    let keeps_key = keeps(SignInKind::Key);
    let is_agent = matches!(start.sign_in, SignInKind::Agent);
    let usage = id.and_then(|i| {
        ctx.with_ws(|w| credential_rows(w).into_iter().find(|r| r.id == i))
            .flatten()
    });
    let save_base = base.clone();
    let save_start = start.clone();
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        error.set(None);
        let draft = CredentialDraft {
            name: name.get_untracked(),
            username: username.get_untracked(),
            domain: domain.get_untracked(),
            sign_in: kind.get_untracked(),
            password: pw.get_untracked().map(|i| i.value()).unwrap_or_default(),
            private_key: key.get_untracked().map(|t| t.value()).unwrap_or_default(),
            key_passphrase: pass.get_untracked().map(|i| i.value()).unwrap_or_default(),
            ..save_start.clone()
        };
        let c: Credential = match draft.to_credential(save_base.as_ref(), ws) {
            Ok(c) => c,
            Err(errs) => return error.set(Some(errors_text(&errs, |e| e.message()))),
        };
        let cid = c.id;
        saving.set(true);
        let here = ctx.pane.get_untracked();
        ctx.change(Change::Credential(Box::new(c)), move |r| {
            saving.set(false);
            match r {
                Ok(()) => {
                    // The editor may be gone by now (the pane rebuilt by a
                    // sync meanwhile): its fields with it.
                    for i in [pw.try_get_untracked(), pass.try_get_untracked()]
                        .into_iter()
                        .flatten()
                        .flatten()
                    {
                        i.set_value("");
                    }
                    if let Some(t) = key.try_get_untracked().flatten() {
                        t.set_value("");
                    }
                    ctx.move_from(here, Pane::Credential(Some(cid)));
                    key_note.set(None);
                }
                Err(e) => error.set(Some(format!("Not saved: {e}."))),
            }
        });
    };
    let load_key = move |ev: leptos::ev::Event| {
        let Some(input) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        let Some(file) = input.files().and_then(|f| f.get(0)) else {
            return;
        };
        input.set_value("");
        leptos::task::spawn_local(async move {
            match browser::read_text_file(&file).await {
                Ok(text) => {
                    key_note.set(Some(private_key_label(&text)));
                    // Gone meanwhile with its editor: dropped.
                    if let Some(t) = key.try_get_untracked().flatten() {
                        t.set_value(&text);
                    }
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let delete = base.as_ref().map(|b| {
        let n = b.name.clone();
        let (used_by, hosts) = usage
            .as_ref()
            .map_or((String::new(), 0), |u| (u.used_by.clone(), u.hosts));
        let cid = b.id;
        Box::new(move || {
            if !browser::confirm(&delete_credential_text(&n, &used_by, hosts)) {
                return;
            }
            let here = ctx.pane.get_untracked();
            ctx.change(Change::Delete(ws, cid.0), move |r| match r {
                Ok(()) => ctx.move_from(here, Pane::Empty),
                Err(e) => error.set(Some(format!("Not deleted: {e}."))),
            });
        }) as Box<dyn Fn()>
    });
    let existing = base.is_some();
    let kinds = move || {
        let mut v = vec![
            (SignInKind::Password, "Password"),
            (SignInKind::Key, "Private key"),
            (SignInKind::AskEveryTime, "Ask every time"),
        ];
        if is_agent {
            v.push((SignInKind::Agent, "SSH agent (the apps only)"));
        }
        v
    };
    view! {
        <h2>{if existing { "Edit credential" } else { "New credential" }}</h2>
        {usage.map(|u| view! { <p class="muted small">{format!("Used by: {}", u.used_by)}</p> })}
        <form class="editor" on:submit=save>
            <label>
                "Name"
                <input
                    type="text"
                    required
                    autocomplete="off"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))
                />
            </label>
            <div class="row2">
                <label>
                    "Username"
                    <input
                        type="text"
                        autocomplete="off"
                        spellcheck="false"
                        prop:value=move || username.get()
                        on:input=move |ev| username.set(event_target_value(&ev))
                    />
                </label>
                <label>
                    "Domain (optional)"
                    <input
                        type="text"
                        autocomplete="off"
                        prop:value=move || domain.get()
                        on:input=move |ev| domain.set(event_target_value(&ev))
                    />
                </label>
            </div>
            <label>
                "Signs in with"
                <select on:change=move |ev| {
                    kind.set(match event_target_value(&ev).as_str() {
                        "key" => SignInKind::Key,
                        "ask" => SignInKind::AskEveryTime,
                        "agent" => SignInKind::Agent,
                        _ => SignInKind::Password,
                    })
                }>
                    {kinds()
                        .into_iter()
                        .map(|(k, label)| {
                            let v = match k {
                                SignInKind::Password => "password",
                                SignInKind::Key => "key",
                                SignInKind::AskEveryTime => "ask",
                                SignInKind::Agent => "agent",
                            };
                            view! { <option value=v selected=move || kind.get() == k>{label}</option> }
                        })
                        .collect_view()}
                </select>
            </label>
            <Show when=move || kind.get() == SignInKind::Password>
                <label>
                    "Password"
                    <input
                        type="password"
                        autocomplete="new-password"
                        node_ref=pw
                        placeholder=if keeps_pw { "Saved. Leave empty to keep it." } else { "" }
                    />
                </label>
            </Show>
            <Show when=move || kind.get() == SignInKind::Key>
                <label>
                    "Private key"
                    <textarea
                        class="mono"
                        rows="6"
                        spellcheck="false"
                        autocomplete="off"
                        node_ref=key
                        placeholder=if keeps_key {
                            "A key is saved. Paste or load another to replace it."
                        } else {
                            "-----BEGIN OPENSSH PRIVATE KEY-----"
                        }
                        on:input=move |ev| {
                            let t = event_target_value(&ev);
                            key_note.set((!t.trim().is_empty()).then(|| private_key_label(&t)));
                        }
                    ></textarea>
                </label>
                <label class="file">
                    "Or load it from a file"
                    <input type="file" on:change=load_key />
                </label>
                <Show when=move || key_note.get().is_some()>
                    <p class="muted small">{move || key_note.get()}</p>
                </Show>
                <label>
                    "Key passphrase (if it has one)"
                    <input
                        type="password"
                        autocomplete="off"
                        node_ref=pass
                        placeholder=if keeps_key { "Leave empty to keep the saved one." } else { "" }
                    />
                </label>
            </Show>
            <Show when=move || kind.get() == SignInKind::Agent>
                <p class="muted small">"The SSH agent is on the computer running the app; the browser cannot use it."</p>
            </Show>
            <p class="muted small">"Saved passwords and keys are encrypted in this browser before they are sent."</p>
            {form_end(error, saving, move || ctx.pane.set(Pane::Empty), delete)}
        </form>
    }
    .into_any()
}

/// The snippets, in the list on the left.
#[component]
pub fn SnippetList() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let rows = move || {
        ctx.with_ws_tracked(|w| {
            w.snippets
                .iter()
                .map(|s| {
                    (
                        s.id,
                        s.name.clone(),
                        s.body.lines().next().unwrap_or("").to_string(),
                    )
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    view! {
        <div class="toolbar">
            <button class="secondary" on:click=move |_| ctx.pane.set(Pane::Snippet(None))>
                "New snippet"
            </button>
        </div>
        <ul class="rows">
            {move || {
                rows()
                    .into_iter()
                    .map(|(id, name, first)| {
                        view! {
                            <li>
                                <button
                                    class="row host d0"
                                    class:selected=move || ctx.pane.get() == Pane::Snippet(Some(id))
                                    on:click=move |_| ctx.pane.set(Pane::Snippet(Some(id)))
                                >
                                    <span class="name">{name}</span>
                                    <span class="muted small mono">{first}</span>
                                </button>
                            </li>
                        }
                    })
                    .collect_view()
            }}
        </ul>
        <Show when=move || rows().is_empty()>
            <p class="muted small empty">"No snippets. A snippet is a command you send to a terminal."</p>
        </Show>
    }
}

#[component]
pub fn SnippetEditor(id: Option<SnippetId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let Some((ws, base)) = ctx.with_ws(|w| {
        (
            w.id(),
            id.and_then(|i| w.snippets.iter().find(|s| s.id == i).cloned()),
        )
    }) else {
        return locked();
    };
    if id.is_some() && base.is_none() {
        return gone("snippet");
    }
    let snippet_id = base.as_ref().map_or_else(SnippetId::new, |b| b.id);
    let name = RwSignal::new(base.as_ref().map(|b| b.name.clone()).unwrap_or_default());
    let body = RwSignal::new(base.as_ref().map(|b| b.body.clone()).unwrap_or_default());
    let show_for = RwSignal::new(
        base.as_ref()
            .and_then(|b| b.profile.clone())
            .unwrap_or_default(),
    );
    let kept = base
        .as_ref()
        .and_then(|b| b.profile.clone())
        .filter(|p| look::profile_name(p).is_none());
    let show_for_options = move || {
        let mut v = vec![(String::new(), "Any device".to_string())];
        v.extend(look::profile_choices());
        if let Some(k) = &kept {
            v.push((k.clone(), format!("{k} (made in the apps)")));
        }
        v
    };
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let save_base = base.clone();
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let n = name.get_untracked().trim().to_string();
        let b = body.get_untracked();
        if n.is_empty() {
            return error.set(Some("Enter a name.".into()));
        }
        if b.trim().is_empty() {
            return error.set(Some("Enter the command to send.".into()));
        }
        let s = Snippet {
            id: snippet_id,
            workspace: ws,
            name: n,
            body: b,
            profile: Some(show_for.get_untracked()).filter(|p| !p.is_empty()),
            order_key: save_base.as_ref().map_or_else(
                || {
                    ctx.with_ws(next_snippet_key)
                        .unwrap_or_else(OrderKey::first)
                },
                |s| s.order_key.clone(),
            ),
        };
        saving.set(true);
        let here = ctx.pane.get_untracked();
        ctx.change(Change::Snippet(Box::new(s)), move |r| {
            saving.set(false);
            match r {
                Ok(()) => ctx.move_from(here, Pane::Snippet(Some(snippet_id))),
                Err(e) => error.set(Some(format!("Not saved: {e}."))),
            }
        });
    };
    let delete = base.as_ref().map(|b| {
        let n = b.name.clone();
        Box::new(move || {
            if !browser::confirm(&delete_text("snippet", &n)) {
                return;
            }
            let here = ctx.pane.get_untracked();
            ctx.change(Change::Delete(ws, snippet_id.0), move |r| match r {
                Ok(()) => ctx.move_from(here, Pane::Empty),
                Err(e) => error.set(Some(format!("Not deleted: {e}."))),
            });
        }) as Box<dyn Fn()>
    });
    let existing = base.is_some();
    view! {
        <h2>{if existing { "Edit snippet" } else { "New snippet" }}</h2>
        <form class="editor" on:submit=save>
            <label>
                "Name"
                <input
                    type="text"
                    required
                    autocomplete="off"
                    prop:value=move || name.get()
                    on:input=move |ev| name.set(event_target_value(&ev))
                />
            </label>
            <label>
                "Command"
                <textarea
                    class="mono"
                    rows="6"
                    spellcheck="false"
                    prop:value=move || body.get()
                    on:input=move |ev| body.set(event_target_value(&ev))
                ></textarea>
            </label>
            {choice("Show for", show_for, show_for_options)}
            <p class="muted small">
                "Send snippets from the Snippets panel beside your sessions. \u{201c}Show for\u{201d} \
                 limits one to terminals highlighted as that device type."
            </p>
            {form_end(error, saving, move || ctx.pane.set(Pane::Empty), delete)}
        </form>
    }
    .into_any()
}

/// The workspace: its defaults, sync and conflict notices.
#[component]
pub fn WorkspacePane() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let Some((ws, name, defaults)) = ctx.with_ws(|w| {
        (
            w.id(),
            w.name().to_string(),
            w.workspace_ref().defaults.clone(),
        )
    }) else {
        return locked();
    };
    let settings = Settings::new(&defaults);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let saved = RwSignal::new(false);
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        error.set(None);
        saved.set(false);
        let d = match settings.build(&defaults, ws) {
            Ok(d) => d,
            Err(e) => return error.set(Some(e)),
        };
        saving.set(true);
        ctx.change(Change::Defaults(ws, Box::new(d)), move |r| {
            saving.set(false);
            match r {
                Ok(()) => saved.set(true),
                Err(e) => error.set(Some(format!("Not saved: {e}."))),
            }
        });
    };
    let notices = move || {
        ctx.with_vault(|v| {
            v.notices
                .iter()
                .filter(|n| n.workspace == ws)
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    let unsynced = move || ctx.with_vault(|v| unsynced_note(v.pending)).flatten();
    let act = move |c: Change| {
        ctx.change(c, move |r| {
            if let Err(e) = r {
                error.set(Some(e));
            }
        })
    };
    view! {
        <h2>{name}</h2>
        <form class="editor" on:submit=save>
            <h3>"Workspace defaults"</h3>
            <p class="muted small">"Every folder and host in this workspace gets these unless it sets its own."</p>
            <SettingsFields settings=settings layer=Layer::Workspace own=false me=None />
            <Show when=move || saved.get()>
                <p class="note" role="status">"Saved."</p>
            </Show>
            {form_end(error, saving, move || ctx.section.set(Section::Hosts), None)}
        </form>
        <SessionsKey />
        <h3>"Sync"</h3>
        <p class="muted small">
            {move || unsynced().unwrap_or_else(|| "Everything is synced.".into())}
        </p>
        <Show when=move || !notices().is_empty()>
            <h3>{move || format!("Conflicts ({})", notices().len())}</h3>
            <p class="muted small">
                "Both devices changed the same thing; the later change was kept. Restore puts \
                 this version back."
            </p>
            <ul class="notices">
                {move || {
                    notices()
                        .into_iter()
                        .map(|n| {
                            let id = n.id;
                            let reason = n.notice.reason;
                            view! {
                                <li>
                                    <div>
                                        <strong>{n.notice.label.clone()}</strong>
                                        <span class="muted small">
                                            {format!(
                                                " {} \u{b7} {}",
                                                conflict_reason_text(reason),
                                                browser::local_time(n.notice.at),
                                            )}
                                        </span>
                                    </div>
                                    <div class="actions">
                                        <button class="secondary" on:click=move |_| act(Change::Restore(id))>
                                            {restore_label(reason)}
                                        </button>
                                        <button class="secondary" on:click=move |_| act(Change::Dismiss(id))>
                                            "Dismiss"
                                        </button>
                                    </div>
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ul>
        </Show>
    }
    .into_any()
}

/// The server's sessions key: its fingerprint, pinned in this browser the
/// first time, and a warning (with "Trust the new key") when it changed.
#[component]
fn SessionsKey() -> impl IntoView {
    use opnterm_web_core::account::{check_sessions_key, trust_sessions_key};
    use opnterm_web_core::sync::pin::SessionsKeyView;
    let ctx = expect_context::<Ctx>();
    let state = RwSignal::new(None::<Result<Option<SessionsKeyView>, String>>);
    let load = move || {
        let Some(shared) = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared())) else {
            return;
        };
        leptos::task::spawn_local(async move {
            let r = check_sessions_key(&crate::app::client(), &shared).await;
            state.set(Some(r));
        });
    };
    load();
    let trust = move |key: [u8; 32]| {
        let fp = opnterm_web_core::sync::pin::fingerprint(&key);
        if !browser::confirm(&format!(
            "Trust the new sessions key?\n\nThe server now shows {fp}. Only trust it if your \
             admin confirms they changed the key. Hosts set to server sessions are handed to \
             whoever holds this key."
        )) {
            return;
        }
        let Some(user) = ctx.account.with_value(|a| a.as_ref().map(|a| a.user().id)) else {
            return;
        };
        leptos::task::spawn_local(async move {
            trust_sessions_key(user, &key).await;
            load();
        });
    };
    move || match state.get() {
        None | Some(Ok(None)) => ().into_any(),
        Some(Err(e)) => view! {
            <h3>"Server sessions"</h3>
            <p class="err small">{e}</p>
        }
        .into_any(),
        Some(Ok(Some(v))) => {
            let changed = v.trust;
            view! {
                <h3>{v.label}</h3>
                {v.fingerprint.map(|fp| view! { <p class="mono small">{fp}</p> })}
                <p class=if changed.is_some() { "err small" } else { "muted small" }>{v.note}</p>
                {changed.map(|key| view! {
                    <button class="secondary" on:click=move |_| trust(key)>
                        "Trust the new key\u{2026}"
                    </button>
                })}
            }
            .into_any()
        }
    }
}
