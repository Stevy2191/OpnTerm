// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor of a host, a folder, the workspace's Host defaults or several
//! hosts at once (`Target`): the same rows in the same order. (Mockups `page3/HostEditor*.dc.html`): a section nav with
//! search on the left, rows of label, help and control on the right, and
//! "Test connection" with its result, Cancel and Save in the footer. The
//! sections and their rows come from `opnterm_core::host_editor`; each
//! section's controls are in `host_editor/<section>.rs`. Form handling
//! lives in `opnterm-state` (`HostForm`, `host_draft`, `forwards`).

use std::collections::HashSet;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString,
    Size, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px, size,
};
use opnterm_core::bulk_edit::BulkEdit;
use opnterm_core::destinations::{check_config_folder, check_config_name};
use opnterm_core::host_editor::{
    RowId, Section, Target, back_text, from_text, search, section_rows, sections_for, serial_only,
    shows,
};
use opnterm_core::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use opnterm_core::inherit::{
    EffectiveSettings, InheritField, above_defaults, clear_override, defaults_for,
    with_defaults_for,
};
use opnterm_core::model::{
    Credential, CredentialChoice, DEFAULT_CONFIG_NAME, Folder, Host, HostSettings, Inheritable,
    Protocol, Workspace,
};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_state::{
    AppData, CredentialDraft, CredentialMode, DraftKind, FieldError, ForwardDraft, HostForm,
    ProxyMode, SignInKind, connect_plan, effective, finalize_host, folder_choices, folder_path,
    inherit_summary, inheritable_text, jump_preview, new_folder, parse_font_size, parse_forwards,
    parse_inheritable, parse_proxy_command, parse_scrollback, preview_host, subtree,
    summary_header,
};

use crate::connector::ConnectorHandle;
use crate::credentials::CredentialsDialog;
use crate::dialogs::{Choice, ChoiceDialog, ConfirmDialog, Dismissed, NameDialog};
use crate::modal::ModalLayer;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, button, caption, checkbox, dropdown, error_text, field, modal_footer,
    pill, segment, segments, switch, tooltip,
};
use controls::Editing;

mod about;
mod connection;
pub(crate) mod controls;
mod forwarding;
mod monitoring;
mod routing;
mod rows;
mod security;
mod terminal;

/// The editor's size in `window`: 900 by 640, but never closer than 24 px
/// to the window's edges.
pub fn modal_size(window: Size<Pixels>) -> Size<Pixels> {
    let margin = px(24.0);
    size(
        px(900.0).min((window.width - margin * 2.0).max(px(320.0))),
        px(640.0).min((window.height - margin * 2.0).max(px(320.0))),
    )
}

/// One row of the Forwarding tab.
struct ForwardFields {
    kind: DraftKind,
    allow_others: bool,
    enabled: bool,
    listen_port: Entity<TextField>,
    host: Entity<TextField>,
    port: Entity<TextField>,
}

impl ForwardFields {
    fn draft(&self, cx: &App) -> ForwardDraft {
        ForwardDraft {
            kind: self.kind,
            listen_port: self.listen_port.read(cx).text().to_string(),
            host: self.host.read(cx).text().to_string(),
            port: self.port.read(cx).text().to_string(),
            allow_others: self.allow_others && self.kind != DraftKind::Socks,
            enabled: self.enabled,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TestState {
    Idle,
    Running,
    /// Connected, in this many milliseconds.
    Ok(u128),
    Failed(String),
}

/// Name given to a "Just this host" credential.
const OWN_CREDENTIAL_NAME: &str = "Just this host";

pub struct HostEditor {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workspace: WorkspaceId,
    base: Option<Host>,
    form: HostForm,
    section: Section,
    /// "Search settings" above the nav.
    search: Entity<TextField>,
    name: Entity<TextField>,
    address: Entity<TextField>,
    port: Entity<TextField>,
    scrollback: Entity<TextField>,
    font_size: Entity<TextField>,
    /// A serial speed the buttons do not have.
    serial_speed: Entity<TextField>,
    /// The serial ports of this computer, for a serial host.
    ports: Vec<opnterm_core::serial::PortInfo>,
    keepalive: Entity<TextField>,
    keepalive_misses: Entity<TextField>,
    /// Main disk (empty: inherit).
    main_mount: Entity<TextField>,
    /// The "add" fields of the list rows.
    ignore_input: Entity<TextField>,
    watch_input: Entity<TextField>,
    env_input: Entity<TextField>,
    action_label: Entity<TextField>,
    action_command: Entity<TextField>,
    own_user: Entity<TextField>,
    own_password: Entity<TextField>,
    own_sign_in: SignInKind,
    forwards: Vec<ForwardFields>,
    proxy_mode: ProxyMode,
    proxy_command: Entity<TextField>,
    /// Save configs to: the folder in the destination, and the file name.
    config_folder: Entity<TextField>,
    config_name: Entity<TextField>,
    /// About tab (#103): a new tag, the notes; General: the sudo password.
    tag_input: Entity<TextField>,
    notes: Entity<TextField>,
    /// "Files open in" (#103).
    files_path: Entity<TextField>,
    sudo: Entity<TextField>,
    open_dropdown: Option<&'static str>,
    errors: Vec<String>,
    /// "Add anyway" was chosen for a machine already in another workspace.
    dup_ok: bool,
    /// Host defaults: what the page opened with. Only a form that differs
    /// from it is written, so an untouched page never reverts a change
    /// that synced in meanwhile.
    opened_defaults: Option<HostSettings>,
    /// The device type these Host defaults are for (`None`: every host).
    defaults_kind: Option<String>,
    test: TestState,
    test_started: Option<Instant>,
    /// What is edited: a host, a folder, Host defaults or several hosts.
    target: Target,
    /// The folder being edited, as it was opened.
    folder: Option<Folder>,
    /// Rows of the folder that hosts inside with their own value follow
    /// from now on.
    follow: HashSet<RowId>,
    /// The hosts being edited together, and the rows put back.
    many: Vec<HostId>,
    bulk: BulkEdit,
    /// The form as it was when the editor opened, for [`Self::leave`].
    opened: Option<Written>,
    /// What to do after a host is saved ([`Self::on_saved`]).
    saved: Option<Saved>,
    /// "Save and connect" was chosen, not Save.
    connect: bool,
    /// The length of the address before the last change, to tell a paste
    /// from typing.
    address_len: usize,
    /// The keyboard was in the address when it was last drawn.
    in_address: bool,
    /// The credentials there were when "Credentials…" was opened from here:
    /// one made there is the one to use.
    creds_before: Option<HashSet<CredentialId>>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

/// Runs after a host is saved: its workspace, the host, and whether to
/// connect to it.
type Saved = Box<dyn Fn(WorkspaceId, HostId, bool, &mut App)>;

/// Everything the person can change in the editor, as typed.
#[derive(Clone, PartialEq)]
struct Written {
    texts: Vec<String>,
    settings: HostSettings,
    folder: Option<FolderId>,
    protocol: Protocol,
    forwards: Vec<ForwardDraft>,
    own_sign_in: SignInKind,
    proxy_mode: ProxyMode,
    follow: HashSet<RowId>,
}

impl EventEmitter<Dismissed> for HostEditor {}

impl Focusable for HostEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

fn protocol_name(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "SSH",
        Protocol::Telnet => "Telnet",
        Protocol::Rdp => "RDP",
        Protocol::Vnc => "VNC",
        Protocol::Serial => "Serial",
    }
}

impl HostEditor {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        host: Option<HostId>,
        folder: Option<FolderId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = host.and_then(|id| {
            data.read(cx)
                .snapshot(workspace)?
                .hosts
                .iter()
                .find(|h| h.id == id)
                .cloned()
        });
        let form = match &base {
            Some(h) => HostForm::from_host(h),
            None => HostForm::new_in(folder),
        };
        Self::with_form(data, modals, workspace, base, form, cx)
    }

    /// "Duplicate…": the editor of a new host copying `host` (nothing is
    /// saved until Save).
    pub fn duplicate(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        host: HostId,
        cx: &mut Context<Self>,
    ) -> Self {
        let form = data
            .read(cx)
            .snapshot(workspace)
            .and_then(|s| s.hosts.iter().find(|h| h.id == host))
            .map_or_else(|| HostForm::new_in(None), HostForm::duplicate_of);
        Self::with_form(data, modals, workspace, None, form, cx)
    }

    /// Save Tab as Host: the editor with a quick-connect host (an unsaved
    /// password becomes Ask every time).
    pub fn from_quick(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        host: &Host,
        cx: &mut Context<Self>,
    ) -> Self {
        let form = HostForm::from_host(&opnterm_core::quick::saved_form(host));
        Self::with_form(data, modals, workspace, None, form, cx)
    }

    fn with_form(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        base: Option<Host>,
        form: HostForm,
        cx: &mut Context<Self>,
    ) -> Self {
        let own = match &form.settings.credential {
            CredentialChoice::Own(c) => Some(CredentialDraft::from_credential(c)),
            _ => None,
        };
        let name = cx.new(|cx| TextField::new(&form.name, cx).placeholder("core-sw01"));
        let address = cx.new(|cx| {
            TextField::new(&form.address, cx)
                .mono()
                .placeholder("10.0.0.2 or host.example.com")
        });
        let port = cx.new(|cx| TextField::new(&form.port, cx).mono());
        let scrollback =
            cx.new(|cx| TextField::new(&inheritable_text(&form.settings.scrollback), cx).mono());
        let font_size =
            cx.new(|cx| TextField::new(&inheritable_text(&form.settings.font_size), cx).mono());
        let keepalive = cx
            .new(|cx| TextField::new(&inheritable_text(&form.settings.keepalive_secs), cx).mono());
        let keepalive_misses = cx.new(|cx| {
            TextField::new(&inheritable_text(&form.settings.keepalive_max_misses), cx).mono()
        });
        // Asking the system takes a moment: only for a serial host.
        let ports = if form.protocol == Protocol::Serial {
            opnterm_serial::list()
        } else {
            Vec::new()
        };
        let serial_speed = crate::serial::speed_field(&form.settings.serial_line, cx);
        let main_mount = cx.new(|cx| {
            let text = match &form.settings.main_mount {
                Inheritable::Value(Some(m)) => m.clone(),
                _ => String::new(),
            };
            TextField::new(&text, cx)
                .mono()
                .placeholder("/ or the fullest mount")
        });
        let ignore_input = cx.new(|cx| TextField::new("", cx).mono().placeholder("/rom"));
        let watch_input = cx.new(|cx| TextField::new("", cx).mono().placeholder("/config"));
        let env_input = cx.new(|cx| TextField::new("", cx).mono().placeholder("NAME=value"));
        let action_label = cx.new(|cx| TextField::new("", cx).placeholder("Label"));
        let action_command = cx.new(|cx| TextField::new("", cx).mono().placeholder("df -h"));
        let search = cx.new(|cx| TextField::new("", cx).placeholder("Search settings"));
        let own_user = cx.new(|cx| {
            TextField::new(own.as_ref().map_or("", |d| d.username.as_str()), cx)
                .placeholder("Username")
        });
        let own_password = cx.new(|cx| {
            let f = TextField::new("", cx).masked();
            if own
                .as_ref()
                .is_some_and(|d| d.sign_in == SignInKind::Password)
            {
                f.placeholder("Leave empty to keep the saved password")
            } else {
                f.placeholder("Password")
            }
        });
        let proxy_mode = ProxyMode::of(&form.settings.proxy_command);
        let proxy_text = match &form.settings.proxy_command {
            Inheritable::Value(Some(c)) => c.clone(),
            _ => String::new(),
        };
        let proxy_command = cx.new(|cx| {
            TextField::new(&proxy_text, cx)
                .mono()
                .placeholder("cloudflared access ssh --hostname %h")
        });
        let (folder_text, name_text) = match &form.settings.config_save {
            Inheritable::Value(Some(c)) => (c.folder.clone(), c.name.clone()),
            _ => Default::default(),
        };
        let config_folder =
            cx.new(|cx| TextField::new(&folder_text, cx).placeholder("Switch Configs/ATS"));
        let config_name = cx.new(|cx| {
            TextField::new(&name_text, cx)
                .mono()
                .placeholder(DEFAULT_CONFIG_NAME)
        });
        let tag_input =
            cx.new(|cx| TextField::new("", cx).placeholder("Type a tag and press Enter"));
        let notes = cx.new(|cx| {
            TextField::new(&form.settings.about.notes, cx)
                .multiline()
                .placeholder("Anything worth knowing about this host")
        });
        let files_path = cx.new(|cx| {
            TextField::new(form.settings.about.files_path.as_deref().unwrap_or(""), cx)
                .mono()
                .placeholder("~ (the home folder)")
        });
        let sudo = cx.new(|cx| {
            let f = TextField::new("", cx).masked();
            if form.settings.about.sudo_password.is_some() {
                f.placeholder("Leave empty to keep the saved one")
            } else {
                f.placeholder("Sudo password")
            }
        });
        let mut subs = Vec::new();
        subs.push(
            cx.subscribe(&search, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Cancel => {
                    if this.search.read(cx).text().is_empty() {
                        this.leave(cx);
                    } else {
                        this.search.update(cx, |f, cx| f.set_text("", cx));
                    }
                }
                _ => cx.notify(),
            }),
        );
        for (f, kind) in [
            (&ignore_input, ListInput::Ignore),
            (&watch_input, ListInput::Watch),
            (&env_input, ListInput::Env),
            (&action_label, ListInput::Action),
            (&action_command, ListInput::Action),
        ] {
            subs.push(cx.subscribe(f, move |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.take_list_input(kind, cx),
                TextFieldEvent::Cancel => this.leave(cx),
                TextFieldEvent::Changed => cx.notify(),
            }));
        }
        subs.push(
            cx.subscribe(&tag_input, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.take_tag_input(cx),
                TextFieldEvent::Cancel => this.leave(cx),
                TextFieldEvent::Changed => cx.notify(),
            }),
        );
        subs.push(cx.subscribe(&notes, |this: &mut Self, _, ev, cx| {
            if *ev == TextFieldEvent::Cancel {
                this.leave(cx);
            }
        }));
        for f in [
            &sudo,
            &files_path,
            &name,
            &address,
            &port,
            &scrollback,
            &font_size,
            &keepalive,
            &keepalive_misses,
            &main_mount,
            &serial_speed,
            &own_user,
            &own_password,
            &proxy_command,
            &config_folder,
            &config_name,
        ] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.save(cx),
                TextFieldEvent::Cancel => this.leave(cx),
                TextFieldEvent::Changed => {
                    this.test = TestState::Idle;
                    cx.notify();
                }
            }));
        }
        subs.push(cx.subscribe(&port, |this: &mut Self, _, ev, _| {
            if *ev == TextFieldEvent::Changed {
                this.form.port_touched = true;
            }
        }));
        subs.push(cx.subscribe(&address, |this: &mut Self, _, ev, cx| {
            if *ev == TextFieldEvent::Changed {
                let len = this.address.read(cx).text().chars().count();
                // Several characters at once: pasted, so all of it is here.
                if len > this.address_len + 1 {
                    this.split_address(cx);
                }
                this.address_len = this.address.read(cx).text().chars().count();
            }
        }));
        subs.push(cx.observe(&data, |this: &mut Self, _, cx| {
            this.take_new_credential(cx);
            cx.notify();
        }));
        let forwards = form
            .settings
            .forwards
            .iter()
            .map(|f| Self::forward_fields(&ForwardDraft::from_forward(f), &mut subs, cx))
            .collect();
        let address_len = form.address.chars().count();
        HostEditor {
            data,
            modals,
            workspace,
            base,
            own_sign_in: own.as_ref().map_or(SignInKind::Password, |d| d.sign_in),
            form,
            section: Section::Basics,
            search,
            name,
            address,
            port,
            scrollback,
            font_size,
            serial_speed,
            ports,
            keepalive,
            keepalive_misses,
            main_mount,
            ignore_input,
            watch_input,
            env_input,
            action_label,
            action_command,
            own_user,
            own_password,
            forwards,
            proxy_mode,
            proxy_command,
            config_folder,
            config_name,
            tag_input,
            notes,
            files_path,
            sudo,
            open_dropdown: None,
            errors: Vec::new(),
            dup_ok: false,
            opened_defaults: None,
            defaults_kind: None,
            test: TestState::Idle,
            test_started: None,
            target: Target::Host,
            folder: None,
            follow: HashSet::new(),
            many: Vec::new(),
            bulk: BulkEdit::default(),
            opened: None,
            saved: None,
            connect: false,
            address_len,
            in_address: false,
            creds_before: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The workspace's Host defaults (for the device type `kind`; `None`: for
    /// every host), as rows of the Settings page: the
    /// host editor's own row widgets with the workspace as the target.
    pub fn defaults(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        kind: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut form = HostForm::new_in(None);
        if let Some(w) = data.read(cx).workspace(workspace) {
            form.settings = defaults_for(&w.defaults, kind.as_deref());
        }
        let mut editor = Self::with_form(data, modals, workspace, None, form, cx);
        editor.target = match kind {
            Some(_) => Target::Kind,
            None => Target::Defaults,
        };
        editor.defaults_kind = kind;
        editor.opened_defaults = Some(editor.form.settings.clone());
        editor
    }

    /// Runs `f` after a host is saved. Only with it the editor offers
    /// "Save and connect".
    pub fn on_saved(mut self, f: impl Fn(WorkspaceId, HostId, bool, &mut App) + 'static) -> Self {
        self.saved = Some(Box::new(f));
        self
    }

    /// The text of every field that is saved.
    fn texts(&self, cx: &App) -> Vec<String> {
        [
            &self.name,
            &self.address,
            &self.port,
            &self.scrollback,
            &self.font_size,
            &self.serial_speed,
            &self.keepalive,
            &self.keepalive_misses,
            &self.main_mount,
            &self.ignore_input,
            &self.watch_input,
            &self.env_input,
            &self.action_label,
            &self.action_command,
            &self.own_user,
            &self.own_password,
            &self.proxy_command,
            &self.config_folder,
            &self.config_name,
            &self.tag_input,
            &self.notes,
            &self.files_path,
            &self.sudo,
        ]
        .into_iter()
        .map(|f| f.read(cx).text().to_string())
        .collect()
    }

    fn written(&self, cx: &App) -> Written {
        Written {
            texts: self.texts(cx),
            settings: self.form.settings.clone(),
            folder: self.form.folder,
            protocol: self.form.protocol,
            forwards: self.forwards.iter().map(|f| f.draft(cx)).collect(),
            own_sign_in: self.own_sign_in,
            proxy_mode: self.proxy_mode,
            follow: self.follow.clone(),
        }
    }

    /// Escape or the close button: closes, but asks first when something
    /// was changed. (Cancel is a clear answer and does not ask.)
    fn leave(&mut self, cx: &mut Context<Self>) {
        let changed = self.opened.as_ref().is_some_and(|o| *o != self.written(cx));
        // Locked meanwhile: there is nothing to save it to.
        if !changed || self.workspace(cx).is_none() {
            cx.emit(Dismissed);
            return;
        }
        let (discard, save) = (cx.weak_entity(), cx.weak_entity());
        let view = cx.new(|cx| {
            ChoiceDialog::new(
                "Save your changes?",
                "They are lost if you close without saving.",
                vec![Choice::new("Save", ButtonKind::Primary, move |cx| {
                    let _ = save.update(cx, |this, cx| this.save(cx));
                })],
                cx,
            )
            .first(Choice::new(
                "Don\u{2019}t save",
                ButtonKind::Secondary,
                move |cx| {
                    let _ = discard.update(cx, |_, cx| cx.emit(Dismissed));
                },
            ))
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn save_and_connect(&mut self, cx: &mut Context<Self>) {
        self.connect = self.saved.is_some() && self.target == Target::Host;
        self.save(cx);
    }

    /// An address typed or pasted as `user@host:port` or `ssh://…` goes to
    /// the fields it is made of.
    fn split_address(&mut self, cx: &mut Context<Self>) {
        if self.target != Target::Host || self.form.protocol == Protocol::Serial {
            return;
        }
        let Some(t) = opnterm_core::quick::parts(self.address.read(cx).text()) else {
            return;
        };
        if let Some(p) = t.protocol {
            self.form.set_protocol(p);
            let port = self.form.port.clone();
            self.port.update(cx, |f, cx| f.set_text(&port, cx));
        }
        self.address.update(cx, |f, cx| f.set_text(&t.host, cx));
        if let Some(p) = t.port {
            self.form.port_touched = true;
            self.port.update(cx, |f, cx| f.set_text(&p.to_string(), cx));
        }
        if let Some(user) = t.user {
            self.sign_in_as(user, cx);
        }
        cx.notify();
    }

    /// Signs in as `user`, unless the host already does or a credential was
    /// chosen for it.
    fn sign_in_as(&mut self, user: String, cx: &mut Context<Self>) {
        use opnterm_core::inherit::ResolvedCredential as R;
        let now = self.ctx(cx).map(|c| c.now().credential.value);
        let already = matches!(&now, Some(R::Saved(c) | R::Own(c)) if c.username == user);
        let free = match &self.form.settings.credential {
            CredentialChoice::Inherit => true,
            CredentialChoice::Own(_) => self.own_user.read(cx).text().trim().is_empty(),
            CredentialChoice::Saved(_) => false,
        };
        if already || !free {
            return;
        }
        if self.form.settings.credential == CredentialChoice::Inherit {
            self.set_credential_mode(CredentialMode::JustThisHost, cx);
            // No password was given, so it is asked for when connecting.
            self.own_sign_in = SignInKind::AskEveryTime;
        }
        self.own_user.update(cx, |f, cx| f.set_text(&user, cx));
    }

    /// A credential made in the Credentials window opened from here is the
    /// one this host uses.
    fn take_new_credential(&mut self, cx: &mut Context<Self>) {
        let Some(before) = &self.creds_before else {
            return;
        };
        let new = self.workspace(cx).and_then(|(_, s)| {
            s.credentials
                .iter()
                .map(|c| c.id)
                .find(|id| !before.contains(id))
        });
        if let Some(id) = new {
            self.creds_before = None;
            self.form.settings.credential = CredentialChoice::Saved(id);
            self.test = TestState::Idle;
        }
    }

    /// Opens at `section`.
    pub fn at(mut self, section: Section) -> Self {
        self.section = section;
        self
    }

    /// Opens the editor of `folder` in the modal layer.
    pub fn show_folder(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        folder: FolderId,
        cx: &mut App,
    ) {
        Self::show_folder_at(data, modals, workspace, folder, Section::Basics, cx)
    }

    /// [`HostEditor::show_folder`], at `section`.
    pub fn show_folder_at(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        folder: FolderId,
        section: Section,
        cx: &mut App,
    ) {
        let found = data
            .read(cx)
            .snapshot(workspace)
            .and_then(|s| s.folders.iter().find(|f| f.id == folder))
            .cloned();
        let Some(folder) = found else { return };
        let layer = modals.clone();
        let view = cx.new(|cx| {
            let mut form = HostForm::new_in(folder.parent);
            form.name = folder.name.clone();
            form.settings = folder.defaults.clone();
            let mut e = Self::with_form(data, modals, workspace, None, form, cx);
            e.target = Target::Folder;
            e.folder = Some(folder);
            e.at(section)
        });
        layer.update(cx, |m, cx| m.show(view, cx));
    }

    /// Opens the editor of several hosts: empty, and only what is changed
    /// is saved, to all of them.
    pub fn show_many(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        hosts: Vec<HostId>,
        cx: &mut App,
    ) {
        // What they inherit shows only where they all inherit the same.
        let folder = data.read(cx).snapshot(workspace).and_then(|s| {
            let mut of = s.hosts.iter().filter(|h| hosts.contains(&h.id));
            let first = of.next()?.folder;
            of.all(|h| h.folder == first).then_some(first)?
        });
        let layer = modals.clone();
        let view = cx.new(|cx| {
            let form = HostForm::new_in(folder);
            let mut e = Self::with_form(data, modals, workspace, None, form, cx);
            e.target = Target::Many;
            e.many = hosts;
            e
        });
        layer.update(cx, |m, cx| m.show(view, cx));
    }

    /// The text fields of one forward row; their subscriptions go to `subs`.
    fn forward_fields(
        d: &ForwardDraft,
        subs: &mut Vec<Subscription>,
        cx: &mut Context<Self>,
    ) -> ForwardFields {
        let listen_port = cx.new(|cx| {
            TextField::new(&d.listen_port, cx)
                .mono()
                .placeholder("5433")
        });
        let host = cx.new(|cx| {
            TextField::new(&d.host, cx)
                .mono()
                .placeholder("db.internal or 10.0.0.5")
        });
        let port = cx.new(|cx| TextField::new(&d.port, cx).mono().placeholder("5432"));
        for f in [&listen_port, &host, &port] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.save(cx),
                TextFieldEvent::Cancel => this.leave(cx),
                TextFieldEvent::Changed => cx.notify(),
            }));
        }
        ForwardFields {
            kind: d.kind,
            allow_others: d.allow_others,
            enabled: d.enabled,
            listen_port,
            host,
            port,
        }
    }

    fn workspace<'a>(&self, cx: &'a App) -> Option<(&'a Workspace, &'a WorkspaceSnapshot)> {
        let d = self.data.read(cx);
        Some((d.workspace(self.workspace)?, d.snapshot(self.workspace)?))
    }

    /// Copies the text fields into the form. A host without a name is named
    /// after its address.
    fn sync_form(&mut self, cx: &App) {
        self.form.name = self.name.read(cx).text().to_string();
        self.form.address = self.address.read(cx).text().to_string();
        if self.target == Target::Host && self.form.name.trim().is_empty() {
            self.form.name = self.form.address.trim().to_string();
        }
        self.form.port = self.port.read(cx).text().to_string();
    }

    fn own_credential(&self, cx: &App) -> Result<Credential, String> {
        let base = match &self.base.as_ref().map(|b| &b.settings.credential) {
            Some(CredentialChoice::Own(c)) => Some((**c).clone()),
            _ => None,
        };
        let draft = CredentialDraft {
            name: OWN_CREDENTIAL_NAME.into(),
            username: self.own_user.read(cx).text().to_string(),
            sign_in: self.own_sign_in,
            password: self.own_password.read(cx).text().to_string(),
            ..CredentialDraft::default()
        };
        draft
            .to_credential(base.as_ref(), self.workspace)
            .map_err(|e| e.iter().map(|e| e.message()).collect::<Vec<_>>().join(" "))
    }

    /// The host as it would be saved, or the problems to show.
    fn collect(&mut self, cx: &App) -> Result<Host, Vec<String>> {
        self.sync_form(cx);
        self.collect_about(cx);
        let mut errs: Vec<String> = Vec::new();
        self.parse_text_settings(cx, &mut errs);
        let drafts: Vec<ForwardDraft> = self.forwards.iter().map(|f| f.draft(cx)).collect();
        match parse_forwards(&drafts) {
            Ok(list) => {
                // Nothing to start without forwards (or on another protocol).
                if list.is_empty() || self.form.protocol != Protocol::Ssh {
                    self.form.settings.start_tunnels = false;
                }
                self.form.settings.forwards = list;
            }
            Err(e) => errs.extend(e),
        }
        if matches!(self.form.settings.credential, CredentialChoice::Own(_)) {
            match self.own_credential(cx) {
                Ok(c) => self.form.settings.credential = CredentialChoice::Own(Box::new(c)),
                Err(e) => errs.push(e),
            }
        }
        let Some((ws, snap)) = self.workspace(cx) else {
            return Err(vec!["The workspace is locked.".into()]);
        };
        // A jump host set here must work; an inherited problem is shown in
        // the Advanced tab but does not block saving other changes.
        if matches!(self.form.settings.jump_host, Inheritable::Value(Some(_)))
            && let Err(e) = jump_preview(
                &preview_host(&self.form, self.base.as_ref(), self.workspace),
                snap,
                ws,
            )
        {
            errs.push(format!("Connect through: {e}."));
        }
        if let CredentialChoice::Saved(id) = &self.form.settings.credential
            && !snap.credentials.iter().any(|c| c.id == *id)
        {
            errs.push("Choose a saved credential.".into());
        }
        match finalize_host(&self.form, self.base.as_ref(), self.workspace, snap) {
            Ok(h) if errs.is_empty() => Ok(h),
            Ok(_) => Err(errs),
            Err(fe) => {
                errs.extend(fe.iter().map(|e: &FieldError| e.message().to_string()));
                Err(errs)
            }
        }
    }

    /// Copies the number and text fields of the inheriting rows into the
    /// form's settings, with a message for each one that does not parse.
    fn parse_text_settings(&mut self, cx: &App, errs: &mut Vec<String>) {
        match parse_scrollback(self.scrollback.read(cx).text()) {
            Ok(v) => self.form.settings.scrollback = v,
            Err(_) => errs.push("Scrollback must be a whole number of lines.".into()),
        }
        let line = self
            .ctx(cx)
            .map(|c| {
                use controls::Inherited as _;
                c.inherited(opnterm_core::inherit::InheritField::SerialLine)
                    .serial_line
                    .value
            })
            .unwrap_or_default();
        match crate::serial::with_typed_speed(
            &self.form.settings.serial_line,
            self.serial_speed.read(cx).text(),
            &line,
        ) {
            Ok(v) => self.form.settings.serial_line = v,
            Err(e) => errs.push(e),
        }
        match parse_font_size(self.font_size.read(cx).text()) {
            Ok(v) => self.form.settings.font_size = v,
            Err(_) => errs.push("Font size must be a number from 6 to 72.".into()),
        }
        match parse_inheritable::<u32>(self.keepalive.read(cx).text()) {
            Ok(v) => self.form.settings.keepalive_secs = v,
            Err(_) => errs.push("Keepalive must be a whole number of seconds.".into()),
        }
        match opnterm_core::forms::parse_misses(self.keepalive_misses.read(cx).text()) {
            Ok(v) => self.form.settings.keepalive_max_misses = v,
            Err(_) => errs.push(opnterm_core::forms::MISSES_INVALID.into()),
        }
        self.form.settings.main_mount = opnterm_core::forms::main_mount_setting(
            self.main_mount.read(cx).text(),
            matches!(self.form.settings.main_mount, Inheritable::Value(None)),
        );
        if let Inheritable::Value(l) = &self.form.settings.ignore_mounts
            && let Some(e) = opnterm_core::forms::ignore_mounts_error(l)
        {
            errs.push(e);
        }
        match parse_proxy_command(self.proxy_mode, self.proxy_command.read(cx).text()) {
            Ok(v) => self.form.settings.proxy_command = v,
            Err(e) => errs.push(e),
        }
        if let Inheritable::Value(Some(c)) = &mut self.form.settings.config_save {
            match check_config_folder(self.config_folder.read(cx).text()) {
                Ok(v) => c.folder = v,
                Err(e) => errs.push(e),
            }
            match check_config_name(self.config_name.read(cx).text()) {
                Ok(v) => c.name = v,
                Err(e) => errs.push(e),
            }
        }
    }

    /// The Host defaults as they would be saved, or the problems to show.
    fn collect_defaults(&mut self, cx: &App) -> Result<HostSettings, Vec<String>> {
        let mut errs: Vec<String> = Vec::new();
        self.parse_text_settings(cx, &mut errs);
        let Some((ws, snap)) = self.workspace(cx) else {
            return Err(vec!["The workspace is locked.".into()]);
        };
        if matches!(self.form.settings.jump_host, Inheritable::Value(Some(_)))
            && let Err(e) = jump_preview(&preview_host(&self.form, None, self.workspace), snap, ws)
        {
            errs.push(format!("Connect through: {e}."));
        }
        if let CredentialChoice::Saved(id) = &self.form.settings.credential
            && !snap.credentials.iter().any(|c| c.id == *id)
        {
            errs.push("Choose a saved credential.".into());
        }
        // One credential "just for this host" makes no sense for all.
        if matches!(self.form.settings.credential, CredentialChoice::Own(_)) {
            self.form.settings.credential = CredentialChoice::Inherit;
        }
        if errs.is_empty() {
            Ok(self.form.settings.clone())
        } else {
            Err(errs)
        }
    }

    /// Saves the Host defaults (nothing is written when they did not
    /// change). False, with the problems shown, when they cannot be saved.
    pub fn save_defaults(&mut self, cx: &mut Context<Self>) -> bool {
        // The workspace is gone (locked, removed): nothing to save, and
        // leaving must not wait on it.
        if self.workspace(cx).is_none() {
            self.errors.clear();
            return true;
        }
        let settings = match self.collect_defaults(cx) {
            Ok(s) => s,
            Err(e) => {
                self.errors = e;
                cx.notify();
                return false;
            }
        };
        if let Some(opened) = &self.opened_defaults
            && !defaults_write_needed(opened, &settings)
        {
            self.errors.clear();
            cx.notify();
            return true;
        }
        let ws = self.workspace;
        let kind = self.defaults_kind.clone();
        let r = self.data.update(cx, |d, cx| {
            // Over what is saved now: the other types' may have changed.
            let now = d
                .workspace(ws)
                .map(|w| w.defaults.clone())
                .unwrap_or_default();
            let all = with_defaults_for(&now, kind.as_deref(), settings.clone());
            let r = d.save_workspace_defaults(ws, &all);
            if r.is_ok() {
                cx.notify();
            }
            r
        });
        match r {
            Ok(()) => {
                self.errors.clear();
                self.opened_defaults = Some(settings.clone());
                cx.notify();
                true
            }
            Err(e) => {
                self.errors = vec![format!("Could not save: {e}")];
                cx.notify();
                false
            }
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        // For this save alone; asking about a duplicate sets it again.
        let connect = std::mem::take(&mut self.connect);
        self.split_address(cx);
        match self.target {
            Target::Defaults | Target::Kind => {
                self.save_defaults(cx);
                return;
            }
            Target::Folder => return self.save_folder(cx),
            Target::Many => return self.save_many(cx),
            Target::Host => {}
        }
        match self.collect(cx) {
            Ok(host)
                if self.base.is_none()
                    && !self.dup_ok
                    && self.ask_if_elsewhere(&host, connect, cx) => {}
            Ok(host) => {
                let r = self.data.update(cx, |d, cx| {
                    let r = d.save_host(&host);
                    cx.notify();
                    r
                });
                match r {
                    Ok(()) => {
                        cx.emit(Dismissed);
                        if let Some(saved) = self.saved.take() {
                            let (w, h) = (host.workspace, host.id);
                            // Once this window is closed.
                            cx.defer(move |cx| saved(w, h, connect, cx));
                        }
                    }
                    Err(e) => self.errors = vec![format!("Could not save: {e}")],
                }
            }
            Err(e) => {
                // Name, address and port are there.
                if !self.form.validate().is_empty() {
                    self.section = Section::Basics;
                    self.search.update(cx, |f, cx| f.set_text("", cx));
                }
                self.errors = e;
            }
        }
        cx.notify();
    }

    /// The settings of a folder or of several hosts, checked.
    fn collect_settings(&mut self, cx: &App) -> Vec<String> {
        self.collect_about(cx);
        let mut errs = Vec::new();
        self.parse_text_settings(cx, &mut errs);
        if let CredentialChoice::Saved(id) = &self.form.settings.credential
            && let Some((_, snap)) = self.workspace(cx)
            && !snap.credentials.iter().any(|c| c.id == *id)
        {
            errs.push("Choose a saved credential.".into());
        }
        errs
    }

    /// The folder as it would be saved, or the problems to show.
    fn collect_folder(&mut self, cx: &App) -> Result<Folder, Vec<String>> {
        self.sync_form(cx);
        let mut errs = self.collect_settings(cx);
        let Some(mut folder) = self.folder.clone() else {
            return Err(vec!["The folder is gone.".into()]);
        };
        let Some((ws, snap)) = self.workspace(cx) else {
            return Err(vec!["The workspace is locked.".into()]);
        };
        folder.name = self.form.name.trim().to_string();
        if folder.name.is_empty() {
            errs.push("Enter a name for the folder.".into());
        }
        if folder.parent != self.form.folder {
            folder.parent = self.form.folder;
            folder.order_key = opnterm_state::next_order_key(snap, folder.parent, true);
        }
        folder.defaults = self.form.settings.clone();
        // A host inside that could not connect with this jump host (a
        // circle, one that is not SSH, ...).
        let mut tree = snap.clone();
        if let Some(f) = tree.folders.iter_mut().find(|f| f.id == folder.id) {
            *f = folder.clone();
        }
        let (_, inside) = subtree(&tree, folder.id);
        if let Some(problem) = tree
            .hosts
            .iter()
            .filter(|h| inside.contains(&h.id))
            .find_map(|h| {
                jump_preview(h, &tree, ws)
                    .err()
                    .map(|e| format!("Jump host: {} could not connect: {e}.", h.name))
            })
        {
            errs.push(problem);
        }
        if errs.is_empty() {
            Ok(folder)
        } else {
            Err(errs)
        }
    }

    fn save_folder(&mut self, cx: &mut Context<Self>) {
        let folder = match self.collect_folder(cx) {
            Ok(f) => f,
            Err(e) => {
                self.errors = e;
                cx.notify();
                return;
            }
        };
        let ws = self.workspace;
        let follow = BulkEdit::following(self.follow.iter().copied());
        let r = self.data.update(cx, |d, cx| {
            let r = d
                .save_folder(&folder)
                .map_err(|e| e.to_string())
                .and_then(|()| {
                    let Some(snap) = d.snapshot(ws) else {
                        return Ok(());
                    };
                    let (_, inside) = subtree(snap, folder.id);
                    let hosts: Vec<Host> = snap
                        .hosts
                        .iter()
                        .filter(|h| inside.contains(&h.id))
                        .cloned()
                        .collect();
                    let changed = follow.apply(&hosts)?;
                    d.save_hosts(ws, &changed).map_err(|e| e.to_string())
                });
            cx.notify();
            r
        });
        match r {
            Ok(()) => cx.emit(Dismissed),
            Err(e) => self.errors = vec![format!("Could not save: {e}")],
        }
        cx.notify();
    }

    fn save_many(&mut self, cx: &mut Context<Self>) {
        let mut errs = self.collect_settings(cx);
        self.bulk.settings = self.form.settings.clone();
        let Some((ws, snap)) = self.workspace(cx) else {
            self.errors = vec!["The workspace is locked.".into()];
            cx.notify();
            return;
        };
        let hosts: Vec<Host> = snap
            .hosts
            .iter()
            .filter(|h| self.many.contains(&h.id))
            .cloned()
            .collect();
        let changed = self.bulk.apply(&hosts).unwrap_or_else(|e| {
            errs.push(e);
            Vec::new()
        });
        if self.bulk.changes(RowId::JumpHosts)
            && let Some(e) = changed.iter().find_map(|h| {
                jump_preview(h, snap, ws)
                    .err()
                    .map(|e| format!("Jump host: {} could not connect: {e}.", h.name))
            })
        {
            errs.push(e);
        }
        if !errs.is_empty() {
            self.errors = errs;
            cx.notify();
            return;
        }
        let ws = self.workspace;
        let r = self.data.update(cx, |d, cx| {
            let r = d.save_hosts(ws, &changed);
            cx.notify();
            r
        });
        match r {
            Ok(()) => cx.emit(Dismissed),
            Err(e) => self.errors = vec![format!("Could not save: {e}")],
        }
        cx.notify();
    }

    /// What the rows change now, text fields included (for "Will be
    /// changed"; problems are told on Save).
    fn sync_bulk(&mut self, cx: &App) {
        // A typed speed that was cleared again.
        if self.serial_speed.read(cx).text().trim().is_empty()
            && let Inheritable::Value(l) = &mut self.form.settings.serial_line
            && !opnterm_core::serial::SPEEDS.contains(&l.speed)
        {
            l.speed = opnterm_core::serial::SerialLine::default().speed;
        }
        self.parse_text_settings(cx, &mut Vec::new());
        let mut s = self.form.settings.clone();
        if !self.sudo.read(cx).text().is_empty() {
            s.about.sudo_password = Some(self.sudo.read(cx).text().into());
        }
        if !self.files_path.read(cx).text().trim().is_empty() {
            s.about.files_path = Some(self.files_path.read(cx).text().into());
        }
        if !self.tag_input.read(cx).text().trim().is_empty() {
            s.about.tags.push(self.tag_input.read(cx).text().into());
        }
        self.bulk.settings = s;
    }

    /// Several hosts: row `id` leaves each host as it is, or (`back`) lets
    /// every one follow its folder.
    fn set_bulk_row(&mut self, id: RowId, back: bool, cx: &mut Context<Self>) {
        let fields: &[&Entity<TextField>] = match id {
            RowId::SudoPassword => &[&self.sudo],
            RowId::Scrollback => &[&self.scrollback],
            RowId::FontSize => &[&self.font_size],
            RowId::SerialLine => &[&self.serial_speed],
            RowId::Keepalive => &[&self.keepalive],
            RowId::KeepaliveMaxMisses => &[&self.keepalive_misses],
            RowId::MainDisk => &[&self.main_mount],
            RowId::ProxyCommand => &[&self.proxy_command],
            RowId::SaveConfigsTo => &[&self.config_folder, &self.config_name],
            RowId::FilesOpenIn => &[&self.files_path],
            RowId::Tags => &[&self.tag_input],
            RowId::IgnoreMounts => &[&self.ignore_input],
            _ => &[],
        };
        for f in fields {
            f.update(cx, |f, cx| f.set_text("", cx));
        }
        if id == RowId::ProxyCommand {
            self.proxy_mode = ProxyMode::Inherit;
        }
        self.bulk.settings = self.form.settings.clone();
        if back {
            self.bulk.reset(id);
        } else {
            self.bulk.leave(id);
        }
        self.form.settings = self.bulk.settings.clone();
        cx.notify();
    }

    /// The hosts inside the folder being edited that set row `id`
    /// themselves.
    fn own_inside(&self, id: RowId, snap: &WorkspaceSnapshot) -> usize {
        let Some(f) = &self.folder else { return 0 };
        let (_, inside) = subtree(snap, f.id);
        snap.hosts
            .iter()
            .filter(|h| inside.contains(&h.id) && BulkEdit::has_own(id, &h.settings))
            .count()
    }

    /// A new host that is a machine already in another workspace (#89):
    /// asks first. True when it asked.
    fn ask_if_elsewhere(&mut self, host: &Host, connect: bool, cx: &mut Context<Self>) -> bool {
        let found = self
            .data
            .read(cx)
            .same_machine_elsewhere(self.workspace, host);
        if found.is_empty() {
            return false;
        }
        let body = format!(
            "{} Add it to this workspace as well?",
            opnterm_core::same_machine::elsewhere_text(&found)
        );
        let editor = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                "Already in another workspace",
                body,
                "Add anyway",
                move |cx| {
                    let _ = editor.update(cx, |this, cx| {
                        this.dup_ok = true;
                        this.connect = connect;
                        this.save(cx);
                    });
                    Ok(())
                },
                cx,
            )
            .safe()
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
        true
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
        self.split_address(cx);
        let host = match self.collect(cx) {
            Ok(h) => h,
            Err(e) => {
                self.errors = e;
                cx.notify();
                return;
            }
        };
        self.errors.clear();
        let Some((ws, snap)) = self.workspace(cx) else {
            return;
        };
        let plan = connect_plan(&host, snap, ws);
        self.test = TestState::Running;
        self.test_started = Some(Instant::now());
        cx.notify();
        let this = cx.weak_entity();
        ConnectorHandle::test(
            plan,
            cx,
            Box::new(move |result, cx| {
                let _ = this.update(cx, |e, cx| {
                    let ms = e.test_started.map_or(0, |t| t.elapsed().as_millis());
                    e.test = match result {
                        Ok(()) => TestState::Ok(ms),
                        Err(m) => TestState::Failed(m),
                    };
                    cx.notify();
                });
            }),
        );
    }

    /// Asks for a name and creates a folder inside the folder chosen now
    /// (or at the top level), then puts this host in it.
    fn create_folder(&mut self, cx: &mut Context<Self>) {
        self.open_dropdown = None;
        let Some((ws, snap)) = self.workspace(cx).map(|(w, s)| (w.clone(), s.clone())) else {
            return;
        };
        let parent = self.form.folder;
        let title = match parent {
            Some(_) => format!(
                "New folder in \u{201c}{}\u{201d}",
                folder_path(&snap, &ws.name, parent)
            ),
            None => "New folder".to_string(),
        };
        let (data, w, editor) = (self.data.clone(), self.workspace, cx.weak_entity());
        let view = cx.new(|cx| {
            NameDialog::new(
                title,
                "Create",
                "",
                move |name, cx| {
                    let folder = data.update(cx, |d, cx| {
                        let snap = d.snapshot(w).ok_or("The workspace is locked.")?;
                        let folder = new_folder(snap, w, parent, &name)?;
                        d.save_folder(&folder).map_err(|e| e.to_string())?;
                        cx.notify();
                        Ok::<_, String>(folder.id)
                    })?;
                    let _ = editor.update(cx, |this, cx| {
                        this.form.folder = Some(folder);
                        cx.notify();
                    });
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
        cx.notify();
    }

    fn set_dropdown(&mut self, id: Option<&'static str>, cx: &mut Context<Self>) {
        self.open_dropdown = id;
        cx.notify();
    }

    fn set_credential_mode(&mut self, mode: CredentialMode, cx: &mut Context<Self>) {
        // With several, none is picked for the person: the list opens.
        let creds: Vec<CredentialId> = self
            .workspace(cx)
            .map(|(_, s)| s.credentials.iter().map(|c| c.id).collect())
            .unwrap_or_default();
        self.open_dropdown = None;
        self.form.settings.credential = match mode {
            CredentialMode::Inherit => CredentialChoice::Inherit,
            CredentialMode::Saved => match &self.form.settings.credential {
                c @ CredentialChoice::Saved(_) => c.clone(),
                _ => match creds[..] {
                    [only] => CredentialChoice::Saved(only),
                    // An id that matches nothing, which Save refuses until
                    // one is chosen.
                    _ => {
                        if !creds.is_empty() {
                            self.open_dropdown = Some("saved-cred");
                        }
                        CredentialChoice::Saved(CredentialId::new())
                    }
                },
            },
            CredentialMode::JustThisHost => match &self.form.settings.credential {
                c @ CredentialChoice::Own(_) => c.clone(),
                _ => CredentialChoice::Own(Box::new(Credential {
                    notes: String::new(),
                    id: CredentialId::new(),
                    workspace: self.workspace,
                    name: OWN_CREDENTIAL_NAME.into(),
                    username: String::new(),
                    domain: None,
                    kind: opnterm_core::model::CredentialKind::AskEveryTime,
                })),
            },
        };
        self.test = TestState::Idle;
        cx.notify();
    }

    /// What a list row's "add" field adds.
    fn take_list_input(&mut self, kind: ListInput, cx: &mut Context<Self>) {
        let fail = |this: &mut Self, msg: &str, cx: &mut Context<Self>| {
            this.errors = vec![msg.to_string()];
            cx.notify();
        };
        match kind {
            ListInput::Ignore => {
                let typed = self.ignore_input.read(cx).text().trim().to_string();
                if typed.is_empty() {
                    return;
                }
                let mut list = match &self.form.settings.ignore_mounts {
                    Inheritable::Value(v) => v.clone(),
                    Inheritable::Inherit => self
                        .inherited_effective(InheritField::IgnoreMounts, cx)
                        .map(|e| e.ignore_mounts.value)
                        .unwrap_or_default(),
                };
                if !list.contains(&typed) {
                    list.push(typed);
                }
                self.form.settings.ignore_mounts = Inheritable::Value(list);
                self.ignore_input.update(cx, |f, cx| f.set_text("", cx));
            }
            ListInput::Watch => {
                let typed = self.watch_input.read(cx).text().trim().to_string();
                if typed.is_empty() {
                    return;
                }
                if !typed.starts_with('/') {
                    return fail(self, "A watched path starts with /.", cx);
                }
                let list = &mut self.form.settings.watch_paths;
                if !list.contains(&typed) {
                    list.push(typed);
                }
                self.watch_input.update(cx, |f, cx| f.set_text("", cx));
            }
            ListInput::Env => {
                let typed = self.env_input.read(cx).text().trim().to_string();
                if typed.is_empty() {
                    return;
                }
                let (name, value) = match opnterm_core::forms::parse_env(&typed) {
                    Ok(v) => v,
                    Err(msg) => return fail(self, msg, cx),
                };
                let env = &mut self.form.settings.env;
                env.retain(|(n, _)| *n != name);
                env.push((name, value));
                self.env_input.update(cx, |f, cx| f.set_text("", cx));
            }
            ListInput::Action => {
                let label = self.action_label.read(cx).text().trim().to_string();
                let command = self.action_command.read(cx).text().trim().to_string();
                if label.is_empty() && command.is_empty() {
                    return;
                }
                if label.is_empty() || command.is_empty() {
                    return fail(self, "Give the action a label and a command.", cx);
                }
                self.form
                    .settings
                    .quick_actions
                    .push(opnterm_core::model::QuickAction { label, command });
                self.action_label.update(cx, |f, cx| f.set_text("", cx));
                self.action_command.update(cx, |f, cx| f.set_text("", cx));
            }
        }
        self.errors.clear();
        self.test = TestState::Idle;
        cx.notify();
    }

    /// What the form's host resolves to with `field` back to inherit.
    fn inherited_effective(&self, field: InheritField, cx: &App) -> Option<EffectiveSettings> {
        Some(self.ctx(cx)?.resolved(field))
    }

    /// The workspace and the form's host, resolved, for one render.
    fn ctx(&self, cx: &App) -> Option<rows::Ctx> {
        let (ws, snap) = self.workspace(cx)?;
        let mut ws = ws.clone();
        if self.target.is_defaults() {
            // What a row falls back to is what it is with nothing set here.
            ws = above_defaults(&ws, self.defaults_kind.as_deref());
        }
        Some(rows::Ctx {
            ws,
            snap: snap.clone(),
            preview: preview_host(&self.form, self.base.as_ref(), self.workspace),
            target: self.target,
        })
    }
}

/// Which list row an "add" field belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ListInput {
    Ignore,
    Watch,
    Env,
    Action,
}

impl Editing for HostEditor {
    fn settings_mut(&mut self) -> &mut HostSettings {
        &mut self.form.settings
    }

    fn set_dd(&mut self, id: Option<&'static str>, cx: &mut Context<Self>) {
        self.set_dropdown(id, cx);
    }

    fn edited(&mut self) {
        self.test = TestState::Idle;
    }

    fn dropped(&mut self, field: opnterm_core::inherit::InheritField, cx: &mut Context<Self>) {
        if field == opnterm_core::inherit::InheritField::SerialLine {
            self.serial_speed.update(cx, |f, cx| f.set_text("", cx));
        }
    }
}

impl Render for HostEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        if self.target == Target::Many {
            self.sync_bulk(cx);
        }
        if self.target.is_defaults() {
            return self.defaults_page(&theme, cx).into_any_element();
        }
        if self.opened.is_none() {
            self.opened = Some(self.written(cx));
        }
        // Typed, and done with it.
        let in_address = self.address.focus_handle(cx).is_focused(window);
        if self.in_address && !in_address {
            self.split_address(cx);
        }
        self.in_address = in_address;
        let s = theme.strings.clone();
        let panel_size = modal_size(window.viewport_size());
        let title = match (self.target, &self.base, &self.folder) {
            (Target::Many, ..) => BulkEdit::title(self.many.len()),
            (_, _, Some(f)) => f.name.clone(),
            (_, Some(h), _) => h.name.clone(),
            _ => s.get("new_host", false).to_string(),
        };
        let shown_name = if self.form.name.trim().is_empty() {
            self.name.read(cx).text().to_string()
        } else {
            self.form.name.clone()
        };
        let initials: String = shown_name
            .chars()
            .filter(|c| c.is_alphanumeric())
            .take(2)
            .collect::<String>()
            .to_uppercase();
        let subtitle = self.workspace(cx).map(|(w, snap)| {
            if let Some(f) = &self.folder {
                let sum = inherit_summary(snap, f.id, InheritField::Credential);
                return format!("Folder \u{b7} {}", summary_header(&sum));
            }
            if self.target == Target::Many {
                let names: Vec<&str> = snap
                    .hosts
                    .iter()
                    .filter(|h| self.many.contains(&h.id))
                    .map(|h| h.name.as_str())
                    .collect();
                return names.join(", ");
            }
            let path = folder_path(snap, &w.name, self.form.folder);
            let address = self.address.read(cx).text().trim().to_string();
            let proto = protocol_name(self.form.protocol);
            if let Some(base) = &self.base {
                let mut text = if address.is_empty() {
                    format!("{proto} \u{b7} {path}")
                } else {
                    format!("{address} \u{b7} {proto} \u{b7} {path}")
                };
                if let Some(who) = self.data.read(cx).last_changed_by(w.id, base.id.0) {
                    let who = opnterm_sync::server_text(&who);
                    text.push_str(&format!(" \u{b7} last changed by {who}"));
                }
                text
            } else {
                format!("in {path}")
            }
        });
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(20.0))
            .py(px(16.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .size(px(34.0))
                    .rounded(px(8.0))
                    .bg(theme.accent_soft)
                    .text_color(theme.accent)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(match self.target {
                        Target::Folder => {
                            crate::sidebar::folder_glyph(theme.accent).into_any_element()
                        }
                        Target::Many => self.many.len().to_string().into_any_element(),
                        _ => initials.into_any_element(),
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .children(subtitle.map(|t| {
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(t)
                    })),
            )
            .child(
                div()
                    .id("editor-close")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(px(8.0))
                    .text_color(theme.text_muted)
                    .cursor_pointer()
                    .hover(|st| st.bg(theme.bg_input))
                    .child("\u{d7}")
                    .on_click(cx.listener(|this, _, _, cx| this.leave(cx))),
            );

        let searching = !self.search.read(cx).text().trim().is_empty();
        let mut nav = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .w(px(190.0))
            .flex_shrink_0()
            .p(px(12.0))
            .border_r_1()
            .border_color(theme.border)
            .child(div().pb(px(8.0)).child(self.search.clone()));
        for sec in sections_for(self.target, self.form.protocol) {
            let active = self.section == sec && !searching;
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("nav-{}", sec.label())))
                    .flex()
                    .items_center()
                    .h(px(34.0))
                    .px(px(12.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.accent_soft).text_color(theme.accent))
                    .when(!active, |d| {
                        d.text_color(theme.text).hover(|st| st.bg(theme.bg_input))
                    })
                    .child(sec.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sync_form(cx);
                        this.section = sec;
                        this.open_dropdown = None;
                        this.search.update(cx, |f, cx| f.set_text("", cx));
                        cx.notify();
                    })),
            );
        }
        nav = nav.child(div().flex_1()).child(
            div()
                .px(px(12.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(match self.target {
                    Target::Folder => "The hosts inside use these, unless they have their own.",
                    Target::Many => "Only what you change is saved, to each of these hosts.",
                    _ => "A value from the folder follows it. Change it to give this host its own.",
                }),
        );

        let body_key = if searching {
            usize::MAX
        } else {
            Section::ALL
                .iter()
                .position(|x| *x == self.section)
                .unwrap_or(0)
        };
        let body = match self.ctx(cx) {
            None => div().child("The workspace is locked.").into_any_element(),
            Some(ctx) => {
                if searching {
                    let query = self.search.read(cx).text().to_string();
                    self.search_view(&query, &ctx, &theme, cx)
                } else {
                    self.section_view(self.section, &ctx, &theme, cx)
                }
            }
        };

        let test_result: Option<AnyElement> = match &self.test {
            TestState::Idle => None,
            TestState::Running => Some(caption("Testing\u{2026}", &theme).into_any_element()),
            TestState::Ok(ms) => Some(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.success)
                    .child(format!("\u{25cf} Connected in {ms} ms"))
                    .into_any_element(),
            ),
            // The reason is above the buttons, where all of it fits.
            TestState::Failed(_) => Some(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.danger)
                    .child("\u{25cf} Not connected")
                    .into_any_element(),
            ),
        };
        let mut problems = self.errors.clone();
        if let TestState::Failed(e) = &self.test {
            problems.push(e.clone());
        }

        // A console has no connection to test: opening it shows what it does.
        let testable = self.target == Target::Host && self.form.protocol != Protocol::Serial;
        let modal = crate::widgets::backdrop().child(
            div()
                .flex()
                .flex_col()
                .w(panel_size.width)
                .h(panel_size.height)
                .overflow_hidden()
                .bg(theme.bg_sidebar)
                .border_1()
                .border_color(theme.border)
                .rounded(px(14.0))
                .shadow_lg()
                .text_color(theme.text)
                .font_family(theme.ui_font.clone())
                .text_size(theme.ui_size)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    let m = &e.keystroke.modifiers;
                    match e.keystroke.key.as_str() {
                        "escape" => this.leave(cx),
                        "s" if m.secondary(cx) && !m.shift && !m.alt => this.save(cx),
                        "enter" if m.secondary(cx) => this.save_and_connect(cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(header)
                .child(
                    div().flex().flex_row().flex_1().min_h_0().child(nav).child(
                        div()
                            // One scroll position per section (and one for
                            // search results): a new section opens at its top.
                            .id(("editor-body", body_key))
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .px(px(24.0))
                            .pt(px(8.0))
                            .pb(px(24.0))
                            .child(body),
                    ),
                )
                // Outside the scrolling body, so problems are always visible.
                .when(!problems.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .px(px(22.0))
                            .py(px(10.0))
                            .border_t_1()
                            .border_color(theme.border)
                            .children(problems.into_iter().map(|e| error_text(e, &theme))),
                    )
                })
                .child(
                    modal_footer(&theme)
                        .children(testable.then(|| {
                            button(
                                "test",
                                s.get("test_connection", false).to_string(),
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.test != TestState::Running {
                                    this.test_connection(cx);
                                }
                            }))
                        }))
                        .children(test_result)
                        .child(div().flex_1())
                        .child(
                            button(
                                "cancel",
                                s.get("cancel", false).to_string(),
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        )
                        .children((self.target == Target::Host && self.saved.is_some()).then(
                            || {
                                button(
                                    "save-connect",
                                    "Save and connect",
                                    ButtonKind::Secondary,
                                    &theme,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.save_and_connect(cx)))
                            },
                        ))
                        .child(
                            button(
                                "save",
                                s.get("save", false).to_string(),
                                ButtonKind::Primary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        );
        modal.into_any_element()
    }
}

/// Whether Host defaults need writing: the form differs from what the page
/// opened with (not from what is stored now, which another device may have
/// changed).
fn defaults_write_needed(opened: &HostSettings, form: &HostSettings) -> bool {
    opened != form
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_untouched_defaults_page_writes_nothing() {
        let opened = HostSettings::default();
        assert!(!defaults_write_needed(&opened, &opened.clone()));
        let mut edited = opened.clone();
        edited.scrollback = Inheritable::Value(5000);
        assert!(defaults_write_needed(&opened, &edited));
    }

    #[test]
    fn modal_size_is_900_by_640_when_the_window_has_room() {
        let s = modal_size(size(px(1280.0), px(800.0)));
        assert_eq!((s.width, s.height), (px(900.0), px(640.0)));
        // Exactly room for the margins.
        let s = modal_size(size(px(948.0), px(688.0)));
        assert_eq!((s.width, s.height), (px(900.0), px(640.0)));
    }

    #[test]
    fn modal_size_keeps_24_px_from_each_edge_of_a_small_window() {
        let s = modal_size(size(px(800.0), px(500.0)));
        assert_eq!((s.width, s.height), (px(752.0), px(452.0)));
        // Each dimension is clamped on its own.
        let s = modal_size(size(px(2000.0), px(600.0)));
        assert_eq!((s.width, s.height), (px(900.0), px(552.0)));
    }

    #[test]
    fn environment_variables_are_name_equals_value() {
        assert_eq!(
            opnterm_core::forms::parse_env(" LANG=en_US.UTF-8 "),
            Ok(("LANG".into(), "en_US.UTF-8".into()))
        );
        assert_eq!(
            opnterm_core::forms::parse_env("EMPTY="),
            Ok(("EMPTY".into(), String::new()))
        );
        assert!(opnterm_core::forms::parse_env("novalue").is_err());
        assert!(opnterm_core::forms::parse_env("1A=x").is_err());
        assert!(opnterm_core::forms::parse_env("A-B=x").is_err());
        assert!(opnterm_core::forms::parse_env("=x").is_err());
    }

    #[test]
    fn modal_size_never_collapses() {
        let s = modal_size(size(px(100.0), px(100.0)));
        assert!(s.width >= px(320.0) && s.height >= px(320.0));
    }
}
