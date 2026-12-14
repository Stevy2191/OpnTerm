// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing the vault, in the apps' dialogs: the host editor (General,
//! Terminal, Forwarding, Advanced), folder and workspace settings (with the
//! conflict notices sync leaves), the saved credentials and their editor,
//! the snippet editor, and Rename….
//!
//! Each editor reads what it edits once, when it opens, and saves through
//! `Ctx::change`, which shows the change at once and syncs it (as the apps
//! do: merged with other devices' changes, field by field). Secrets are
//! never put back into a form: a password or key field starts empty, and
//! left empty it keeps what is saved.

use crate::app::{Ctx, Sel};
use crate::modal::{Ask, Dialog, Parts, Renaming, ask_then, modal, segments};
use crate::text::{
    conflict_reason_text, delete_credential_text, delete_folder_text, delete_text, restore_label,
};
use leptos::html;
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::algorithms::{AlgKind, AlgorithmPolicy, SshAlgorithm};
use opnterm_web_core::core::credentials::{CredentialDraft, SignInKind, private_key_label};
use opnterm_web_core::core::forms::HostForm;
use opnterm_web_core::core::forms::{inheritable_text, parse_font_size, parse_scrollback};
use opnterm_web_core::core::ids::{CredentialId, FolderId, HostId, SnippetId, WorkspaceId};
use opnterm_web_core::core::model::{
    Credential, CredentialChoice, DeviceProfile, Folder, HostSettings, Inheritable, Protocol,
    ServerSessions, Snippet, SortMode,
};
use opnterm_web_core::core::order::OrderKey;
use opnterm_web_core::edit::Change;
use opnterm_web_core::editing::{
    Inherited, Layer, algorithms_problem, check_jump, credential_choices, credential_rows,
    folder_contents, folder_paths, inherited, jump_targets, next_order_key, next_snippet_key,
};
use opnterm_web_core::look;
use std::rc::Rc;
use uuid::Uuid;
use wasm_bindgen::JsCast;

/// What the native editor calls a host's own login.
const OWN_CREDENTIAL_NAME: &str = "Just this host";

fn parse_id(s: &str) -> Option<Uuid> {
    Uuid::parse_str(s).ok()
}

/// The dialog for `d`.
pub(crate) fn dialog_view(d: Dialog) -> AnyView {
    match d {
        Dialog::Host { id, folder } => view! { <HostEditor id=id folder=folder /> }.into_any(),
        Dialog::Folder { id, parent } => view! { <FolderEditor id=id parent=parent /> }.into_any(),
        Dialog::Settings => view! { <crate::settings::SettingsDialog /> }.into_any(),
        Dialog::Credentials => view! { <Credentials /> }.into_any(),
        Dialog::Credential(id) => view! { <CredentialEditor id=id /> }.into_any(),
        Dialog::Snippet(id) => view! { <SnippetEditor id=id /> }.into_any(),
        Dialog::Destination(id) => {
            view! { <crate::destinations::DestinationEditor id=id /> }.into_any()
        }
        Dialog::Rename(r) => view! { <Rename what=r /> }.into_any(),
        Dialog::Duplicate(of) => view! { <HostEditor id=None folder=None copy=of /> }.into_any(),
        Dialog::SaveQuick(of) => view! { <HostEditor id=None folder=None quick=of /> }.into_any(),
        Dialog::ImportSsh(folder) => {
            view! { <crate::importing::SshConfigDialog folder=folder /> }.into_any()
        }
        Dialog::Import(folder) => {
            view! { <crate::importing::ImportDialog folder=folder /> }.into_any()
        }
        Dialog::Export => view! { <crate::importing::ExportDialog /> }.into_any(),
        Dialog::Palette => view! { <crate::palette::PaletteDialog /> }.into_any(),
        Dialog::AddDevice => view! { <crate::discovery::AddDeviceDialog /> }.into_any(),
        Dialog::Switch => view! { <crate::topology::SwitchDialog /> }.into_any(),
        Dialog::Backup => view! { <crate::backups::BackupDialog /> }.into_any(),
        Dialog::Restore => view! { <crate::backups::RestoreDialog /> }.into_any(),
    }
}

/// A dialog that only says something (the item was deleted meanwhile).
pub(crate) fn notice(me: Dialog, title: &'static str, text: &'static str) -> AnyView {
    let ctx = expect_context::<Ctx>();
    let close: Rc<dyn Fn()> = Rc::new(move || ctx.close(me));
    modal(Parts {
        title: Signal::derive(move || title.to_string()),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 420,
        class: "notice",
        body: view! { <p class="muted">{text}</p> }.into_any(),
        error: None,
        left: None,
        save: None,
        on_save: close.clone(),
        on_close: close,
        fixed: false,
    })
    .into_any()
}

fn gone(me: Dialog, what: &'static str) -> AnyView {
    let text = match what {
        "host" => "This host was deleted.",
        "folder" => "This folder was deleted.",
        "workspace" => "This workspace was deleted.",
        "credential" => "This credential was deleted.",
        _ => "This snippet was deleted.",
    };
    notice(me, "Not found", text)
}

pub(crate) fn locked(me: Dialog) -> AnyView {
    notice(me, "Locked", "The vault is locked.")
}

/// "Home › Network": the workspace and the folder path.
fn place(ctx: Ctx, folder: Option<FolderId>) -> String {
    let ws = ctx.with_ws(|w| w.name().to_string()).unwrap_or_default();
    match folder.and_then(|f| {
        ctx.with_ws(|w| {
            folder_paths(w, None)
                .into_iter()
                .find(|(id, _)| *id == f)
                .map(|(_, p)| p)
        })
        .flatten()
    }) {
        Some(p) => format!("{ws} \u{203a} {}", p.replace(" / ", " \u{203a} ")),
        None => ws,
    }
}

/// The settings every layer edits: login, "Connect through", tmux.
#[derive(Clone, Copy)]
struct Settings {
    /// "inherit", "saved" or "own".
    cred: RwSignal<String>,
    saved: RwSignal<String>,
    own_user: RwSignal<String>,
    /// "password" or "ask".
    own_kind: RwSignal<String>,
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
    /// "inherit", "modern", "legacy" or "custom" (each one chosen).
    algorithms: RwSignal<String>,
    /// The custom set (used when `algorithms` is "custom").
    alg_set: RwSignal<AlgorithmPolicy>,
    /// Lines, or empty to inherit.
    scrollback: RwSignal<String>,
    /// Points, or empty to inherit.
    font_size: RwSignal<String>,
    /// "inherit", "on" or "off".
    log: RwSignal<String>,
    /// "inherit", "on" or "off".
    sudo: RwSignal<String>,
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

fn kind_value(k: SignInKind) -> &'static str {
    match k {
        SignInKind::Password => "password",
        SignInKind::Key => "key",
        SignInKind::AskEveryTime => "ask",
        SignInKind::Agent => "agent",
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
        let (device, device_kept) = match &s.device_profile {
            Inheritable::Inherit => ("inherit".to_string(), None),
            Inheritable::Value(DeviceProfile::Auto) => ("auto".to_string(), None),
            Inheritable::Value(DeviceProfile::Named(k)) => (
                format!("p:{k}"),
                look::profile_name(k).is_none().then(|| k.clone()),
            ),
        };
        let own_kind = if own_kind == SignInKind::AskEveryTime {
            "ask"
        } else {
            "password"
        };
        Settings {
            cred: RwSignal::new(cred.into()),
            saved: RwSignal::new(saved),
            own_user: RwSignal::new(own_user),
            own_kind: RwSignal::new(own_kind.into()),
            own_pw: NodeRef::new(),
            own_has_pw,
            jump: RwSignal::new(jump),
            tmux: RwSignal::new(tri_value(&s.tmux).into()),
            device: RwSignal::new(device),
            device_kept: StoredValue::new(device_kept),
            server: RwSignal::new(server_value(&s.server_sessions).into()),
            metrics: RwSignal::new(tri_value(&s.metrics).into()),
            algorithms: RwSignal::new(algorithms_value(&s.algorithms).into()),
            alg_set: RwSignal::new(match &s.algorithms {
                Inheritable::Value(p) => p.clone(),
                Inheritable::Inherit => AlgorithmPolicy::modern(),
            }),
            scrollback: RwSignal::new(inheritable_text(&s.scrollback)),
            font_size: RwSignal::new(inheritable_text(&s.font_size)),
            log: RwSignal::new(tri_value(&s.log_session).into()),
            sudo: RwSignal::new(tri_value(&s.sudo_autofill).into()),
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
        out.log_session = tri_of(&self.log.get_untracked());
        out.sudo_autofill = tri_of(&self.sudo.get_untracked());
        Ok(out)
    }

    /// Empties the password field. Called once a save is done, when the
    /// editor may be gone: then there is nothing to empty.
    fn clear_secrets(&self) {
        if let Some(i) = self.own_pw.try_get_untracked().flatten() {
            i.set_value("");
        }
    }
}

/// A `<select>` bound to `value`, with its caption.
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

/// Which layer a settings form edits.
#[derive(Clone, Copy)]
enum Kind {
    /// A host: it can have a login of its own; `folder` is where it is.
    Host {
        me: Option<HostId>,
        folder: Signal<Option<FolderId>>,
    },
    /// A folder inside `parent`.
    Folder {
        parent: Signal<Option<FolderId>>,
    },
    Workspace,
}

impl Kind {
    fn is_host(self) -> bool {
        matches!(self, Kind::Host { .. })
    }

    /// What "Inherit" is called here.
    fn inherit_word(self) -> &'static str {
        if matches!(self, Kind::Workspace) {
            "App default"
        } else {
            "Inherit"
        }
    }

    /// The folder whose settings this one inherits (for "Edit folder").
    fn above(self) -> Option<FolderId> {
        match self {
            Kind::Host { folder, .. } => folder.get(),
            Kind::Folder { parent } => parent.get(),
            Kind::Workspace => None,
        }
    }
}

/// What a layer inherits, following the vault (a credential or folder
/// edited over the editor shows at once).
fn inheritance(ctx: Ctx, layer: Signal<Layer>) -> Memo<Option<Inherited>> {
    Memo::new(move |_| {
        let at = layer.get();
        ctx.with_ws_tracked(|w| inherited(w, at))
    })
}

/// "Inherit: Off (App default)", "On", "Off".
fn tri_options(
    inh: Memo<Option<Inherited>>,
    kind: Kind,
    pick: fn(&Inherited) -> String,
) -> impl Fn() -> Vec<(String, String)> + Send + Sync + Copy + 'static {
    move || {
        let i = inh.get().map(|i| pick(&i)).unwrap_or_default();
        vec![
            (
                "inherit".to_string(),
                format!("{}: {i}", kind.inherit_word()),
            ),
            ("on".to_string(), "On".to_string()),
            ("off".to_string(), "Off".to_string()),
        ]
    }
}

/// Credential (Inherit, Saved credential, Just this host) with the
/// inherited credential's card, and the device type: the General tab's
/// settings.
fn credential_fields(
    ctx: Ctx,
    s: Settings,
    inh: Memo<Option<Inherited>>,
    kind: Kind,
) -> impl IntoView {
    let own = kind.is_host();
    let modes = move || {
        let mut v = vec![
            (
                "inherit".to_string(),
                match kind {
                    Kind::Host { .. } => "Inherit from folder".to_string(),
                    _ => kind.inherit_word().to_string(),
                },
            ),
            ("saved".to_string(), "Saved credential".to_string()),
        ];
        if own {
            v.push(("own".to_string(), OWN_CREDENTIAL_NAME.to_string()));
        }
        v
    };
    // Follows the vault: a credential made meanwhile shows at once.
    let creds = move || ctx.with_ws_tracked(credential_choices).unwrap_or_default();
    let saved_options = move || {
        let mut v = vec![(String::new(), "Choose a credential".to_string())];
        v.extend(creds().into_iter().map(|(id, t)| (id.0.to_string(), t)));
        v
    };
    // "Admin · From folder “Lab” · user root · Password in vault": the
    // name, then where it comes from.
    let card = move || {
        let text = inh.get().map(|i| i.credential).unwrap_or_default();
        match text.split_once(" \u{b7} ") {
            Some((name, rest)) => (name.to_string(), rest.to_string()),
            None => (text, String::new()),
        }
    };
    let kept = s.device_kept.get_value();
    let device_options = move || {
        let i = inh.get().map(|i| i.device).unwrap_or_default();
        let mut v = vec![
            (
                "inherit".to_string(),
                format!("{}: {i}", kind.inherit_word()),
            ),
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
    view! {
        <div class="field-group">
            {segments("Credential", s.cred, modes, &[], None, None)}
            <Show when=move || s.cred.get() == "inherit">
                <div class="inherit-card">
                    <div class="card-text">
                        <span class="card-title">{move || card().0}</span>
                        <span class="caption">{move || card().1}</span>
                    </div>
                    {move || kind.above().map(|f| view! {
                        <button
                            type="button"
                            class="ghost"
                            on:click=move |_| ctx.open(Dialog::Folder { id: Some(f), parent: None })
                        >
                            "Edit folder"
                        </button>
                    })}
                </div>
            </Show>
            <Show when=move || s.cred.get() == "saved">
                <div class="with-button">
                    {choice("Saved credential", s.saved, saved_options)}
                    <button type="button" class="secondary" on:click=move |_| ctx.open(Dialog::Credentials)>
                        "Credentials\u{2026}"
                    </button>
                </div>
                <NewCredentialInline chosen=s.saved />
            </Show>
            <Show when=move || s.cred.get() == "own">
                {segments(
                    "Signs in with",
                    s.own_kind,
                    || vec![
                        ("password".to_string(), "Password".to_string()),
                        ("ask".to_string(), "Ask every time".to_string()),
                    ],
                    &[],
                    None,
                    None,
                )}
                <div class="row2">
                    <label>
                        "Username"
                        <input
                            type="text"
                            autocomplete="off"
                            spellcheck="false"
                            prop:value=move || s.own_user.get()
                            on:input=move |ev| s.own_user.set(event_target_value(&ev))
                        />
                    </label>
                    <Show when=move || s.own_kind.get() == "password">
                        <label>
                            "Password"
                            <input
                                type="password"
                                autocomplete="new-password"
                                node_ref=s.own_pw
                                placeholder=if s.own_has_pw { "Leave empty to keep the saved password" } else { "" }
                            />
                        </label>
                    </Show>
                </div>
            </Show>
        </div>
        {choice("Device type (highlighting)", s.device, device_options)}
    }
}

/// The Terminal tab: scrollback, font size, session logging, tmux and
/// filling the sudo password, as in the app.
fn terminal_fields(s: Settings, inh: Memo<Option<Inherited>>, kind: Kind) -> impl IntoView {
    let word = kind.inherit_word();
    let hint = move |pick: fn(&Inherited) -> String| {
        move || {
            format!(
                "{word}: {}",
                inh.get().map(|i| pick(&i)).unwrap_or_default()
            )
        }
    };
    view! {
        <div class="row2">
            <label>
                "Scrollback (lines)"
                <input
                    type="text"
                    inputmode="numeric"
                    class="mono-input"
                    autocomplete="off"
                    placeholder=hint(|i| i.scrollback.clone())
                    prop:value=move || s.scrollback.get()
                    on:input=move |ev| s.scrollback.set(event_target_value(&ev))
                />
            </label>
            <label>
                "Font size (pt)"
                <input
                    type="text"
                    inputmode="decimal"
                    class="mono-input"
                    autocomplete="off"
                    placeholder=hint(|i| i.font_size.clone())
                    prop:value=move || s.font_size.get()
                    on:input=move |ev| s.font_size.set(event_target_value(&ev))
                />
            </label>
        </div>
        <p class="caption">"Empty fields inherit."</p>
        {segments("Session logging", s.log, tri_options(inh, kind, |i| i.log_session.clone()), &[], None, None)}
        {segments("Start in tmux (SSH)", s.tmux, tri_options(inh, kind, |i| i.tmux.clone()), &[], None, None)}
        <p class="caption">
            "Each tab attaches to its own tmux session, or makes one, so programs keep running \
             after a disconnect and Reconnect brings you back. Without tmux on the server you get \
             the normal shell. GNU screen is not \
             supported."
        </p>
        {segments("Fill the sudo password", s.sudo, tri_options(inh, kind, |i| i.sudo_autofill.clone()), &[], None, None)}
        <p class="caption">
            "The apps use all of these. This page\u{2019}s terminal takes its font, size, \
             scrollback and cursor from Settings, Appearance (kept in this browser), and does \
             not write logs or fill sudo passwords: a web page can\u{2019}t save a log file as \
             you type, and sudo filling reads the screen in the app."
        </p>
    }
}

/// The Advanced tab: metrics, server sessions, Connect through and the SSH
/// algorithms, with the questions before handing the server more.
fn advanced_fields(
    ctx: Ctx,
    s: Settings,
    inh: Memo<Option<Inherited>>,
    kind: Kind,
) -> impl IntoView {
    let own = kind.is_host();
    let me = match kind {
        Kind::Host { me, .. } => me,
        _ => None,
    };
    let word = kind.inherit_word();
    let targets = ctx.with_ws(|w| jump_targets(w, me)).unwrap_or_default();
    let jump_options = move || {
        let i = inh.get().map(|i| i.jump).unwrap_or_default();
        let mut v = vec![
            ("inherit".to_string(), format!("{word}: {i}")),
            ("direct".to_string(), "Direct connection".to_string()),
        ];
        v.extend(targets.iter().map(|(id, t)| (id.0.to_string(), t.clone())));
        v
    };
    let server_options = move || {
        let i = inh.get().map(|i| i.server_sessions).unwrap_or_default();
        vec![
            ("inherit".to_string(), format!("{word}: {i}")),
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
    // The effective choice for a value (Inherit: what it inherits).
    let effective = move |v: &str| match server_of(v) {
        Inheritable::Value(x) => x,
        Inheritable::Inherit => inh
            .get_untracked()
            .map(|i| i.server_sessions_value)
            .unwrap_or(ServerSessions::Off),
    };
    let server_note = move || effective(&s.server.get()).explanation().to_string();
    // Whether metrics end up on (Inherit: what it inherits).
    let metrics_on = move |v: &str| match tri_of(v) {
        Inheritable::Value(on) => on,
        Inheritable::Inherit => inh.get_untracked().is_some_and(|i| i.metrics_value),
    };
    // An admin turned monitoring off on this server (#83).
    let monitoring_off = move || matches!(ctx.server.get(), crate::text::ServerState::Ready(i) if i.monitoring == Some(false));
    let metrics_note = move || {
        let on = metrics_on(&s.metrics.get());
        let kept = effective(&s.server.get()) == ServerSessions::Stored;
        if on && monitoring_off() {
            return "Monitoring is off on this server, so it does not check hosts. Ask the \
                    server's admin to turn it on (Settings, Features)."
                .to_string();
        }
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
    // Metrics need the credential kept on the server: offered in the same
    // step, with the usual question.
    let pick_metrics = Callback::new(move |next: String| {
        s.metrics.set(next.clone());
        if !metrics_on(&next) || effective(&s.server.get_untracked()) == ServerSessions::Stored {
            return;
        }
        match ServerSessions::Stored.confirmation(!own) {
            Some((title, body, action)) => ask_then(
                Ask::new(
                    "Collect metrics needs the credential kept on the server",
                    &format!("{title}\n\n{body}"),
                    action,
                    false,
                ),
                move || s.server.set("stored".into()),
            ),
            None => s.server.set("stored".into()),
        }
    });
    let algorithm_options = move || {
        let i = inh.get().map(|i| i.algorithms).unwrap_or_default();
        let mut v = vec![
            ("inherit".to_string(), format!("{word}: {i}")),
            ("modern".to_string(), "Modern only".to_string()),
            (
                "legacy".to_string(),
                "Also older ones (less secure)".to_string(),
            ),
        ];
        v.push(("custom".to_string(), "Choose each one".to_string()));
        v
    };
    // Choosing each one starts from what was chosen before.
    Effect::new(move |prev: Option<String>| {
        let now = s.algorithms.get();
        if now == "custom" && prev.as_ref().is_some_and(|p| p != "custom") {
            let start = match prev.as_deref() {
                Some("legacy") => AlgorithmPolicy::with_legacy(),
                Some("inherit") => inh
                    .get_untracked()
                    .map_or_else(AlgorithmPolicy::modern, |i| i.algorithms_value),
                _ => AlgorithmPolicy::modern(),
            };
            s.alg_set.set(start);
        }
        now
    });
    view! {
        <div class="field-group">
            {segments(
                "Collect metrics (Dashboard)",
                s.metrics,
                tri_options(inh, kind, |i| i.metrics.clone()),
                &[],
                None,
                Some(pick_metrics),
            )}
            <p class="caption">{metrics_note}</p>
        </div>
        <div class="field-group">
            <label>
                "Run sessions on the server"
                <select
                    prop:value=move || s.server.get()
                    on:change=move |ev| {
                        let next = event_target_value(&ev);
                        let prev = s.server.get_untracked();
                        let (before, after) = (effective(&prev), effective(&next));
                        let question = after
                            .hands_over_more(before)
                            .then(|| after.confirmation(!own))
                            .flatten();
                        match question {
                            None => s.server.set(next),
                            Some((title, body, action)) => {
                                // Back as it was until the answer is yes.
                                s.server.set(prev);
                                ask_then(
                                    Ask::new(&title, &body, action, false),
                                    move || s.server.set(next),
                                );
                            }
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
            <p class="caption">{server_note}</p>
        </div>
        {choice("Connect through", s.jump, jump_options)}
        <div class="field-group">
            {choice("SSH algorithms", s.algorithms, algorithm_options)}
            <Show when=move || s.algorithms.get() == "legacy">
                <p class="caption">
                    "Older algorithms (such as ssh-rsa with SHA-1, CBC ciphers and HMAC-SHA1) \
                     let old switches and routers connect, but are weaker. Allow them only for \
                     hosts that need them."
                </p>
            </Show>
            <Show when=move || s.algorithms.get() == "custom">
                {algorithm_set(s.alg_set)}
            </Show>
        </div>
    }
}

/// The custom algorithm set: Allow legacy algorithms, then each kind's
/// algorithms, as in the app.
fn algorithm_set(set: RwSignal<AlgorithmPolicy>) -> impl IntoView {
    let legacy = move || set.with(|p| p.legacy_enabled);
    let group = move |kind: AlgKind| {
        let rows = SshAlgorithm::ALL
            .into_iter()
            .filter(|a| a.kind() == kind)
            .map(|a| {
                let off = move || a.is_legacy() && !legacy();
                view! {
                    <label class="check" class:muted=off>
                        <input
                            type="checkbox"
                            id=format!("alg-{}", a.name())
                            prop:disabled=off
                            prop:checked=move || set.with(|p| p.enabled.contains(&a)) && !off()
                            on:change=move |ev| {
                                let on = event_target_checked(&ev);
                                set.update(|p| {
                                    if on {
                                        p.enabled.insert(a);
                                    } else {
                                        p.enabled.remove(&a);
                                    }
                                });
                            }
                        />
                        <span class="mono">{a.name().trim_end_matches("@openssh.com")}</span>
                        {a.is_legacy().then(|| view! { <span class="pill warn">"legacy"</span> })}
                    </label>
                }
            })
            .collect_view();
        view! {
            <fieldset class="alg-group">
                <legend>{algorithm_kind_title(kind)}</legend>
                {rows}
            </fieldset>
        }
    };
    view! {
        <div class="alg-set">
            <label class="check">
                <input
                    type="checkbox"
                    id="alg-legacy"
                    prop:checked=legacy
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        set.update(|p| {
                            p.legacy_enabled = on;
                            if on {
                                // Turning legacy on turns the legacy set on.
                                p.enabled
                                    .extend(SshAlgorithm::ALL.into_iter().filter(|a| a.is_legacy()));
                            }
                        });
                    }
                />
                "Allow legacy algorithms"
            </label>
            <p class="caption">
                "For old switches and routers that can\u{2019}t speak modern SSH. Less secure, \
                 so only turn it on for hosts that need it."
            </p>
            <div class="alg-groups">
                {group(AlgKind::Kex)}
                {group(AlgKind::HostKey)}
                {group(AlgKind::Cipher)}
                {group(AlgKind::Mac)}
            </div>
        </div>
    }
}

/// "Key exchange", "Host key", "Ciphers" or "MACs" (the app's titles).
fn algorithm_kind_title(k: AlgKind) -> &'static str {
    match k {
        AlgKind::Kex => "Key exchange",
        AlgKind::HostKey => "Host key",
        AlgKind::Cipher => "Ciphers",
        AlgKind::Mac => "MACs",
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
    let ws = ctx.with_ws(|w| w.name().to_string()).unwrap_or_default();
    let mut v = vec![(String::new(), ws.clone())];
    v.extend(
        ctx.with_ws(|w| folder_paths(w, except))
            .unwrap_or_default()
            .into_iter()
            .map(|(id, p)| {
                (
                    id.0.to_string(),
                    format!("{ws} \u{203a} {}", p.replace(" / ", " \u{203a} ")),
                )
            }),
    );
    v
}

fn errors_text<E: Copy>(errs: &[E], message: impl Fn(E) -> &'static str) -> String {
    errs.iter()
        .map(|e| message(*e))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The footer's Delete… (on the left, as the apps' secondary action).
fn delete_button(f: impl Fn() + 'static) -> AnyView {
    view! { <button type="button" class="ghost danger-text" on:click=move |_| f()>"Delete\u{2026}"</button> }
        .into_any()
}

/// The tab panel `i` of a dialog's body, shown while its tab is.
fn panel(i: usize, shown: RwSignal<usize>, body: impl IntoView + 'static) -> impl IntoView {
    view! { <div class="tab-panel" role="tabpanel" class:hidden=move || shown.get() != i>{body}</div> }
}

#[component]
fn HostEditor(
    id: Option<HostId>,
    folder: Option<FolderId>,
    /// Duplicate…: a new host copying this one.
    #[prop(optional)]
    copy: Option<HostId>,
    /// Save as host…: a quick-connect host, saved under its own id.
    #[prop(optional)]
    quick: Option<HostId>,
) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = match (copy, quick) {
        (Some(of), _) => Dialog::Duplicate(of),
        (None, Some(q)) => Dialog::SaveQuick(q),
        (None, None) => Dialog::Host { id, folder },
    };
    let quick_host = quick.and_then(|q| {
        ctx.quick
            .with_untracked(|m| m.get(&q).map(opnterm_web_core::core::quick::saved_form))
    });
    if quick.is_some() && quick_host.is_none() {
        return gone(me, "host");
    }
    let Some((ws, base, copied)) = ctx.with_ws(|w| {
        (
            w.id(),
            id.and_then(|i| w.host(i).cloned()),
            copy.and_then(|c| opnterm_web_core::import::duplicate(w, c)),
        )
    }) else {
        return locked(me);
    };
    if (id.is_some() && base.is_none()) || (copy.is_some() && copied.is_none()) {
        return gone(me, "host");
    }
    let form = match (&base, copied, &quick_host) {
        (_, Some(f), _) => f,
        (Some(b), None, _) => HostForm::from_host(b),
        (None, None, Some(q)) => HostForm::from_host(q),
        (None, None, None) => HostForm::new_in(folder),
    };
    let host_id = base
        .as_ref()
        .or(quick_host.as_ref())
        .map_or_else(HostId::new, |b| b.id);
    let name = RwSignal::new(form.name.clone());
    let address = RwSignal::new(form.address.clone());
    let port = RwSignal::new(form.port.clone());
    let port_touched = RwSignal::new(form.port_touched);
    let protocol = RwSignal::new(protocol_value(form.protocol).to_string());
    let in_folder = RwSignal::new(form.folder.map(|f| f.0.to_string()).unwrap_or_default());
    let settings = Settings::new(&form.settings);
    let about = crate::about::AboutForm::new(&form.settings.about);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    // Opened from an error's fix: on its tab, once.
    let tab = RwSignal::new(ctx.editor_tab.get_value());
    ctx.editor_tab.set_value(0);
    let folder_now = Signal::derive(move || parse_id(&in_folder.get()).map(FolderId));
    let layer = Signal::derive(move || Layer::Host {
        id: host_id,
        folder: folder_now.get(),
    });
    let inh = inheritance(ctx, layer);
    let kind = Kind::Host {
        me: base.as_ref().map(|b| b.id),
        folder: folder_now,
    };
    // The apps' protocols; the ones not in this release are shown, not
    // offered (a host made in the apps with one keeps it).
    let mine = protocol_value(form.protocol);
    let protocols = move || {
        [
            ("ssh", "SSH"),
            ("telnet", "Telnet"),
            ("rdp", "RDP"),
            ("vnc", "VNC"),
            ("serial", "Serial"),
        ]
        .into_iter()
        .map(|(v, l)| (v.to_string(), l.to_string()))
        .collect::<Vec<_>>()
    };
    let unavailable: &'static [&'static str] = match mine {
        "rdp" => &["vnc", "serial"],
        "vnc" => &["rdp", "serial"],
        "serial" => &["rdp", "vnc"],
        _ => &["rdp", "vnc", "serial"],
    };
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
    // The same machine already in another workspace (#89): shown once on
    // Save, which then needs "Add anyway".
    let dup = RwSignal::new(None::<Vec<opnterm_web_core::core::same_machine::Elsewhere>>);
    let dup_ok = RwSignal::new(false);
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let mut s = match settings.build(&base_settings, ws) {
            Ok(s) => s,
            Err(e) => return error.set(Some(e)),
        };
        s.about = about.build();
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
        if save_base.is_none() && !dup_ok.get_untracked() {
            let found = ctx
                .with_vault(|v| opnterm_web_core::view::same_machine_elsewhere(v, ws, &host))
                .unwrap_or_default();
            if !found.is_empty() {
                tab.set(0);
                return dup.set(Some(found));
            }
        }
        saving.set(true);
        ctx.change(Change::Host(Box::new(host)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    settings.clear_secrets();
                    about.clear_secrets();
                    // The server learns metrics off and the ignored mounts of
                    // a host it keeps (#127), best effort.
                    let scope = ctx
                        .with_ws(|w| {
                            w.host(host_id)
                                .and_then(|h| opnterm_web_core::connect::server_scope(w, h))
                        })
                        .flatten();
                    if let (Some(scope), Some(net)) = (scope, crate::server_page::net(ctx)) {
                        leptos::task::spawn_local(async move {
                            let _ =
                                opnterm_web_core::server::push_scope(&net, host_id.0, &scope).await;
                        });
                    }
                    ctx.selected.set(Some(Sel::Host(host_id)));
                    ctx.close(me);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
            }
        });
    };
    let save: Rc<dyn Fn()> = Rc::new(save);
    let add_anyway = StoredValue::new_local(save.clone());
    let dup_note = move || {
        dup.get().map(|found| {
            let text = opnterm_web_core::core::same_machine::elsewhere_text(&found);
            let first = found[0].clone();
            view! {
                <div class="dup-note" role="alert">
                    <p>{text}</p>
                    <span class="actions">
                        <button
                            type="button"
                            class="secondary"
                            on:click=move |_| {
                                ctx.close(me);
                                ctx.workspace.set(Some(first.workspace));
                                ctx.selected.set(Some(Sel::Host(first.host)));
                                ctx.side_open.set(true);
                            }
                        >
                            "Open it"
                        </button>
                        <button
                            type="button"
                            class="secondary"
                            on:click=move |_| {
                                dup_ok.set(true);
                                dup.set(None);
                                add_anyway.with_value(|f| f());
                            }
                        >
                            "Add anyway"
                        </button>
                    </span>
                </div>
            }
        })
    };
    let left = base.as_ref().map(|b| {
        let n = b.name.clone();
        delete_button(move || {
            ask_then(
                Ask::new("Delete host?", &delete_text("host", &n), "Delete", true),
                move || {
                    ctx.change(Change::Delete(ws, host_id.0), move |r| match r {
                        Ok(()) => ctx.close(me),
                        Err(e) => {
                            let _ = error.try_set(Some(format!("Not deleted: {e}.")));
                        }
                    })
                },
            )
        })
    });
    let existing = base.is_some();
    let title = base.as_ref().map_or_else(
        || crate::look::word_now("new_host").to_string(),
        |b| b.name.clone(),
    );
    let subtitle = Signal::derive(move || {
        let at = place(ctx, folder_now.get());
        if existing {
            let p = protocol_of(&protocol.get());
            format!("{} \u{b7} {at}", opnterm_web_core::view::protocol_label(p))
        } else {
            format!("in {at}")
        }
    });
    let forwards = form.settings.forwards.len();
    // For the About fields (#103).
    let proto = Signal::derive(move || protocol_of(&protocol.get()));
    let has = Signal::derive(move || opnterm_web_core::core::about::HostHas {
        protocol: proto.get(),
        tmux: match settings.tmux.get().as_str() {
            "on" => true,
            "off" => false,
            _ => inh.get().is_some_and(|i| i.tmux_value),
        },
        forwards: forwards > 0,
    });
    let has_first = Signal::derive(move || match settings.jump.get().as_str() {
        "direct" => false,
        "inherit" => inh.get().is_some_and(|i| i.jump_value.is_some()),
        _ => true,
    });
    let server_on = Signal::derive(move || match server_of(&settings.server.get()) {
        Inheritable::Value(v) => v != ServerSessions::Off,
        Inheritable::Inherit => inh
            .get()
            .is_some_and(|i| i.server_sessions_value != ServerSessions::Off),
    });
    let general = view! {
        {segments(
            "Protocol",
            protocol,
            protocols,
            unavailable,
            Some("Coming in a later release"),
            None,
        )}
        <p class="caption">"RDP, VNC and Serial: coming in a later release"</p>
        <div class="row2">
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
            {choice("Folder", in_folder, move || folder_options(ctx, None))}
        </div>
        <NewFolderInline chosen=in_folder />
        <div class="row2 wide-first">
            <label>
                "Address"
                <input
                    type="text"
                    class="mono-input"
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
        {credential_fields(ctx, settings, inh, kind)}
        {crate::about::sudo_field(about, proto)}
    };
    let forwarding = view! {
        <p class="caption">
            "Port forwards start in the apps when a terminal tab to this host connects. A web page \
             can\u{2019}t listen on a port, so here a tunnel on the OpnTerm server stands in for \
             one."
        </p>
        <p class="muted">
            {match forwards {
                0 => "This host has no port forwards for the apps.".to_string(),
                1 => "This host has 1 port forward for the apps; saving here keeps it.".to_string(),
                n => format!("This host has {n} port forwards for the apps; saving here keeps them."),
            }}
        </p>
        {match base.as_ref().map(|b| (b.id, b.protocol)) {
            Some((id, Protocol::Ssh)) => view! { <crate::kept::HostTunnels host=id /> }.into_any(),
            Some(_) => view! {
                <p class="caption">"Tunnels go through SSH hosts only."</p>
            }
            .into_any(),
            None => view! {
                <p class="caption">"Save the host first; then tunnels on the server can be added here."</p>
            }
            .into_any(),
        }}
    };
    let about_tab = crate::about::about_tab(ctx, about, host_id, proto, has);
    let route = crate::about::route_fields(ctx, about, host_id, has_first, server_on);
    let body = view! {
        {dup_note}
        {panel(0, tab, general)}
        {panel(1, tab, about_tab)}
        {panel(2, tab, terminal_fields(settings, inh, kind))}
        {panel(3, tab, forwarding)}
        {panel(4, tab, view! { {advanced_fields(ctx, settings, inh, kind)} {route} })}
    };
    modal(Parts {
        title: Signal::derive(move || title.clone()),
        subtitle: Some(subtitle),
        tabs: Some((
            &["General", "About", "Terminal", "Forwarding", "Advanced"],
            tab,
        )),
        actions: None,
        width: 640,
        class: "host-editor",
        body: body.into_any(),
        error: Some(error),
        left,
        save: Some((
            Signal::derive(move || {
                if saving.get() {
                    "Saving\u{2026}".to_string()
                } else if existing {
                    "Save".to_string()
                } else {
                    "Save host".to_string()
                }
            }),
            saving.into(),
        )),
        on_save: save,
        on_close: Rc::new(move || ctx.close(me)),
        fixed: true,
    })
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
            .map_or_else(String::new, |(_, path)| {
                format!("Inside \u{201c}{path}\u{201d}.")
            })
    };
    view! {
        <Show
            when=move || open.get()
            fallback=move || view! {
                <div class="actions">
                    <button type="button" class="ghost small" on:click=move |_| open.set(true)>
                        "+ New folder\u{2026}"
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
                <p class="caption">{inside}</p>
                <Show when=move || error.get().is_some()>
                    <p class="err" role="alert">{move || error.get()}</p>
                </Show>
                <div class="actions">
                    <button type="button" class="primary" disabled=move || saving.get() on:click=move |_| create()>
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
    let kind = RwSignal::new("password".to_string());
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
            sign_in: kind_of(&kind.get_untracked()),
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
                    <p class="caption">"No saved credentials yet."</p>
                </Show>
                <div class="actions">
                    <button type="button" class="ghost small" on:click=move |_| open.set(true)>
                        "+ New credential\u{2026}"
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
                {segments(
                    "Signs in with",
                    kind,
                    || vec![
                        ("password".to_string(), "Password".to_string()),
                        ("ask".to_string(), "Ask every time".to_string()),
                    ],
                    &[],
                    None,
                    None,
                )}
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
                    <Show when=move || kind.get() == "password">
                        <label>
                            "Password"
                            <input type="password" autocomplete="new-password" node_ref=pw on:keydown=enter />
                        </label>
                    </Show>
                </div>
                <p class="caption">"For a private key, add the credential under Credentials."</p>
                <Show when=move || error.get().is_some()>
                    <p class="err" role="alert">{move || error.get()}</p>
                </Show>
                <div class="actions">
                    <button type="button" class="primary" disabled=move || saving.get() on:click=move |_| create()>
                        {move || if saving.get() { "Creating\u{2026}" } else { "Create credential" }}
                    </button>
                    <button type="button" class="secondary" on:click=move |_| close()>"Cancel"</button>
                </div>
            </div>
        </Show>
    }
}

#[component]
fn FolderEditor(id: Option<FolderId>, parent: Option<FolderId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Folder { id, parent };
    let Some((ws, base)) = ctx.with_ws(|w| (w.id(), id.and_then(|i| w.folder(i).cloned()))) else {
        return locked(me);
    };
    if id.is_some() && base.is_none() {
        return gone(me, "folder");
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
    let look = RwSignal::new(defaults.about.look.clone());
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let tab = RwSignal::new(0usize);
    let parent_now = Signal::derive(move || parse_id(&in_parent.get()).map(FolderId));
    let layer = Signal::derive(move || Layer::Folder {
        parent: parent_now.get(),
    });
    let inh = inheritance(ctx, layer);
    let kind = Kind::Folder { parent: parent_now };
    let save_base = base.clone();
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let n = name.get_untracked().trim().to_string();
        if n.is_empty() {
            return error.set(Some("Enter a name.".into()));
        }
        let mut d = match settings.build(&defaults, ws) {
            Ok(d) => d,
            Err(e) => return error.set(Some(e)),
        };
        d.about.look = look.get_untracked();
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
        ctx.change(Change::Folder(Box::new(f)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    // Hosts below inherit this folder's Monitoring settings.
                    push_kept_scopes(ctx, ws, Some(folder_id));
                    ctx.expanded.update(|e| {
                        e.insert(folder_id);
                    });
                    ctx.close(me);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
            }
        });
    };
    let left = base.as_ref().map(|b| {
        let n = b.name.clone();
        delete_button(move || {
            let (folders, hosts) = ctx
                .with_ws(|w| folder_contents(w, folder_id))
                .unwrap_or_default();
            ask_then(
                Ask::new(
                    "Delete folder?",
                    &delete_folder_text(&n, folders, hosts),
                    "Delete",
                    true,
                ),
                move || {
                    ctx.change(Change::DeleteFolder(ws, folder_id), move |r| match r {
                        Ok(()) => ctx.close(me),
                        Err(e) => {
                            let _ = error.try_set(Some(format!("Not deleted: {e}.")));
                        }
                    })
                },
            )
        })
    });
    let existing = base.is_some();
    let title = base
        .as_ref()
        .map_or_else(|| "New folder".to_string(), |b| b.name.clone());
    let subtitle = Signal::derive(move || {
        let at = place(ctx, parent_now.get());
        if existing {
            format!("Folder settings \u{b7} in {at}")
        } else {
            format!("in {at}")
        }
    });
    let general = view! {
        <div class="row2">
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
            {choice("Inside", in_parent, move || folder_options(ctx, Some(folder_id)))}
        </div>
        {segments(
            "Order",
            sort,
            || vec![
                ("custom".to_string(), "Custom".to_string()),
                ("alpha".to_string(), "A\u{2013}Z".to_string()),
            ],
            &[],
            None,
            None,
        )}
        {crate::about::look_picker(look.into(), Callback::new(move |l| look.set(l)))}
        <p class="caption">"Hosts in this folder (and folders inside it) get these unless they set their own."</p>
        {credential_fields(ctx, settings, inh, kind)}
    };
    let body = view! {
        {panel(0, tab, general)}
        {panel(1, tab, terminal_fields(settings, inh, kind))}
        {panel(2, tab, advanced_fields(ctx, settings, inh, kind))}
    };
    modal(Parts {
        title: Signal::derive(move || title.clone()),
        subtitle: Some(subtitle),
        tabs: Some((&["General", "Terminal", "Advanced"], tab)),
        actions: None,
        width: 560,
        class: "folder-editor",
        body: body.into_any(),
        error: Some(error),
        left,
        save: Some((
            Signal::derive(move || {
                if saving.get() {
                    "Saving\u{2026}".to_string()
                } else if existing {
                    "Save".to_string()
                } else {
                    "Create folder".to_string()
                }
            }),
            saving.into(),
        )),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: true,
    })
    .into_any()
}

/// The saved credentials, as the apps' table: a row opens its editor.
#[component]
fn Credentials() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Credentials;
    let rows = move || ctx.with_ws_tracked(credential_rows).unwrap_or_default();
    let ws = move || {
        ctx.with_ws_tracked(|w| w.name().to_string())
            .unwrap_or_default()
    };
    let body = view! {
        <p class="caption">"Each workspace has its own credentials. They never go to another workspace."</p>
        <Show
            when=move || !rows().is_empty()
            fallback=|| view! {
                <p class="muted empty">
                    "No saved credentials. One credential can sign in to many hosts, or to every \
                     host in a folder."
                </p>
            }
        >
            <div class="table-frame">
                <table class="cred-table">
                    <thead>
                        <tr>
                            <th>"Name"</th>
                            <th>"Username"</th>
                            <th>"Signs in with"</th>
                            <th>"Used by"</th>
                        </tr>
                    </thead>
                    <tbody>
                        {move || {
                            rows()
                                .into_iter()
                                .map(|r| {
                                    let id = r.id;
                                    let open = move || ctx.open(Dialog::Credential(Some(id)));
                                    view! {
                                        <tr
                                            class="cred-row"
                                            tabindex="0"
                                            on:click=move |_| open()
                                            on:keydown=move |ev: web_sys::KeyboardEvent| {
                                                if ev.key() == "Enter" {
                                                    ev.prevent_default();
                                                    open();
                                                }
                                            }
                                        >
                                            <td class="strong">{r.name}</td>
                                            <td class="mono">{r.username}</td>
                                            <td class="muted">{r.signs_in}</td>
                                            <td class="muted">{r.used_by}</td>
                                        </tr>
                                    }
                                })
                                .collect_view()
                        }}
                    </tbody>
                </table>
            </div>
        </Show>
        <p class="caption">"Change a credential once and every host and folder using it picks up the change."</p>
    };
    let actions = view! {
        <span class="pill-ws">{ws}</span>
        <span class="spacer"></span>
        <button type="button" class="primary" on:click=move |_| ctx.open(Dialog::Credential(None))>
            "New credential"
        </button>
    };
    let close: Rc<dyn Fn()> = Rc::new(move || ctx.close(me));
    modal(Parts {
        title: Signal::derive(|| "Saved credentials".to_string()),
        subtitle: None,
        tabs: None,
        actions: Some(actions.into_any()),
        width: 760,
        class: "credentials",
        body: body.into_any(),
        error: None,
        left: None,
        save: None,
        on_save: close.clone(),
        on_close: close,
        fixed: false,
    })
}

#[component]
fn CredentialEditor(id: Option<CredentialId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Credential(id);
    let Some((ws, base)) = ctx.with_ws(|w| {
        (
            w.id(),
            id.and_then(|i| w.credentials.iter().find(|c| c.id == i).cloned()),
        )
    }) else {
        return locked(me);
    };
    if id.is_some() && base.is_none() {
        return gone(me, "credential");
    }
    let start = base
        .as_ref()
        .map(CredentialDraft::from_credential)
        .unwrap_or_default();
    let name = RwSignal::new(start.name.clone());
    let username = RwSignal::new(start.username.clone());
    let domain = RwSignal::new(start.domain.clone());
    let kind = RwSignal::new(kind_value(start.sign_in).to_string());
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
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let draft = CredentialDraft {
            name: name.get_untracked(),
            username: username.get_untracked(),
            domain: domain.get_untracked(),
            sign_in: kind_of(&kind.get_untracked()),
            password: pw.get_untracked().map(|i| i.value()).unwrap_or_default(),
            private_key: key.get_untracked().map(|t| t.value()).unwrap_or_default(),
            key_passphrase: pass.get_untracked().map(|i| i.value()).unwrap_or_default(),
            ..save_start.clone()
        };
        let c: Credential = match draft.to_credential(save_base.as_ref(), ws) {
            Ok(c) => c,
            Err(errs) => return error.set(Some(errors_text(&errs, |e| e.message()))),
        };
        saving.set(true);
        ctx.change(Change::Credential(Box::new(c)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    // The editor may be gone by now: its fields with it.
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
                    ctx.close(me);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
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
                    let _ = key_note.try_set(Some(private_key_label(&text)));
                    // Gone meanwhile with its editor: dropped.
                    if let Some(t) = key.try_get_untracked().flatten() {
                        t.set_value(&text);
                    }
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    let left = base.as_ref().map(|b| {
        let n = b.name.clone();
        let (used_by, hosts) = usage
            .as_ref()
            .map_or((String::new(), 0), |u| (u.used_by.clone(), u.hosts));
        let cid = b.id;
        delete_button(move || {
            ask_then(
                Ask::new(
                    "Delete credential?",
                    &delete_credential_text(&n, &used_by, hosts),
                    "Delete",
                    true,
                ),
                move || {
                    ctx.change(Change::Delete(ws, cid.0), move |r| match r {
                        Ok(()) => ctx.close(me),
                        Err(e) => {
                            let _ = error.try_set(Some(format!("Not deleted: {e}.")));
                        }
                    })
                },
            )
        })
    });
    let existing = base.is_some();
    let kinds = move || {
        let mut v = vec![
            ("password".to_string(), "Password".to_string()),
            ("key".to_string(), "Private key".to_string()),
            ("ask".to_string(), "Ask every time".to_string()),
        ];
        if is_agent {
            v.push(("agent".to_string(), "SSH agent".to_string()));
        }
        v
    };
    let body = view! {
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
                    class="mono-input"
                    autocomplete="off"
                    spellcheck="false"
                    prop:value=move || username.get()
                    on:input=move |ev| username.set(event_target_value(&ev))
                />
            </label>
            <label>
                "Domain"
                <input
                    type="text"
                    class="mono-input"
                    autocomplete="off"
                    placeholder="Optional"
                    prop:value=move || domain.get()
                    on:input=move |ev| domain.set(event_target_value(&ev))
                />
            </label>
        </div>
        {segments("Signs in with", kind, kinds, &[], None, None)}
        <Show when=move || kind.get() == "password">
            <label>
                "Password"
                <input
                    type="password"
                    autocomplete="new-password"
                    node_ref=pw
                    placeholder=if keeps_pw { "Leave empty to keep the saved one" } else { "Password" }
                />
            </label>
        </Show>
        <Show when=move || kind.get() == "key">
            <label>
                "Private key"
                <textarea
                    class="mono"
                    rows="5"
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
                <p class="caption key-note">{move || key_note.get()}</p>
            </Show>
            <label>
                "Key passphrase"
                <input
                    type="password"
                    autocomplete="off"
                    node_ref=pass
                    placeholder=if keeps_key { "Leave empty to keep the saved one" } else { "If it has one" }
                />
            </label>
        </Show>
        <Show when=move || kind.get() == "agent">
            <p class="caption">"The SSH agent is on the computer running the app; the browser cannot use it."</p>
        </Show>
        <p class="caption">"Saved passwords and keys are encrypted in this browser before they are sent."</p>
    };
    modal(Parts {
        title: Signal::derive(move || {
            if existing {
                "Edit credential".to_string()
            } else {
                "New credential".to_string()
            }
        }),
        subtitle: usage.map(|u| {
            let t = format!("Used by: {}", u.used_by);
            Signal::derive(move || t.clone())
        }),
        tabs: None,
        actions: None,
        width: 520,
        class: "credential-editor",
        body: body.into_any(),
        error: Some(error),
        left,
        save: Some((
            Signal::derive(move || {
                if saving.get() {
                    "Saving\u{2026}".to_string()
                } else {
                    "Save".to_string()
                }
            }),
            saving.into(),
        )),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}

thread_local! {
    /// What a new snippet starts with: (name, text, hosts), from the
    /// command history's "Add to snippets" (#105).
    static SNIPPET_DRAFT: std::cell::RefCell<Option<(String, String, Vec<HostId>)>> =
        const { std::cell::RefCell::new(None) };
}

/// Opens the snippet editor for a new snippet in `ws`, filled in.
pub(crate) fn new_snippet_with(
    ctx: Ctx,
    ws: WorkspaceId,
    name: String,
    text: String,
    hosts: Vec<HostId>,
) {
    SNIPPET_DRAFT.with(|d| *d.borrow_mut() = Some((name, text, hosts)));
    ctx.workspace.set(Some(ws));
    ctx.open(Dialog::Snippet(None));
}

#[component]
fn SnippetEditor(id: Option<SnippetId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Snippet(id);
    let Some((ws, base)) = ctx.with_ws(|w| {
        (
            w.id(),
            id.and_then(|i| w.snippets.iter().find(|s| s.id == i).cloned()),
        )
    }) else {
        return locked(me);
    };
    if id.is_some() && base.is_none() {
        return gone(me, "snippet");
    }
    let snippet_id = base.as_ref().map_or_else(SnippetId::new, |b| b.id);
    let draft = if id.is_none() {
        SNIPPET_DRAFT.with(|d| d.borrow_mut().take())
    } else {
        None
    };
    let (draft_name, draft_text, draft_hosts) = draft.unwrap_or_default();
    let name = RwSignal::new(base.as_ref().map_or(draft_name, |b| b.name.clone()));
    let body_text = RwSignal::new(base.as_ref().map_or(draft_text, |b| b.body.clone()));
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
    // Only for these hosts (#103); empty: every host.
    let hosts = RwSignal::new(base.as_ref().map_or(draft_hosts, |b| b.hosts.clone()));
    let save_output = RwSignal::new(base.as_ref().is_some_and(|b| b.save_output));
    // The folder it is listed in (#109); empty: none.
    let folder = RwSignal::new(base.as_ref().map(|b| b.folder.clone()).unwrap_or_default());
    let folder_options = move || {
        ctx.rev.track();
        let names = ctx
            .with_ws(|w| {
                opnterm_web_core::core::snippets::folder_names(
                    w.snippets.iter().map(|s| s.folder.as_str()),
                )
            })
            .unwrap_or_default();
        names
            .into_iter()
            .map(|n| view! { <option value=n></option> })
            .collect_view()
    };
    let ws_hosts = move || {
        ctx.rev.track();
        let mut v: Vec<(HostId, String)> = ctx
            .with_ws(|w| w.hosts.iter().map(|h| (h.id, h.name.clone())).collect())
            .unwrap_or_default();
        v.sort_by_key(|(_, n)| n.to_lowercase());
        v
    };
    let host_chips = move || {
        let names = ws_hosts();
        hosts
            .get()
            .into_iter()
            .map(|id| {
                let name = names
                    .iter()
                    .find(|(h, _)| *h == id)
                    .map_or_else(|| "a deleted host".to_string(), |(_, n)| n.clone());
                view! {
                    <span class="chip">
                        {name.clone()}
                        <button
                            type="button"
                            class="chip-x"
                            aria-label=format!("Remove {name}")
                            on:click=move |_| hosts.update(|v| v.retain(|h| *h != id))
                        >
                            "\u{d7}"
                        </button>
                    </span>
                }
            })
            .collect_view()
    };
    let host_options = move || {
        let chosen = hosts.get();
        ws_hosts()
            .into_iter()
            .filter(|(id, _)| !chosen.contains(id))
            .map(|(id, n)| view! { <option value=id.0.to_string()>{n}</option> })
            .collect_view()
    };
    let asks = move || {
        let vars = opnterm_web_core::core::snippets::placeholders(&body_text.get());
        if vars.is_empty() {
            "Write {name} where a value should be asked for when sending, e.g. int {port}."
                .to_string()
        } else {
            format!("Asks for: {}", vars.join(", "))
        }
    };
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let save_base = base.clone();
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let n = name.get_untracked().trim().to_string();
        let b = body_text.get_untracked();
        if n.is_empty() {
            return error.set(Some("Enter a name.".into()));
        }
        if b.trim().is_empty() {
            return error.set(Some("Enter the commands to send.".into()));
        }
        let s = Snippet {
            save_output: save_output.get_untracked(),
            hosts: hosts.get_untracked(),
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
            folder: opnterm_web_core::core::snippets::clean_folder(&folder.get_untracked()),
        };
        saving.set(true);
        ctx.change(Change::Snippet(Box::new(s)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => ctx.close(me),
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
            }
        });
    };
    let left = base.as_ref().map(|b| {
        let n = b.name.clone();
        delete_button(move || {
            ask_then(
                Ask::new(
                    "Delete snippet?",
                    &delete_text("snippet", &n),
                    "Delete",
                    true,
                ),
                move || {
                    ctx.change(Change::Delete(ws, snippet_id.0), move |r| match r {
                        Ok(()) => ctx.close(me),
                        Err(e) => {
                            let _ = error.try_set(Some(format!("Not deleted: {e}.")));
                        }
                    })
                },
            )
        })
    });
    let existing = base.is_some();
    let body = view! {
        <label>
            "Name"
            <input
                type="text"
                required
                autocomplete="off"
                placeholder="Interface status"
                prop:value=move || name.get()
                on:input=move |ev| name.set(event_target_value(&ev))
            />
        </label>
        <label>
            "Commands"
            <textarea
                class="mono"
                rows="6"
                spellcheck="false"
                prop:value=move || body_text.get()
                on:input=move |ev| body_text.set(event_target_value(&ev))
            ></textarea>
        </label>
        <p class="caption">{asks}</p>
        <label>
            "Folder"
            <input
                type="text"
                id="snippet-folder"
                autocomplete="off"
                list="snippet-folders"
                placeholder="None"
                prop:value=move || folder.get()
                on:input=move |ev| folder.set(event_target_value(&ev))
            />
            <datalist id="snippet-folders">{folder_options}</datalist>
        </label>
        <p class="caption">"Snippets are listed by folder. Pick one or type a new name; empty: no folder."</p>
        {choice("Show for", show_for, show_for_options)}
        <p class="caption">
            "\u{201c}Show for\u{201d} limits a snippet to terminals highlighted as that device type."
        </p>
        <label>
            "For hosts"
            <div class="chips">
                {move || hosts.with(Vec::is_empty).then_some(view! { <span class="chip">"Every host"</span> })}
                {host_chips}
            </div>
            <select
                aria-label="Add a host"
                prop:value=""
                on:change=move |ev| {
                    let v = event_target_value(&ev);
                    if let Ok(u) = uuid::Uuid::parse_str(&v) {
                        hosts.update(|h| {
                            if !h.contains(&HostId(u)) {
                                h.push(HostId(u));
                            }
                        });
                    }
                }
            >
                <option value="">"Add a host\u{2026}"</option>
                {host_options}
            </select>
        </label>
        <p class="caption">"Offered only in these hosts\u{2019} terminals. None: every host."</p>
        <label class="check">
            <input
                type="checkbox"
                id="snippet-save-output"
                prop:checked=move || save_output.get()
                on:change=move |ev| save_output.set(event_target_checked(&ev))
            />
            "Save output by default (Send saves what it prints to a file)"
        </label>
    };
    modal(Parts {
        title: Signal::derive(move || {
            if existing {
                "Edit snippet".to_string()
            } else {
                "New snippet".to_string()
            }
        }),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 560,
        class: "snippet-editor",
        body: body.into_any(),
        error: Some(error),
        left,
        save: Some((
            Signal::derive(move || {
                if saving.get() {
                    "Saving\u{2026}".to_string()
                } else {
                    "Save".to_string()
                }
            }),
            saving.into(),
        )),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}

/// Rename… from a host's or folder's menu, Rename… in Workspace settings,
/// and Add workspace…: the apps' name dialog.
#[component]
fn Rename(what: Renaming) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Rename(what);
    let (title, current) = match what {
        Renaming::Host(ws, h) => (
            "Rename host",
            ctx.with_workspace(ws, |w| w.host(h).map(|h| h.name.clone()))
                .flatten(),
        ),
        Renaming::Folder(ws, f) => (
            "Rename folder",
            ctx.with_workspace(ws, |w| w.folder(f).map(|f| f.name.clone()))
                .flatten(),
        ),
        Renaming::Workspace(ws) => (
            "Rename workspace",
            ctx.with_workspace(ws, |w| w.name().to_string()),
        ),
        Renaming::NewWorkspace => ("New workspace", Some(String::new())),
    };
    let Some(current) = current else {
        return gone(
            me,
            match what {
                Renaming::Host(..) => "host",
                Renaming::Folder(..) => "folder",
                _ => "workspace",
            },
        );
    };
    // The new workspace's id, to open it once made.
    let new_id = WorkspaceId::new();
    let name = RwSignal::new(current);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        let n = name.get_untracked().trim().to_string();
        if n.is_empty() {
            return error.set(Some("Enter a name.".into()));
        }
        let change = match what {
            Renaming::Host(ws, h) => ctx
                .with_workspace(ws, |w| w.host(h).cloned())
                .flatten()
                .map(|mut h| {
                    h.name = n;
                    Change::Host(Box::new(h))
                }),
            Renaming::Folder(ws, f) => ctx
                .with_workspace(ws, |w| w.folder(f).cloned())
                .flatten()
                .map(|mut f| {
                    f.name = n;
                    Change::Folder(Box::new(f))
                }),
            Renaming::Workspace(ws) => ctx
                .with_workspace(ws, |_| ())
                .map(|()| Change::RenameWorkspace(ws, n)),
            Renaming::NewWorkspace => Some(Change::NewWorkspace(new_id, n)),
        };
        let Some(change) = change else {
            return error.set(Some("It was deleted meanwhile.".into()));
        };
        saving.set(true);
        ctx.change(change, move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    ctx.close(me);
                    if what == Renaming::NewWorkspace {
                        ctx.workspace.set(Some(new_id));
                    }
                }
                Err(e) => {
                    let verb = if what == Renaming::NewWorkspace {
                        "Not made"
                    } else {
                        "Not renamed"
                    };
                    let _ = error.try_set(Some(format!("{verb}: {e}.")));
                }
            }
        });
    };
    let body = view! {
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
    };
    modal(Parts {
        title: Signal::derive(move || title.to_string()),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 420,
        class: "rename",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((
            Signal::derive(move || {
                if what == Renaming::NewWorkspace {
                    "Create"
                } else {
                    "Rename"
                }
                .to_string()
            }),
            saving.into(),
        )),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}

/// Settings, Workspace: the current workspace's defaults (General,
/// Terminal, Advanced, saved with their own button), the server's sessions
/// key, and the conflict notices.
#[component]
pub(crate) fn WorkspaceSection() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    // Built again for another workspace (not for every change in this one).
    let ws = Memo::new(move |_| ctx.workspace_id());
    move || match ws.get() {
        Some(ws) => view! { <WorkspaceDefaults ws=ws /> }.into_any(),
        None => view! { <p class="muted">"No workspace is open."</p> }.into_any(),
    }
}

/// Tells the server the scope of each host of `ws` it keeps that a change of
/// a folder's Host settings (`within`) or of the workspace's Host defaults
/// (`None`) can affect; best effort, a host the server keeps nothing for is
/// a no-op there.
fn push_kept_scopes(ctx: Ctx, ws: WorkspaceId, within: Option<FolderId>) {
    let scopes = ctx
        .with_workspace(ws, |w| opnterm_web_core::connect::server_scopes(w, within))
        .unwrap_or_default();
    let Some(net) = crate::server_page::net(ctx) else {
        return;
    };
    leptos::task::spawn_local(async move {
        for (id, scope) in scopes {
            let _ = opnterm_web_core::server::push_scope(&net, id.0, &scope).await;
        }
    });
}

#[component]
fn WorkspaceDefaults(ws: WorkspaceId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let Some((name, defaults)) = untrack(|| {
        ctx.with_workspace(ws, |w| {
            (w.name().to_string(), w.workspace_ref().defaults.clone())
        })
    }) else {
        return view! { <p class="muted">"The vault is locked."</p> }.into_any();
    };
    let settings = Settings::new(&defaults);
    let defaults = StoredValue::new(defaults);
    let error = RwSignal::new(None::<String>);
    let saved = RwSignal::new(false);
    let saving = RwSignal::new(false);
    let tab = RwSignal::new(0);
    let inh = inheritance(ctx, Signal::derive(|| Layer::Workspace));
    let kind = Kind::Workspace;
    // Saves the form; `always`: even when nothing changed (the Save
    // button). False when the form can't be saved (the error shows).
    let commit = move |always: bool| -> bool {
        let d = match defaults.with_value(|old| settings.build(old, ws)) {
            Ok(d) => d,
            Err(e) => {
                error.set(Some(e));
                return false;
            }
        };
        if !always && defaults.with_value(|old| *old == d) {
            return true;
        }
        error.set(None);
        saved.set(false);
        saving.set(true);
        let kept = d.clone();
        ctx.change(Change::Defaults(ws, Box::new(d)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    let _ = defaults.try_update_value(|d| *d = kept);
                    // Every host inherits the workspace's Host defaults.
                    push_kept_scopes(ctx, ws, None);
                    let _ = saved.try_set(true);
                }
                Err(e) => {
                    let msg = format!("The workspace settings were not saved: {e}.");
                    // Settings may be closed by now: say it in the window.
                    if let Some(msg) = error.try_set(Some(msg)) {
                        ctx.error.set(msg);
                    }
                }
            }
        });
        true
    };
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if !saving.get_untracked() {
            commit(true);
        }
    };
    // Done, Esc or another section save what was changed here (#80).
    if let Some(unsaved) = use_context::<crate::settings::Unsaved>() {
        unsaved.register(move || commit(false));
        on_cleanup(move || unsaved.clear());
    }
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
    let act = move |c: Change| {
        ctx.change(c, move |r| {
            if let Err(e) = r {
                let _ = error.try_set(Some(e));
            }
        })
    };
    let general = view! {
        {credential_fields(ctx, settings, inh, kind)}
    };
    const TABS: [&str; 3] = ["General", "Terminal", "Advanced"];
    view! {
        <form class="ws-defaults" on:submit=save>
            <p class="caption">
                {format!("{name}: every folder and host in this workspace gets these unless it sets its own.")}
            </p>
            <div class="modal-tabs" role="tablist">
                {TABS
                    .iter()
                    .enumerate()
                    .map(|(i, label)| view! {
                        <button
                            type="button"
                            role="tab"
                            class="modal-tab"
                            class:current=move || tab.get() == i
                            aria-selected=move || (tab.get() == i).to_string()
                            on:click=move |_| tab.set(i)
                        >
                            {*label}
                        </button>
                    })
                    .collect_view()}
            </div>
            {panel(0, tab, general)}
            {panel(1, tab, terminal_fields(settings, inh, kind))}
            {panel(2, tab, advanced_fields(ctx, settings, inh, kind))}
            <Show when=move || error.get().is_some()>
                <p class="err" role="alert">{move || error.get()}</p>
            </Show>
            <div class="actions">
                <button type="submit" class="primary" disabled=move || saving.get()>
                    {move || if saving.get() { "Saving\u{2026}" } else { "Save" }}
                </button>
                <Show when=move || saved.get()>
                    <span class="ok" role="status">"Saved."</span>
                </Show>
            </div>
        </form>
        <div class="field-group workspace-name-group">
            <span class="caption-head">"Workspace"</span>
            <p>
                <strong class="ws-settings-name">
                    {move || ctx.with_workspace(ws, |w| w.name().to_string()).unwrap_or_default()}
                </strong>
            </p>
            <div class="actions">
                <button
                    type="button"
                    class="secondary"
                    id="rename-workspace"
                    on:click=move |_| ctx.open(Dialog::Rename(Renaming::Workspace(ws)))
                >
                    "Rename\u{2026}"
                </button>
                <button
                    type="button"
                    class="secondary danger"
                    id="delete-workspace"
                    on:click=move |_| crate::frame::delete_workspace(ctx, ws)
                >
                    "Delete workspace\u{2026}"
                </button>
            </div>
        </div>
        <SessionsKey />
        <div class="field-group conflicts-group">
            <span class="caption-head">{move || format!("Conflicts ({})", notices().len())}</span>
            <Show
                when=move || !notices().is_empty()
                fallback=|| view! { <p class="muted">"No conflicts."</p> }
            >
                <p class="caption">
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
                                            <span class="caption">
                                                {format!(
                                                    " {} \u{b7} {}",
                                                    conflict_reason_text(reason),
                                                    browser::local_time(n.notice.at),
                                                )}
                                            </span>
                                        </div>
                                        <div class="actions">
                                            <button type="button" class="secondary" on:click=move |_| act(Change::Restore(id))>
                                                {restore_label(reason)}
                                            </button>
                                            <button type="button" class="secondary" on:click=move |_| act(Change::Dismiss(id))>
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
        </div>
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
            let _ = state.try_set(Some(r));
        });
    };
    load();
    let trust = move |key: [u8; 32]| {
        let fp = opnterm_web_core::sync::pin::fingerprint(&key);
        let Some(user) = ctx.account.with_value(|a| a.as_ref().map(|a| a.user().id)) else {
            return;
        };
        ask_then(
            Ask::new(
                "Trust the new sessions key?",
                &format!(
                    "The server now shows {fp}. Only trust it if your admin confirms they \
                     changed the key. Hosts set to server sessions are handed to whoever holds \
                     this key."
                ),
                "Trust",
                true,
            ),
            move || {
                leptos::task::spawn_local(async move {
                    trust_sessions_key(user, &key).await;
                    load();
                })
            },
        );
    };
    move || match state.get() {
        None | Some(Ok(None)) => ().into_any(),
        Some(Err(e)) => view! {
            <div class="field-group">
                <span class="caption-head">"Server sessions"</span>
                <p class="err small">{e}</p>
            </div>
        }
        .into_any(),
        Some(Ok(Some(v))) => {
            let changed = v.trust;
            view! {
                <div class="field-group">
                    <span class="caption-head">{v.label}</span>
                    {v.fingerprint.map(|fp| view! { <p class="mono small">{fp}</p> })}
                    <p class=if changed.is_some() { "err small" } else { "caption" }>{v.note}</p>
                    {changed.map(|key| view! {
                        <div class="actions">
                            <button type="button" class="secondary" on:click=move |_| trust(key)>
                                "Trust the new key\u{2026}"
                            </button>
                        </div>
                    })}
                </div>
            }
            .into_any()
        }
    }
}
