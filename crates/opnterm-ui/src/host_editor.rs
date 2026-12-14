// SPDX-License-Identifier: GPL-3.0-or-later
//! The host editor (mockups `HostEditor.dc.html` and `HostAdvanced.dc.html`):
//! General, Terminal, Forwarding and Advanced tabs, "Test connection", Save.
//! Form handling lives in `opnterm-state` (`HostForm`, `host_draft`,
//! `forwards`).

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use opnterm_core::algorithms::{AlgKind, AlgorithmPolicy, SshAlgorithm};
use opnterm_core::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use opnterm_core::inherit::{InheritField, source_label};
use opnterm_core::model::{
    Credential, CredentialChoice, DeviceProfile, Host, Inheritable, Protocol, ServerSessions,
    Workspace, WorkspaceKind,
};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_ssh::policy::{UNSUPPORTED_NOTE, is_supported};
use opnterm_state::networks::{network_choices, network_label, network_outcome};
use opnterm_state::{
    AppData, CredentialDraft, CredentialMode, DraftKind, FieldError, ForwardDraft, HostForm,
    ProxyMode, SignInKind, connect_plan, device_choices_in, device_label_in, effective,
    finalize_host, folder_choices, folder_path, inheritable_text, inherited_credential_card,
    inherited_hint, jump_preview, new_folder, parse_font_size, parse_forwards, parse_proxy_command,
    parse_scrollback, preview_host,
};

use crate::connector::ConnectorHandle;
use crate::credentials::CredentialsView;
use crate::dialogs::{ConfirmDialog, Dismissed, NameDialog};
use crate::folder_panel::FolderPanel;
use crate::modal::ModalLayer;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, button, caption, checkbox, dropdown, error_text, field, modal_footer,
    modal_panel, pill, segment, segments, switch, tooltip,
};

mod about;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorTab {
    General,
    About,
    Terminal,
    Forwarding,
    Advanced,
}

/// One row of the Forwarding tab.
struct ForwardFields {
    kind: DraftKind,
    allow_others: bool,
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
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TestState {
    Idle,
    Running,
    Ok,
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
    tab: EditorTab,
    name: Entity<TextField>,
    address: Entity<TextField>,
    port: Entity<TextField>,
    scrollback: Entity<TextField>,
    font_size: Entity<TextField>,
    own_user: Entity<TextField>,
    own_password: Entity<TextField>,
    own_sign_in: SignInKind,
    forwards: Vec<ForwardFields>,
    proxy_mode: ProxyMode,
    proxy_command: Entity<TextField>,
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
    test: TestState,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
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

fn kind_title(k: AlgKind) -> &'static str {
    match k {
        AlgKind::Kex => "Key exchange",
        AlgKind::HostKey => "Host key",
        AlgKind::Cipher => "Ciphers",
        AlgKind::Mac => "MACs",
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
            cx.subscribe(&tag_input, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.take_tag_input(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => cx.notify(),
            }),
        );
        subs.push(cx.subscribe(&notes, |_: &mut Self, _, ev, cx| {
            if *ev == TextFieldEvent::Cancel {
                cx.emit(Dismissed);
            }
        }));
        for f in [
            &sudo,
            &name,
            &address,
            &port,
            &scrollback,
            &font_size,
            &own_user,
            &own_password,
            &proxy_command,
        ] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.save(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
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
        subs.push(cx.observe(&data, |_, _, cx| cx.notify()));
        let forwards = form
            .settings
            .forwards
            .iter()
            .map(|f| Self::forward_fields(&ForwardDraft::from_forward(f), &mut subs, cx))
            .collect();
        HostEditor {
            data,
            modals,
            workspace,
            base,
            own_sign_in: own.as_ref().map_or(SignInKind::Password, |d| d.sign_in),
            form,
            tab: EditorTab::General,
            name,
            address,
            port,
            scrollback,
            font_size,
            own_user,
            own_password,
            forwards,
            proxy_mode,
            proxy_command,
            tag_input,
            notes,
            files_path,
            sudo,
            open_dropdown: None,
            errors: Vec::new(),
            dup_ok: false,
            test: TestState::Idle,
            focus: cx.focus_handle(),
            _subs: subs,
        }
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
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => cx.notify(),
            }));
        }
        ForwardFields {
            kind: d.kind,
            allow_others: d.allow_others,
            listen_port,
            host,
            port,
        }
    }

    fn add_forward(&mut self, cx: &mut Context<Self>) {
        let row = Self::forward_fields(&ForwardDraft::default(), &mut self._subs, cx);
        self.forwards.push(row);
        cx.notify();
    }

    fn workspace<'a>(&self, cx: &'a App) -> Option<(&'a Workspace, &'a WorkspaceSnapshot)> {
        let d = self.data.read(cx);
        Some((d.workspace(self.workspace)?, d.snapshot(self.workspace)?))
    }

    /// Copies the text fields into the form.
    fn sync_form(&mut self, cx: &App) {
        self.form.name = self.name.read(cx).text().to_string();
        self.form.address = self.address.read(cx).text().to_string();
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
        match parse_scrollback(self.scrollback.read(cx).text()) {
            Ok(v) => self.form.settings.scrollback = v,
            Err(_) => errs.push("Scrollback must be a whole number of lines.".into()),
        }
        match parse_font_size(self.font_size.read(cx).text()) {
            Ok(v) => self.form.settings.font_size = v,
            Err(_) => errs.push("Font size must be a number from 6 to 72.".into()),
        }
        match parse_proxy_command(self.proxy_mode, self.proxy_command.read(cx).text()) {
            Ok(v) => self.form.settings.proxy_command = v,
            Err(e) => errs.push(e),
        }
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

    fn save(&mut self, cx: &mut Context<Self>) {
        match self.collect(cx) {
            Ok(host) if self.base.is_none() && !self.dup_ok && self.ask_if_elsewhere(&host, cx) => {
            }
            Ok(host) => {
                let r = self.data.update(cx, |d, cx| {
                    let r = d.save_host(&host);
                    cx.notify();
                    r
                });
                match r {
                    Ok(()) => {
                        crate::level2_dialogs::push_host_scope(&self.data, &host, cx);
                        cx.emit(Dismissed)
                    }
                    Err(e) => self.errors = vec![format!("Could not save: {e}")],
                }
            }
            Err(e) => self.errors = e,
        }
        cx.notify();
    }

    /// A new host that is a machine already in another workspace (#89):
    /// asks first. True when it asked.
    fn ask_if_elsewhere(&mut self, host: &Host, cx: &mut Context<Self>) -> bool {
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
        cx.notify();
        let this = cx.weak_entity();
        ConnectorHandle::test(
            plan,
            cx,
            Box::new(move |result, cx| {
                let _ = this.update(cx, |e, cx| {
                    e.test = match result {
                        Ok(()) => TestState::Ok,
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
        let snap_first = self
            .workspace(cx)
            .and_then(|(_, s)| s.credentials.first().map(|c| c.id));
        self.form.settings.credential = match mode {
            CredentialMode::Inherit => CredentialChoice::Inherit,
            CredentialMode::Saved => match &self.form.settings.credential {
                c @ CredentialChoice::Saved(_) => c.clone(),
                _ => match snap_first {
                    Some(id) => CredentialChoice::Saved(id),
                    // Nothing saved yet: an id that matches nothing, which
                    // Save refuses until one is chosen.
                    None => CredentialChoice::Saved(CredentialId::new()),
                },
            },
            CredentialMode::JustThisHost => match &self.form.settings.credential {
                c @ CredentialChoice::Own(_) => c.clone(),
                _ => CredentialChoice::Own(Box::new(Credential {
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

    // ----- tabs -----

    fn general(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let s = &theme.strings;
        let coming = s.get("coming_later", false).to_string();
        let mut picker = segments(theme).w(px(380.0));
        for p in [
            Protocol::Ssh,
            Protocol::Telnet,
            Protocol::Rdp,
            Protocol::Vnc,
            Protocol::Serial,
        ] {
            let enabled = p.available_in_this_release();
            let seg = segment(
                SharedString::from(format!("proto-{}", protocol_name(p))),
                protocol_name(p),
                self.form.protocol == p,
                enabled,
                theme,
            );
            picker = picker.child(if enabled {
                seg.on_click(cx.listener(move |this, _, _, cx| {
                    this.sync_form(cx);
                    this.form.set_protocol(p);
                    let port = this.form.port.clone();
                    this.port.update(cx, |f, cx| f.set_text(&port, cx));
                    cx.notify();
                }))
            } else {
                seg.tooltip(tooltip(coming.clone()))
            });
        }

        let (ws, snap) = match self.workspace(cx) {
            Some((w, s)) => (w.clone(), s.clone()),
            None => return div().child("The workspace is locked.").into_any_element(),
        };

        // Folder picker.
        let folder_value = folder_path(&snap, &ws.name, self.form.folder);
        let mut folder_items = vec![DropdownItem::new(
            ws.name.clone(),
            self.form.folder.is_none(),
            cx.listener(|this, _, _, cx| {
                this.form.folder = None;
                this.set_dropdown(None, cx);
            }),
        )];
        for (id, path) in folder_choices(&snap) {
            folder_items.push(DropdownItem::new(
                format!("{} \u{203a} {path}", ws.name),
                self.form.folder == Some(id),
                cx.listener(move |this, _, _, cx| {
                    this.form.folder = Some(id);
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        folder_items.push(DropdownItem::new(
            match self.form.folder {
                Some(_) => format!("+ New folder in \u{201c}{folder_value}\u{201d}\u{2026}"),
                None => "+ New folder\u{2026}".to_string(),
            },
            false,
            cx.listener(|this, _, _, cx| this.create_folder(cx)),
        ));
        let folder_dd = dropdown(
            "folder",
            folder_value,
            self.open_dropdown == Some("folder"),
            true,
            folder_items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("folder"), cx)),
            {
                let weak = cx.weak_entity();
                move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
                }
            },
            theme,
        );

        let preview = preview_host(&self.form, self.base.as_ref(), self.workspace);
        let mode = CredentialMode::of(&self.form.settings.credential);
        let mut modes = segments(theme).w(px(420.0));
        for m in CredentialMode::ALL {
            modes = modes.child(
                segment(
                    SharedString::from(format!("cred-{m:?}")),
                    m.label(),
                    mode == m,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_credential_mode(m, cx))),
            );
        }
        let cred_body: AnyElement = match mode {
            CredentialMode::Inherit => {
                let card = inherited_credential_card(&preview, &snap, &ws);
                let folder = card.folder;
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(9.0))
                    .bg(theme.bg_panel)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(card.title),
                            )
                            .child(caption(card.detail, theme)),
                    )
                    .children(folder.map(|f| {
                        button("edit-folder", "Edit folder", ButtonKind::Ghost, theme)
                            .text_size(px(12.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                FolderPanel::show(
                                    this.data.clone(),
                                    this.modals.clone(),
                                    this.workspace,
                                    f,
                                    cx,
                                );
                            }))
                    }))
                    .into_any_element()
            }
            CredentialMode::Saved => {
                let current = match &self.form.settings.credential {
                    CredentialChoice::Saved(id) => Some(*id),
                    _ => None,
                };
                let value = current
                    .and_then(|id| snap.credentials.iter().find(|c| c.id == id))
                    .map_or("Choose a credential".to_string(), |c| c.name.clone());
                let items = snap
                    .credentials
                    .iter()
                    .map(|c| {
                        let id = c.id;
                        DropdownItem::new(
                            format!("{} \u{b7} {}", c.name, opnterm_state::signs_in_with(c)),
                            current == Some(id),
                            cx.listener(move |this, _, _, cx| {
                                this.form.settings.credential = CredentialChoice::Saved(id);
                                this.set_dropdown(None, cx);
                            }),
                        )
                    })
                    .collect();
                let weak = cx.weak_entity();
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(dropdown(
                        "saved-cred",
                        value,
                        self.open_dropdown == Some("saved-cred"),
                        !snap.credentials.is_empty(),
                        items,
                        cx.listener(|this, _, _, cx| this.set_dropdown(Some("saved-cred"), cx)),
                        move |_, cx| {
                            let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
                        },
                        theme,
                    )))
                    .child(
                        button(
                            "manage-creds",
                            format!("{}\u{2026}", s.get("credentials", false)),
                            ButtonKind::Secondary,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let (data, modals, w) =
                                (this.data.clone(), this.modals.clone(), this.workspace);
                            let view =
                                cx.new(|cx| CredentialsView::new(data, modals.clone(), w, cx));
                            this.modals.update(cx, |m, cx| m.show(view, cx));
                        })),
                    )
                    .into_any_element()
            }
            CredentialMode::JustThisHost => {
                let mut kinds = segments(theme).w(px(300.0));
                for k in [SignInKind::Password, SignInKind::AskEveryTime] {
                    kinds = kinds.child(
                        segment(
                            SharedString::from(format!("own-{k:?}")),
                            k.label(),
                            self.own_sign_in == k,
                            true,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.own_sign_in = k;
                            cx.notify();
                        })),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(kinds)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.0))
                            .child(div().flex_1().child(field(
                                "Username",
                                self.own_user.clone(),
                                theme,
                            )))
                            .when(self.own_sign_in == SignInKind::Password, |d| {
                                d.child(div().flex_1().child(field(
                                    "Password",
                                    self.own_password.clone(),
                                    theme,
                                )))
                            }),
                    )
                    .into_any_element()
            }
        };

        // Device type and route.
        let profiles = crate::Profiles::lib(cx);
        let e = effective(&preview, &snap, &ws);
        let inherit_device = format!(
            "Inherit \u{2014} {} ({})",
            device_label_in(&profiles, &e.device_profile.value),
            source_label(&e.device_profile.source, &snap.folders)
        );
        let device_value = match &self.form.settings.device_profile {
            Inheritable::Inherit => inherit_device.clone(),
            Inheritable::Value(d) => device_label_in(&profiles, d),
        };
        let mut device_items = vec![DropdownItem::new(
            inherit_device,
            matches!(self.form.settings.device_profile, Inheritable::Inherit),
            cx.listener(|this, _, _, cx| {
                this.form.settings.device_profile = Inheritable::Inherit;
                this.set_dropdown(None, cx);
            }),
        )];
        for d in device_choices_in(&profiles) {
            let selected = self.form.settings.device_profile == Inheritable::Value(d.clone());
            let label = device_label_in(&profiles, &d);
            device_items.push(DropdownItem::new(
                label,
                selected,
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.device_profile =
                        Inheritable::<DeviceProfile>::Value(d.clone());
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        let device_dd = dropdown(
            "device",
            device_value,
            self.open_dropdown == Some("device"),
            true,
            device_items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("device"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        );
        let sudo = self.sudo_row(theme, cx);
        let needs_server = s.get("needs_server", false).to_string();
        let route = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .h(px(34.0))
            .child(switch("route", false, false, theme).tooltip(tooltip(needs_server.clone())))
            .child(
                div()
                    .text_color(theme.text_muted)
                    .child("Route through a server"),
            )
            .child(caption(format!("({needs_server})"), theme));

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(caption("Protocol", theme))
                    .child(picker)
                    .child(caption(format!("RDP, VNC and Serial: {coming}"), theme)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .child(field("Name", self.name.clone(), theme)),
                    )
                    .child(div().flex_1().child(field("Folder", folder_dd, theme))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_grow_1()
                            .flex_basis(gpui::relative(0.75))
                            .min_w_0()
                            .child(field("Address", self.address.clone(), theme)),
                    )
                    .child(
                        div()
                            .w(px(120.0))
                            .child(field("Port", self.port.clone(), theme)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(caption("Credential", theme))
                    .child(modes)
                    .child(cred_body),
            )
            .children(sudo)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .child(div().flex_1().child(field(
                        "Device type (highlighting)",
                        device_dd,
                        theme,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .child(field("Connection route", route, theme)),
                    ),
            )
            .into_any_element()
    }

    fn terminal(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some((ws, snap)) = self.workspace(cx).map(|(w, s)| (w.clone(), s.clone())) else {
            return div().into_any_element();
        };
        let preview = preview_host(&self.form, self.base.as_ref(), self.workspace);
        let e = effective(&preview, &snap, &ws);
        let hint = |field: InheritField| {
            let mut h = preview.clone();
            opnterm_core::inherit::clear_override(&mut h, field);
            inherited_hint(&h, field, &snap.folders, &ws, &snap.credentials)
        };
        // Placeholders show what an empty field inherits.
        let mut inherit_e = preview.clone();
        inherit_e.settings.scrollback = Inheritable::Inherit;
        inherit_e.settings.font_size = Inheritable::Inherit;
        inherit_e.settings.log_session = Inheritable::Inherit;
        inherit_e.settings.tmux = Inheritable::Inherit;
        inherit_e.settings.sudo_autofill = Inheritable::Inherit;
        inherit_e.settings.metrics = Inheritable::Inherit;
        let ie = effective(&inherit_e, &snap, &ws);
        let sb_hint = format!(
            "{} lines \u{2014} {}",
            ie.scrollback.value,
            hint(InheritField::Scrollback)
        );
        let fs_hint = if ie.font_size.source == opnterm_core::inherit::Source::App {
            format!("Skin default \u{2014} {}", hint(InheritField::FontSize))
        } else {
            format!(
                "{} pt \u{2014} {}",
                ie.font_size.value,
                hint(InheritField::FontSize)
            )
        };
        self.scrollback
            .update(cx, |f, cx| f.set_placeholder(sb_hint, cx));
        self.font_size
            .update(cx, |f, cx| f.set_placeholder(fs_hint, cx));

        let log = &self.form.settings.log_session;
        let log_inherit = format!(
            "Inherit ({}, {})",
            if ie.log_session.value { "on" } else { "off" },
            hint(InheritField::LogSession)
        );
        let mut log_seg = segments(theme).w(px(460.0));
        for (i, (label, value)) in [
            (log_inherit, Inheritable::Inherit),
            ("On".to_string(), Inheritable::Value(true)),
            ("Off".to_string(), Inheritable::Value(false)),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = *log == value;
            log_seg = log_seg.child(segment(("log", i), label, selected, true, theme).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.log_session = value.clone();
                    cx.notify();
                }),
            ));
        }
        let tmux = &self.form.settings.tmux;
        let tmux_inherit = format!(
            "Inherit ({}, {})",
            if ie.tmux.value { "on" } else { "off" },
            hint(InheritField::Tmux)
        );
        let mut tmux_seg = segments(theme).w(px(460.0));
        for (i, (label, value)) in [
            (tmux_inherit, Inheritable::Inherit),
            ("On".to_string(), Inheritable::Value(true)),
            ("Off".to_string(), Inheritable::Value(false)),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = *tmux == value;
            tmux_seg = tmux_seg.child(segment(("tmux", i), label, selected, true, theme).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.tmux = value.clone();
                    cx.notify();
                }),
            ));
        }
        let sudo = &self.form.settings.sudo_autofill;
        let sudo_inherit = format!(
            "Inherit ({}, {})",
            if ie.sudo_autofill.value { "on" } else { "off" },
            hint(InheritField::SudoAutofill)
        );
        let mut sudo_seg = segments(theme).w(px(460.0));
        for (i, (label, value)) in [
            (sudo_inherit, Inheritable::Inherit),
            ("On".to_string(), Inheritable::Value(true)),
            ("Off".to_string(), Inheritable::Value(false)),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = *sudo == value;
            sudo_seg = sudo_seg.child(segment(("sudo", i), label, selected, true, theme).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.sudo_autofill = value.clone();
                    cx.notify();
                }),
            ));
        }
        let _ = e;
        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .child(div().flex_1().child(field(
                        "Scrollback (lines)",
                        self.scrollback.clone(),
                        theme,
                    )))
                    .child(div().flex_1().child(field(
                        "Font size (pt)",
                        self.font_size.clone(),
                        theme,
                    ))),
            )
            .child(caption("Leave a field empty to inherit it.", theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(caption("Session logging", theme))
                    .child(log_seg)
                    .child(caption("Logs go to ~/OpnTerm Logs, as plain text.", theme))
                    .child(div().h(px(10.0)))
                    .child(caption("Start in tmux (SSH)", theme))
                    .child(tmux_seg)
                    .child(caption(
                        "Each tab attaches to its own tmux session, or makes one, so programs keep running after a disconnect and Reconnect brings you back. Without tmux on the server you get the normal shell. GNU screen is not supported.",
                        theme,
                    ))
                    .child(div().h(px(10.0)))
                    .child(caption("Fill sudo password (SSH)", theme))
                    .child(sudo_seg)
                    .child(caption(
                        "When sudo asks for a password, the terminal offers the password this host signs in with: press Enter to fill it, Esc to type it yourself. Only for hosts that sign in with a password.",
                        theme,
                    ))
            )
            .into_any_element()
    }

    fn forwarding(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.form.protocol != Protocol::Ssh && self.forwards.is_empty() {
            return div()
                .text_color(theme.text_muted)
                .child("Port forwarding applies to SSH hosts.")
                .into_any_element();
        }
        let mut col = div().flex().flex_col().gap(px(12.0)).child(caption(
            "Forwards start when a terminal tab to this host connects and stop when it \
             closes, or run as a tunnel without a tab (the host\u{2019}s menu in the sidebar: \
             Start tunnels). Local and SOCKS forwards listen on this computer only \
             (127.0.0.1), and remote forwards on the server only, unless you allow other \
             computers.",
            theme,
        ));
        if self.form.protocol != Protocol::Ssh {
            col = col.child(error_text(
                "These forwards only run for SSH hosts. Change the protocol to SSH or remove them.",
                theme,
            ));
        }
        for (i, f) in self.forwards.iter().enumerate() {
            let mut kind = segments(theme).w(px(285.0));
            for (j, (label, k)) in [
                ("Local (-L)", DraftKind::Local),
                ("SOCKS (-D)", DraftKind::Socks),
                ("Remote (-R)", DraftKind::Remote),
            ]
            .into_iter()
            .enumerate()
            {
                kind = kind.child(
                    segment(("fwd-kind", i * 3 + j), label, f.kind == k, true, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.forwards.get_mut(i) {
                                f.kind = k;
                                if k == DraftKind::Socks {
                                    f.allow_others = false;
                                }
                            }
                            cx.notify();
                        }),
                    ),
                );
            }
            let remote = f.kind == DraftKind::Remote;
            let first = div()
                .flex()
                .flex_row()
                .items_end()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(caption("Type", theme))
                        .child(kind),
                )
                .child(div().w(px(140.0)).child(field(
                    if remote {
                        "Port on the server"
                    } else {
                        "Port on this computer"
                    },
                    f.listen_port.clone(),
                    theme,
                )))
                .child(div().flex_1())
                .child(
                    button(("fwd-remove", i), "Remove", ButtonKind::Ghost, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if i < this.forwards.len() {
                                this.forwards.remove(i);
                            }
                            cx.notify();
                        }),
                    ),
                );
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(9.0))
                .bg(theme.bg_panel)
                .border_1()
                .border_color(if f.allow_others && f.kind != DraftKind::Socks {
                    theme.warning
                } else {
                    theme.border
                })
                .child(first);
            if f.kind == DraftKind::Socks {
                let port = f.listen_port.read(cx).text().trim().to_string();
                let port = if port.is_empty() {
                    "PORT".to_string()
                } else {
                    port
                };
                card = card.child(caption(
                    format!(
                        "A SOCKS5 proxy at 127.0.0.1:{port}. Programs set to use it reach \
                         whatever the server can reach, and the server looks up the names. It \
                         only listens on this computer."
                    ),
                    theme,
                ));
            } else {
                card = card
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.0))
                            .child(div().flex_1().child(field(
                                if remote {
                                    "Destination host (as this computer sees it)"
                                } else {
                                    "Destination host (as the server sees it)"
                                },
                                f.host.clone(),
                                theme,
                            )))
                            .child(
                                div()
                                    .w(px(100.0))
                                    .child(field("Port", f.port.clone(), theme)),
                            ),
                    )
                    .child(
                        checkbox(
                            ("fwd-others", i),
                            f.allow_others,
                            true,
                            div().child("Allow other computers to connect"),
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.forwards.get_mut(i) {
                                f.allow_others = !f.allow_others;
                            }
                            cx.notify();
                        })),
                    )
                    .when(remote, |d| {
                        d.child(caption(
                            "Connections to this port on the server come back to this \
                             computer, which connects to the destination (localhost is this \
                             computer).",
                            theme,
                        ))
                    })
                    .when(f.allow_others && !remote, |d| {
                        d.child(div().text_size(px(12.0)).text_color(theme.warning).child(
                            "\u{26a0} Listens on every network this computer is on: \
                                     anyone who can reach it can use this forward, with no \
                                     sign-in (like OpenSSH\u{2019}s GatewayPorts).",
                        ))
                    })
                    .when(f.allow_others && remote, |d| {
                        d.child(div().text_size(px(12.0)).text_color(theme.warning).child(
                            "\u{26a0} Listens on every network the server is on: anyone who \
                                     can reach the server can use this forward, with no \
                                     sign-in. The server must allow it (GatewayPorts \
                                     clientspecified); otherwise it listens on the server only.",
                        ))
                    });
            }
            col = col.child(card);
        }
        col = col.child(
            div().flex().flex_row().child(
                button("fwd-add", "Add forward", ButtonKind::Secondary, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.add_forward(cx))),
            ),
        );
        if !self.forwards.is_empty() && self.form.protocol == Protocol::Ssh {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        checkbox(
                            "fwd-autostart",
                            self.form.settings.start_tunnels,
                            true,
                            div().child("Start as a tunnel when OpnTerm opens"),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.form.settings.start_tunnels = !this.form.settings.start_tunnels;
                            cx.notify();
                        })),
                    )
                    .child(caption(
                        "It starts once the vault is unlocked and reconnects by itself when \
                         the connection drops. Importing a host always turns this off.",
                        theme,
                    )),
            );
        }
        col.into_any_element()
    }

    fn advanced(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some((ws, snap)) = self.workspace(cx).map(|(w, s)| (w.clone(), s.clone())) else {
            return div().into_any_element();
        };
        let metrics = self.metrics_section(&ws, &snap, theme, cx);
        let server = self.server_sessions_section(&ws, &snap, theme, cx);
        let through = self.connect_through(&ws, &snap, theme, cx);
        let network = self.network_section(&ws, &snap, theme, cx);
        let proxy = self.proxy_command_section(&ws, &snap, theme, cx);
        let rest = if self.form.protocol == Protocol::Ssh {
            self.algorithms(&ws, &snap, theme, cx)
        } else {
            div()
                .text_color(theme.text_muted)
                .child("Algorithm settings apply to SSH hosts.")
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(metrics)
            .children(server)
            .child(through)
            .child(network)
            .child(proxy)
            .child(rest)
            .into_any_element()
    }

    /// "Collect metrics" (Dashboard): inherited from the folder and the
    /// workspace unless set here. Off stops every sign-in for metrics.
    fn metrics_section(
        &mut self,
        ws: &Workspace,
        snap: &WorkspaceSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut preview = preview_host(&self.form, self.base.as_ref(), self.workspace);
        preview.settings.metrics = Inheritable::Inherit;
        let ie = effective(&preview, snap, ws);
        let hint = inherited_hint(
            &preview,
            InheritField::Metrics,
            &snap.folders,
            ws,
            &snap.credentials,
        );
        let inherit_label = format!(
            "Inherit ({}, {})",
            if ie.metrics.value { "on" } else { "off" },
            hint
        );
        let current = self.form.settings.metrics.clone();
        let mut seg = segments(theme).w(px(460.0));
        for (i, (label, value)) in [
            (inherit_label, Inheritable::Inherit),
            ("On".to_string(), Inheritable::Value(true)),
            ("Off".to_string(), Inheritable::Value(false)),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = current == value;
            seg = seg.child(
                segment(("metrics", i), label, selected, true, theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.form.settings.metrics = value.clone();
                        cx.notify();
                    },
                )),
            );
        }
        let note = if self.form.protocol == Protocol::Ssh {
            "The Dashboard signs in with this host\u{2019}s saved credential (never asking) and reads CPU, memory, disk and Docker once a minute. Off: up/down only."
        } else {
            "Metrics apply to SSH hosts; this host gets up/down only."
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(caption("Collect metrics (Dashboard)", theme))
            .child(seg)
            .child(caption(note, theme))
            .into_any_element()
    }

    /// "Server sessions" (server workspaces only): whether the OpnTerm
    /// server may connect to this host by itself. Turning it on asks first.
    fn server_sessions_section(
        &mut self,
        ws: &Workspace,
        snap: &WorkspaceSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !matches!(ws.kind, WorkspaceKind::Server { .. }) {
            return None;
        }
        let mut preview = preview_host(&self.form, self.base.as_ref(), self.workspace);
        preview.settings.server_sessions = Inheritable::Inherit;
        let inherited = effective(&preview, snap, ws).server_sessions.value;
        let hint = inherited_hint(
            &preview,
            InheritField::ServerSessions,
            &snap.folders,
            ws,
            &snap.credentials,
        );
        let current = self.form.settings.server_sessions.clone();
        let now = match &current {
            Inheritable::Inherit => inherited,
            Inheritable::Value(v) => *v,
        };
        let automatic = now.is_on().then(|| self.automatic_row(theme, cx));
        let mut seg = segments(theme).w(px(620.0));
        for (i, (label, value)) in [
            (
                format!("Inherit ({}, {hint})", inherited.label()),
                Inheritable::Inherit,
            ),
            ("Off".to_string(), Inheritable::Value(ServerSessions::Off)),
            (
                ServerSessions::PerSession.label().to_string(),
                Inheritable::Value(ServerSessions::PerSession),
            ),
            (
                ServerSessions::Stored.label().to_string(),
                Inheritable::Value(ServerSessions::Stored),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = current == value;
            seg = seg.child(
                segment(("server-sessions", i), label, selected, true, theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.choose_server_sessions(value.clone(), inherited, cx)
                    }),
                ),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(caption("Server sessions", theme))
                .child(seg)
                .child(caption(now.explanation(), theme))
                .children(automatic)
                .into_any_element(),
        )
    }

    /// Sets the server-sessions choice; one that hands the server more than
    /// before asks first.
    fn choose_server_sessions(
        &mut self,
        value: Inheritable<ServerSessions>,
        inherited: ServerSessions,
        cx: &mut Context<Self>,
    ) {
        let before = match &self.form.settings.server_sessions {
            Inheritable::Inherit => inherited,
            Inheritable::Value(v) => *v,
        };
        let after = match &value {
            Inheritable::Inherit => inherited,
            Inheritable::Value(v) => *v,
        };
        let more = after.hands_over_more(before);
        let Some((title, body, action)) = after.confirmation(false).filter(|_| more) else {
            self.form.settings.server_sessions = value;
            cx.notify();
            return;
        };
        let editor = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                body,
                action,
                move |cx| {
                    let value = value.clone();
                    let _ = editor.update(cx, |this, cx| {
                        this.form.settings.server_sessions = value;
                        cx.notify();
                    });
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// "Proxy command": a command on this computer that carries the
    /// connection (like ProxyCommand), inherited from the folder unless set
    /// here.
    fn proxy_command_section(
        &mut self,
        ws: &Workspace,
        snap: &WorkspaceSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut preview = preview_host(&self.form, self.base.as_ref(), self.workspace);
        preview.settings.proxy_command = Inheritable::Inherit;
        let ie = effective(&preview, snap, ws);
        let inherited = match &ie.proxy_command.value {
            Some(c) => c.clone(),
            None => "none".to_string(),
        };
        let mut modes = segments(theme).w(px(300.0));
        for (j, (label, mode)) in [
            ("Inherit", ProxyMode::Inherit),
            ("None", ProxyMode::Off),
            ("Command", ProxyMode::Command),
        ]
        .into_iter()
        .enumerate()
        {
            modes = modes.child(
                segment(
                    ("proxy-mode", j),
                    label,
                    self.proxy_mode == mode,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.proxy_mode = mode;
                    this.test = TestState::Idle;
                    cx.notify();
                })),
            );
        }
        // A host reached through a jump host does not use its own command.
        let through_jump = jump_preview(
            &preview_host(&self.form, self.base.as_ref(), self.workspace),
            snap,
            ws,
        )
        .is_ok_and(|v| !v.is_empty());
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Proxy command"),
            )
            .child(caption(
                "Reach this host through a command run on this computer, whose input and \
                 output carry the connection (like ProxyCommand). %h is the address, %p the \
                 port and %r the user name. A command runs only after you approve it on this \
                 computer.",
                theme,
            ))
            .child(modes);
        col = match self.proxy_mode {
            ProxyMode::Inherit => col.child(caption(
                format!(
                    "Inherit: {inherited} ({})",
                    source_label(&ie.proxy_command.source, &snap.folders)
                ),
                theme,
            )),
            ProxyMode::Off => col,
            ProxyMode::Command => col.child(self.proxy_command.clone()),
        };
        let uses_one = match self.proxy_mode {
            ProxyMode::Inherit => ie.proxy_command.value.is_some(),
            ProxyMode::Off => false,
            ProxyMode::Command => true,
        };
        if uses_one && through_jump {
            col = col.child(caption(
                "Not used while this host connects through a jump host: the first jump host \
                 uses its own proxy command instead.",
                theme,
            ));
        }
        col.into_any_element()
    }

    /// "Connect through": a jump host, or a direct connection, inherited
    /// from the folder unless set here.
    fn connect_through(
        &mut self,
        ws: &Workspace,
        snap: &WorkspaceSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let preview = preview_host(&self.form, self.base.as_ref(), self.workspace);
        let me = preview.id;
        let mut inherited = preview.clone();
        inherited.settings.jump_host = Inheritable::Inherit;
        let ie = effective(&inherited, snap, ws);
        let name_of = |id: Option<HostId>| -> String {
            match id {
                Some(id) if id != me => snap
                    .hosts
                    .iter()
                    .find(|h| h.id == id)
                    .map_or_else(|| "a deleted host".to_string(), |h| h.name.clone()),
                _ => "direct connection".to_string(),
            }
        };
        let inherit_label = format!(
            "Inherit: {} ({})",
            name_of(ie.jump_host.value),
            source_label(&ie.jump_host.source, &snap.folders)
        );
        let value = match &self.form.settings.jump_host {
            Inheritable::Inherit => inherit_label.clone(),
            Inheritable::Value(None) => "Direct connection".to_string(),
            Inheritable::Value(Some(id)) => name_of(Some(*id)),
        };
        let mut items = vec![
            DropdownItem::new(
                inherit_label,
                self.form.settings.jump_host == Inheritable::Inherit,
                cx.listener(|this, _, _, cx| {
                    this.form.settings.jump_host = Inheritable::Inherit;
                    this.test = TestState::Idle;
                    this.set_dropdown(None, cx);
                }),
            ),
            DropdownItem::new(
                "Direct connection",
                self.form.settings.jump_host == Inheritable::Value(None),
                cx.listener(|this, _, _, cx| {
                    this.form.settings.jump_host = Inheritable::Value(None);
                    this.test = TestState::Idle;
                    this.set_dropdown(None, cx);
                }),
            ),
        ];
        let mut hosts: Vec<&Host> = snap
            .hosts
            .iter()
            .filter(|h| h.protocol == Protocol::Ssh && h.id != me)
            .collect();
        hosts.sort_by_key(|h| h.name.to_lowercase());
        for h in hosts {
            let id = h.id;
            items.push(DropdownItem::new(
                h.name.clone(),
                self.form.settings.jump_host == Inheritable::Value(Some(id)),
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.jump_host = Inheritable::Value(Some(id));
                    this.test = TestState::Idle;
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        let dd = dropdown(
            "jump-host",
            value,
            self.open_dropdown == Some("jump-host"),
            true,
            items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("jump-host"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        );
        let has_first = match &self.form.settings.jump_host {
            Inheritable::Value(v) => v.is_some(),
            Inheritable::Inherit => ie.jump_host.value.is_some_and(|id| id != me),
        };
        let then = self.then_through(snap, has_first, theme, cx);
        let outcome = match jump_preview(&preview, snap, ws) {
            Ok(v) if v.is_empty() => caption("Connects directly.", theme),
            Ok(v) => caption(format!("Connects through {}.", v.join(", then ")), theme),
            Err(e) => error_text(format!("Cannot connect this way: {e}."), theme),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Connect through"),
            )
            .child(caption(
                "Reach this host through another saved SSH host (a jump host or bastion, \
                 like ProxyJump). Each host on the way signs in with its own credential. \
                 Set it on a folder to apply it to every host inside.",
                theme,
            ))
            .child(dd)
            .children(then)
            .child(outcome)
            .into_any_element()
    }

    /// "Network": a WireGuard network the first connection goes through,
    /// inherited from the folder or the workspace unless set here.
    fn network_section(
        &mut self,
        ws: &Workspace,
        snap: &WorkspaceSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let preview = preview_host(&self.form, self.base.as_ref(), self.workspace);
        let mut inherited = preview.clone();
        inherited.settings.network = Inheritable::Inherit;
        let ie = effective(&inherited, snap, ws);
        let inherit_label = format!(
            "Inherit: {} ({})",
            network_label(ie.network.value, &snap.networks),
            source_label(&ie.network.source, &snap.folders)
        );
        let value = match &self.form.settings.network {
            Inheritable::Inherit => inherit_label.clone(),
            Inheritable::Value(id) => network_label(*id, &snap.networks),
        };
        let mut items = vec![DropdownItem::new(
            inherit_label,
            self.form.settings.network == Inheritable::Inherit,
            cx.listener(|this, _, _, cx| {
                this.form.settings.network = Inheritable::Inherit;
                this.test = TestState::Idle;
                this.set_dropdown(None, cx);
            }),
        )];
        for (label, id) in network_choices(&snap.networks) {
            items.push(DropdownItem::new(
                label,
                self.form.settings.network == Inheritable::Value(id),
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.network = Inheritable::Value(id);
                    this.test = TestState::Idle;
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        let dd = dropdown(
            "network",
            value,
            self.open_dropdown == Some("network"),
            true,
            items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("network"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        );
        let outcome = network_outcome(&effective(&preview, snap, ws), &snap.networks);
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Network"),
            )
            .child(caption(
                "Reach this host through one of your WireGuard networks (Settings, \
                 Networks), such as your home network while away.",
                theme,
            ))
            .child(dd)
            .child(caption(outcome, theme))
            .into_any_element()
    }

    /// The SSH algorithm settings.
    fn algorithms(
        &mut self,
        ws: &Workspace,
        snap: &WorkspaceSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ws, snap) = (ws.clone(), snap.clone());
        let mut inherited = preview_host(&self.form, self.base.as_ref(), self.workspace);
        inherited.settings.algorithms = Inheritable::Inherit;
        let ie = effective(&inherited, &snap, &ws);
        let overriding = matches!(self.form.settings.algorithms, Inheritable::Value(_));
        let policy: AlgorithmPolicy = match &self.form.settings.algorithms {
            Inheritable::Value(p) => p.clone(),
            Inheritable::Inherit => ie.algorithms.value.clone(),
        };
        let from = source_label(&ie.algorithms.source, &snap.folders);

        let legacy_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(14.0))
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(9.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(if policy.legacy_enabled { theme.warning } else { theme.border })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Allow legacy algorithms"))
                    .child(caption(
                        "For old switches and routers that can\u{2019}t speak modern SSH. Less secure, \
                         so only turn it on for hosts that need it.",
                        theme,
                    )),
            )
            .child({
                let sw = switch("legacy", policy.legacy_enabled, overriding, theme);
                if overriding {
                    sw.on_click(cx.listener(|this, _, _, cx| {
                        if let Inheritable::Value(p) = &mut this.form.settings.algorithms {
                            p.legacy_enabled = !p.legacy_enabled;
                            if p.legacy_enabled {
                                // Turning legacy on enables the legacy set.
                                p.enabled.extend(SshAlgorithm::ALL.into_iter().filter(|a| a.is_legacy()));
                            }
                        }
                        this.test = TestState::Idle;
                        cx.notify();
                    }))
                } else {
                    sw
                }
            });

        // Two rows of two groups: the wire names are too long for four columns.
        let mut groups = div().flex().flex_row().flex_wrap().gap_y(px(14.0));
        for kind in [
            AlgKind::Kex,
            AlgKind::HostKey,
            AlgKind::Cipher,
            AlgKind::Mac,
        ] {
            let mut col = div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .w(gpui::relative(0.5))
                .min_w_0()
                .pr(px(12.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child(kind_title(kind).to_uppercase()),
                );
            for alg in SshAlgorithm::ALL.into_iter().filter(|a| a.kind() == kind) {
                let supported = is_supported(alg);
                let enabled =
                    overriding && supported && (!alg.is_legacy() || policy.legacy_enabled);
                let checked =
                    policy.enabled.contains(&alg) && (!alg.is_legacy() || policy.legacy_enabled);
                let label = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0))
                    .min_w_0()
                    .child(
                        div()
                            .font_family(theme.mono_font.clone())
                            .text_size(px(11.5))
                            .child(alg.name().trim_end_matches("@openssh.com")),
                    )
                    .when(alg.is_legacy(), |d| {
                        d.child(pill("legacy", theme.warning, theme))
                    })
                    .when(!supported, |d| d.child(caption(UNSUPPORTED_NOTE, theme)));
                let cb = checkbox(
                    SharedString::from(format!("alg-{}", alg.name())),
                    checked,
                    enabled,
                    label,
                    theme,
                );
                col = col.child(if enabled {
                    cb.on_click(cx.listener(move |this, _, _, cx| {
                        if let Inheritable::Value(p) = &mut this.form.settings.algorithms
                            && !p.enabled.remove(&alg)
                        {
                            p.enabled.insert(alg);
                        }
                        this.test = TestState::Idle;
                        cx.notify();
                    }))
                } else if !supported {
                    cb.tooltip(tooltip(UNSUPPORTED_NOTE))
                } else {
                    cb
                });
            }
            groups = groups.child(col);
        }

        let footer_note = if overriding {
            "Set on this host. Turn the switch off to inherit again.".to_string()
        } else {
            format!("Inherited: {from}. Every host that inherits gets these settings.")
        };
        let override_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(caption(footer_note, theme))
            .child(div().flex_1())
            .child(caption("Override for this host", theme))
            .child(
                switch("alg-override", overriding, true, theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.form.settings.algorithms = match &this.form.settings.algorithms {
                            Inheritable::Inherit => Inheritable::Value(policy.clone()),
                            Inheritable::Value(_) => Inheritable::Inherit,
                        };
                        this.test = TestState::Idle;
                        cx.notify();
                    },
                )),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(legacy_row)
            .child(groups)
            .child(override_row)
            .into_any_element()
    }
}

impl Render for HostEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = theme.strings.clone();
        let title = match &self.base {
            Some(h) => h.name.clone(),
            None => s.get("new_host", false).to_string(),
        };
        let subtitle = self.workspace(cx).map(|(w, snap)| {
            let path = folder_path(snap, &w.name, self.form.folder);
            if self.base.is_some() {
                format!("{} \u{b7} {path}", protocol_name(self.form.protocol))
            } else {
                format!("in {path}")
            }
        });
        let mut tabs = div()
            .flex()
            .flex_row()
            .gap(px(4.0))
            .px(px(22.0))
            .pt(px(12.0))
            .border_b_1()
            .border_color(theme.border);
        for (t, label) in [
            (EditorTab::General, "General"),
            (EditorTab::About, "About"),
            (EditorTab::Terminal, "Terminal"),
            (EditorTab::Forwarding, "Forwarding"),
            (EditorTab::Advanced, "Advanced"),
        ] {
            let active = self.tab == t;
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!("tab-{label}")))
                    .px(px(10.0))
                    .py(px(8.0))
                    .border_b_2()
                    .border_color(if active {
                        theme.accent
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(if active { theme.text } else { theme.text_muted })
                    .when(active, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sync_form(cx);
                        this.tab = t;
                        this.open_dropdown = None;
                        cx.notify();
                    })),
            );
        }
        let body = match self.tab {
            EditorTab::General => self.general(&theme, cx),
            EditorTab::About => self.about_tab(&theme, cx),
            EditorTab::Terminal => self.terminal(&theme, cx),
            EditorTab::Forwarding => self.forwarding(&theme, cx),
            EditorTab::Advanced => self.advanced(&theme, cx),
        };
        let test_result: Option<AnyElement> = match &self.test {
            TestState::Idle => None,
            TestState::Running => Some(caption("Testing\u{2026}", &theme).into_any_element()),
            TestState::Ok => Some(
                div()
                    .text_color(theme.success)
                    .child("\u{2713} Connected")
                    .into_any_element(),
            ),
            TestState::Failed(e) => Some(
                div()
                    .max_w(px(300.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(theme.danger)
                    .child(format!("\u{2717} {e}"))
                    .into_any_element(),
            ),
        };
        let save_label = if self.base.is_some() {
            s.get("save", false).to_string()
        } else {
            "Save host".to_string()
        };

        crate::widgets::backdrop().child(
            modal_panel(640.0, &theme)
                .max_h(crate::widgets::modal_room(window))
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.emit(Dismissed);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .px(px(22.0))
                        .pt(px(18.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .children(subtitle.map(|t| {
                            div()
                                .ml(px(10.0))
                                .text_size(px(12.0))
                                .text_color(theme.text_muted)
                                .child(t)
                        })),
                )
                .child(tabs)
                .child(
                    div()
                        .id("editor-body")
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .px(px(22.0))
                        .py(px(18.0))
                        // Fixed height: switching tabs must not move the dialog.
                        // In a short window it shrinks (and scrolls) so the
                        // footer stays visible.
                        .h(px(500.0))
                        .flex_shrink(1.0)
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(body),
                )
                // Outside the scrolling body, so problems are always visible.
                .when(!self.errors.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .px(px(22.0))
                            .py(px(10.0))
                            .border_t_1()
                            .border_color(theme.border)
                            .children(self.errors.iter().map(|e| error_text(e.clone(), &theme))),
                    )
                })
                .child(
                    modal_footer(&theme)
                        .child(
                            button(
                                "test",
                                s.get("test_connection", false).to_string(),
                                ButtonKind::Ghost,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.test != TestState::Running {
                                    this.test_connection(cx);
                                }
                            })),
                        )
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
                        .child(
                            button("save", save_label, ButtonKind::Primary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}
