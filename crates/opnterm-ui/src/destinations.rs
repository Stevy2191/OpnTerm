// SPDX-License-Identifier: GPL-3.0-or-later
//! Backup destinations (#21) in the app: Settings > Destinations, the
//! editor, and saving files to one (Send and save output, a run's files).
//!
//! SFTP and SMB destinations are in the workspace's vault and sync; folder
//! destinations are kept in this computer's settings. Saving signs in with
//! saved credentials only (the host's for SFTP, unknown host keys refused;
//! the chosen credential for SMB) and runs on the async runtime.

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, px,
};
use opnterm_connect::dest::{Access, open};
use opnterm_connect::{NeverPrompt, Target};
use opnterm_core::destinations::{
    DEFAULT_PATTERN, Destination, Keep, Place, Saved, check, new_destination, parse_smb_url,
    sample_vars,
};
use opnterm_core::ids::{CredentialId, DestinationId, HostId, WorkspaceId};
use opnterm_core::model::{CredentialKind, Protocol};
use opnterm_core::output_name::{NameVars, expand};
use opnterm_state::AppData;
use opnterm_state::host_draft::connect_plan;
use std::sync::Arc;
use zeroize::Zeroizing;

use crate::dialogs::{ConfirmDialog, Dismissed};
use crate::modal::ModalLayer;
use crate::offload::spawn_async;
use crate::settings::AppSettings;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, disabled, dropdown, error_text,
    field, modal_footer, modal_panel, segment, segments,
};

/// The destinations `ws` can save to: this computer's folders, then the
/// workspace's own, by name.
pub fn listed(data: &AppData, ws: WorkspaceId, cx: &App) -> Vec<Destination> {
    let mut v = AppSettings::get(cx).folder_destinations;
    v.extend(data.destinations(ws).iter().cloned());
    v.sort_by(|a, b| opnterm_core::order::natural_cmp(&a.name, &b.name));
    v
}

/// One of [`listed`].
pub fn find(data: &AppData, ws: WorkspaceId, id: DestinationId, cx: &App) -> Option<Destination> {
    listed(data, ws, cx).into_iter().find(|d| d.id == id)
}

/// "SMB · nas.local/backups/switches".
pub fn summary(d: &Destination, data: &AppData) -> String {
    let where_ = match &d.place {
        Place::Folder { path } => path.clone(),
        Place::Sftp { host, path } => {
            let name = data
                .snapshot(d.workspace)
                .and_then(|s| s.hosts.iter().find(|h| h.id == *host))
                .map_or_else(|| "a deleted host".to_string(), |h| h.name.clone());
            match path.trim() {
                "" => format!("{name}, home folder"),
                p => format!("{name}:{p}"),
            }
        }
        Place::Smb {
            server,
            share,
            path,
            ..
        } => {
            let mut s = format!("{server}/{share}");
            if !path.trim().is_empty() {
                s.push('/');
                s.push_str(path.trim().trim_matches('/'));
            }
            s
        }
    };
    format!("{} \u{b7} {where_}", d.place.kind_label())
}

/// How to sign in to `d`, from the vault. The error is a sentence.
pub fn access(data: &AppData, d: &Destination) -> Result<Access, String> {
    match &d.place {
        Place::Folder { .. } => Ok(Access::Folder),
        Place::Sftp { host, .. } => {
            let ws = data
                .workspace(d.workspace)
                .ok_or("The workspace is gone.")?;
            let snap = data
                .snapshot(d.workspace)
                .ok_or("The workspace is locked. Unlock it to save there.")?;
            let h = snap
                .hosts
                .iter()
                .find(|h| h.id == *host)
                .ok_or("The destination's host was deleted.")?;
            if h.protocol != Protocol::Ssh {
                return Err(format!("{} is not an SSH host.", h.name));
            }
            let plan = connect_plan(h, snap, ws);
            let dialer = crate::networks::dialer(data, &plan);
            Ok(Access::Sftp {
                target: Box::new(Target::Remote {
                    host: plan.host.clone(),
                    settings: plan.settings.clone(),
                    known_hosts: plan.known_hosts.clone(),
                    command: None,
                    forwards: Vec::new(),
                    jumps: plan.jumps.clone(),
                    dialer,
                }),
                prompter: Arc::new(NeverPrompt::new()),
            })
        }
        Place::Smb { credential, .. } => {
            let Some(id) = credential else {
                return Ok(Access::Smb {
                    username: String::new(),
                    domain: String::new(),
                    password: Zeroizing::new(String::new()),
                });
            };
            let snap = data
                .snapshot(d.workspace)
                .ok_or("The workspace is locked. Unlock it to save there.")?;
            let c = snap
                .credentials
                .iter()
                .find(|c| c.id == *id)
                .ok_or("The destination's credential was deleted.")?;
            let CredentialKind::VaultPassword { password } = &c.kind else {
                return Err(format!("The credential {} has no saved password.", c.name));
            };
            Ok(Access::Smb {
                username: c.username.clone(),
                domain: c.domain.clone().unwrap_or_default(),
                password: Zeroizing::new(password.expose().to_string()),
            })
        }
    }
}

/// Saves `files` to `d` over one connection, on the async runtime: each
/// file's result, or why it could not connect.
pub fn save_all(
    cx: &App,
    d: Destination,
    access: Access,
    files: Vec<(NameVars, Vec<u8>)>,
) -> async_channel::Receiver<Result<Vec<Result<Saved, String>>, String>> {
    spawn_async(cx, async move {
        let mut conn = open(&d, access).await?;
        let mut out = Vec::with_capacity(files.len());
        for (vars, bytes) in &files {
            out.push(conn.save(vars, bytes).await);
        }
        conn.close().await;
        Ok(out)
    })
}

/// Connects and disconnects: whether `d` can be reached.
fn test(cx: &App, d: Destination, access: Access) -> async_channel::Receiver<Result<(), String>> {
    spawn_async(cx, async move {
        let conn = open(&d, access).await?;
        conn.close().await;
        Ok(())
    })
}

/// Saves `d` where it belongs: a folder in this computer's settings, the
/// rest in the vault (moving it if its kind changed).
fn store(data: &Entity<AppData>, d: Destination, cx: &mut App) -> Result<(), String> {
    check(&d)?;
    let folder = matches!(d.place, Place::Folder { .. });
    if !folder {
        data.update(cx, |data, _| data.save_destination(&d))
            .map_err(|e| e.to_string())?;
    }
    AppSettings::update(cx, |s| {
        s.folder_destinations.retain(|x| x.id != d.id);
        if folder {
            s.folder_destinations.push(d.clone());
        }
    });
    if folder {
        // Was it in the vault before?
        let was = data
            .read(cx)
            .destinations(d.workspace)
            .iter()
            .any(|x| x.id == d.id);
        if was {
            data.update(cx, |data, _| data.delete_destination(d.workspace, d.id))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn remove(data: &Entity<AppData>, d: &Destination, cx: &mut App) -> Result<(), String> {
    if matches!(d.place, Place::Folder { .. }) {
        AppSettings::update(cx, |s| s.folder_destinations.retain(|x| x.id != d.id));
        return Ok(());
    }
    data.update(cx, |data, _| data.delete_destination(d.workspace, d.id))
        .map_err(|e| e.to_string())
}

/// Settings > Destinations: each workspace's destinations and this
/// computer's folders, with Test, Edit and Delete.
pub struct DestinationsPane {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    /// Test results, by destination: `None` while it runs.
    tests: std::collections::HashMap<DestinationId, Option<Result<(), String>>>,
    error: Option<String>,
    _data: Subscription,
}

impl DestinationsPane {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&data, |_, _, cx| cx.notify());
        DestinationsPane {
            data,
            modals,
            tests: Default::default(),
            error: None,
            _data: sub,
        }
    }

    fn edit(&mut self, ws: WorkspaceId, d: Option<Destination>, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let view = cx.new(|cx| DestinationDialog::new(data, ws, d, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn delete(&mut self, d: Destination, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let name = d.name.clone();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Delete \u{201c}{name}\u{201d}?"),
                "The files already saved there stay.",
                "Delete",
                move |cx| remove(&data, &d, cx),
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn run_test(&mut self, d: Destination, cx: &mut Context<Self>) {
        let access = match access(self.data.read(cx), &d) {
            Ok(a) => a,
            Err(e) => {
                self.tests.insert(d.id, Some(Err(e)));
                return cx.notify();
            }
        };
        let id = d.id;
        self.tests.insert(id, None);
        let rx = test(cx, d, access);
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("The test stopped.".into()));
            let _ = this.update(cx, |v, cx| {
                v.tests.insert(id, Some(r));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn row(&self, i: usize, d: Destination, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let sum = summary(&d, self.data.read(cx));
        let mut facts = d.keep.label();
        if d.only_changed {
            facts.push_str(" \u{b7} only when changed");
        }
        let status = match self.tests.get(&d.id) {
            None => None,
            Some(None) => Some(caption("Connecting\u{2026}", theme)),
            Some(Some(Ok(()))) => Some(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.success)
                    .child("Connected."),
            ),
            Some(Some(Err(e))) => Some(error_text(e.clone(), theme)),
        };
        let (t, e, x) = (d.clone(), d.clone(), d.clone());
        let ws = d.workspace;
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(12.0))
            .my(px(4.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(d.name.clone()),
                            )
                            .child(caption(sum, theme))
                            .child(caption(format!("{} \u{b7} {facts}", d.pattern), theme)),
                    )
                    .child(
                        button(("dest-test", i), "Test", ButtonKind::Secondary, theme)
                            .h(px(26.0))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.run_test(t.clone(), cx)),
                            ),
                    )
                    .child(
                        button(
                            ("dest-edit", i),
                            "Edit\u{2026}",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .h(px(26.0))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.edit(ws, Some(e.clone()), cx)),
                        ),
                    )
                    .child(
                        button(("dest-delete", i), "Delete", ButtonKind::Secondary, theme)
                            .h(px(26.0))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.delete(x.clone(), cx)),
                            ),
                    ),
            )
            .children(status)
    }
}

impl Render for DestinationsPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        struct Shown {
            id: WorkspaceId,
            name: String,
            locked: bool,
            list: Vec<Destination>,
        }
        let (shown, folders) = {
            let d = self.data.read(cx);
            let shown: Vec<Shown> = d
                .workspaces()
                .iter()
                .map(|w| Shown {
                    id: w.id,
                    name: w.name.clone(),
                    locked: !d.is_unlocked(w.id),
                    list: d.destinations(w.id).to_vec(),
                })
                .collect();
            (shown, AppSettings::get(cx).folder_destinations)
        };
        let first_unlocked = shown.iter().find(|w| !w.locked).map(|w| w.id);
        let mut out = div().flex().flex_col().child(caption(
            "Where saved command output and a script run's files can go: a folder on this \
             computer, a folder on a host over SFTP, or a share over SMB. SFTP and SMB \
             destinations are kept in the workspace and sync; folders stay on this computer.",
            &theme,
        ));
        let add = button(
            "dest-add",
            "Add destination\u{2026}",
            ButtonKind::Primary,
            &theme,
        )
        .h(px(30.0));
        out = out.child(div().flex().py(px(10.0)).child(match first_unlocked {
            Some(ws) => add.on_click(cx.listener(move |this, _, _, cx| this.edit(ws, None, cx))),
            None => disabled(add),
        }));
        let mut i = 0;
        out = out.child(
            div()
                .pt(px(12.0))
                .pb(px(2.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("On this computer"),
        );
        if folders.is_empty() {
            out = out.child(caption("No folders yet.", &theme).py(px(6.0)));
        }
        for d in folders {
            out = out.child(self.row(i, d, cx, &theme));
            i += 1;
        }
        for w in shown {
            out = out.child(
                div()
                    .pt(px(16.0))
                    .pb(px(2.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(w.name.clone()),
            );
            if w.locked {
                out = out.child(caption(
                    "Locked: unlock it to see its destinations.",
                    &theme,
                ));
                continue;
            }
            if w.list.is_empty() {
                out = out.child(caption("No SFTP or SMB destinations yet.", &theme).py(px(6.0)));
            }
            for d in w.list {
                out = out.child(self.row(i, d, cx, &theme));
                i += 1;
            }
        }
        out.children(
            self.error
                .clone()
                .map(|e| error_text(e, &theme).pt(px(8.0))),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Folder,
    Sftp,
    Smb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeepKind {
    All,
    Last,
    Days,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Open {
    Host,
    Credential,
}

/// Adds or edits a destination.
pub struct DestinationDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    id: Option<DestinationId>,
    kind: Kind,
    name: Entity<TextField>,
    folder: Entity<TextField>,
    host: Option<HostId>,
    sftp_path: Entity<TextField>,
    server: Entity<TextField>,
    share: Entity<TextField>,
    smb_path: Entity<TextField>,
    credential: Option<CredentialId>,
    pattern: Entity<TextField>,
    keep: KeepKind,
    keep_n: Entity<TextField>,
    only_changed: bool,
    open: Option<Open>,
    test: Option<Option<Result<(), String>>>,
    error: Option<String>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for DestinationDialog {}

impl Focusable for DestinationDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl DestinationDialog {
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        editing: Option<Destination>,
        cx: &mut Context<Self>,
    ) -> Self {
        let d = editing.clone().unwrap_or_else(|| {
            new_destination(
                workspace,
                "",
                Place::Smb {
                    server: String::new(),
                    share: String::new(),
                    path: String::new(),
                    credential: None,
                },
            )
        });
        let text = |s: &str, ph: &str, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| TextField::new(s, cx).placeholder(ph))
        };
        let (mut folder, mut host, mut sftp_path) = (String::new(), None, String::new());
        let (mut server, mut share, mut smb_path, mut credential) =
            (String::new(), String::new(), String::new(), None);
        let kind = match &d.place {
            Place::Folder { path } => {
                folder = path.clone();
                Kind::Folder
            }
            Place::Sftp { host: h, path } => {
                host = Some(*h);
                sftp_path = path.clone();
                Kind::Sftp
            }
            Place::Smb {
                server: s,
                share: sh,
                path,
                credential: c,
            } => {
                server = s.clone();
                share = sh.clone();
                smb_path = path.clone();
                credential = *c;
                Kind::Smb
            }
        };
        let (keep, n) = match d.keep {
            Keep::All => (KeepKind::All, 30),
            Keep::Last(n) => (KeepKind::Last, n),
            Keep::Days(n) => (KeepKind::Days, n),
        };
        let name = text(&d.name, "NAS backups", cx);
        let folder = cx.new(|cx| {
            TextField::new(&folder, cx)
                .mono()
                .placeholder("/Volumes/backups")
        });
        let sftp_path = cx.new(|cx| {
            TextField::new(&sftp_path, cx)
                .mono()
                .placeholder("backups (in the home folder) or /srv/backups")
        });
        let server = text(&server, "nas.local, or paste smb://nas/share/folder", cx);
        let share = text(&share, "backups", cx);
        let smb_path = cx.new(|cx| TextField::new(&smb_path, cx).mono().placeholder("switches"));
        let pattern = cx.new(|cx| TextField::new(&d.pattern, cx).mono());
        let keep_n = cx.new(|cx| TextField::new(&n.to_string(), cx));
        let mut subs = Vec::new();
        for f in [
            &name, &folder, &sftp_path, &share, &smb_path, &pattern, &keep_n,
        ] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, e, cx| match e {
                TextFieldEvent::Submit => this.save(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {
                    this.error = None;
                    this.test = None;
                    cx.notify();
                }
            }));
        }
        // A pasted smb:// URL fills the server, share and path.
        subs.push(cx.subscribe(&server, |this: &mut Self, f, e, cx| match e {
            TextFieldEvent::Submit => this.save(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {
                let t = f.read(cx).text().to_string();
                if let Some((server, share, path)) = parse_smb_url(&t) {
                    f.update(cx, |f, cx| f.set_text(&server, cx));
                    this.share.update(cx, |f, cx| f.set_text(&share, cx));
                    this.smb_path.update(cx, |f, cx| f.set_text(&path, cx));
                }
                this.error = None;
                this.test = None;
                cx.notify();
            }
        }));
        DestinationDialog {
            data,
            workspace: d.workspace,
            id: editing.map(|e| e.id),
            kind,
            name,
            folder,
            host,
            sftp_path,
            server,
            share,
            smb_path,
            credential,
            pattern,
            keep,
            keep_n,
            only_changed: d.only_changed,
            open: None,
            test: None,
            error: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The destination as filled in, or what is missing.
    fn built(&self, cx: &App) -> Result<Destination, String> {
        let t = |f: &Entity<TextField>| f.read(cx).text().trim().to_string();
        let place = match self.kind {
            Kind::Folder => Place::Folder {
                path: t(&self.folder),
            },
            Kind::Sftp => Place::Sftp {
                host: self.host.ok_or("Pick the host.")?,
                path: t(&self.sftp_path),
            },
            Kind::Smb => Place::Smb {
                server: t(&self.server),
                share: t(&self.share),
                path: t(&self.smb_path),
                credential: self.credential,
            },
        };
        let n: u32 = t(&self.keep_n)
            .parse()
            .map_err(|_| "Keep needs a number.".to_string())
            .or(match self.keep {
                KeepKind::All => Ok(1),
                _ => Err("Keep needs a number.".to_string()),
            })?;
        let mut d = new_destination(self.workspace, &t(&self.name), place);
        if let Some(id) = self.id {
            d.id = id;
        }
        d.pattern = t(&self.pattern);
        if d.pattern.is_empty() {
            d.pattern = DEFAULT_PATTERN.into();
        }
        d.keep = match self.keep {
            KeepKind::All => Keep::All,
            KeepKind::Last => Keep::Last(n),
            KeepKind::Days => Keep::Days(n),
        };
        d.only_changed = self.only_changed;
        check(&d)?;
        Ok(d)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let d = match self.built(cx) {
            Ok(d) => d,
            Err(e) => {
                self.error = Some(e);
                return cx.notify();
            }
        };
        match store(&self.data, d, cx) {
            Ok(()) => cx.emit(Dismissed),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    fn run_test(&mut self, cx: &mut Context<Self>) {
        let r = self
            .built(cx)
            .and_then(|d| access(self.data.read(cx), &d).map(|a| (d, a)));
        let (d, a) = match r {
            Ok(x) => x,
            Err(e) => {
                self.test = Some(Some(Err(e)));
                return cx.notify();
            }
        };
        self.test = Some(None);
        let rx = test(cx, d, a);
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("The test stopped.".into()));
            let _ = this.update(cx, |v, cx| {
                v.test = Some(Some(r));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update(cx, |v, cx| {
                    let text = p.to_string_lossy().to_string();
                    v.folder.update(cx, |f, cx| f.set_text(&text, cx));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn toggle(&mut self, which: Open, cx: &mut Context<Self>) {
        self.open = if self.open == Some(which) {
            None
        } else {
            Some(which)
        };
        cx.notify();
    }
}

impl Render for DestinationDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let (hosts, creds) = {
            let d = self.data.read(cx);
            let snap = d.snapshot(self.workspace);
            let mut hosts: Vec<(HostId, String)> = snap
                .map(|s| {
                    s.hosts
                        .iter()
                        .filter(|h| h.protocol == Protocol::Ssh)
                        .map(|h| (h.id, h.name.clone()))
                        .collect()
                })
                .unwrap_or_default();
            hosts.sort_by(|a, b| opnterm_core::order::natural_cmp(&a.1, &b.1));
            let creds: Vec<(CredentialId, String)> = snap
                .map(|s| {
                    s.credentials
                        .iter()
                        .filter(|c| matches!(c.kind, CredentialKind::VaultPassword { .. }))
                        .map(|c| (c.id, format!("{} ({})", c.name, c.username)))
                        .collect()
                })
                .unwrap_or_default();
            (hosts, creds)
        };
        let mut kinds = segments(&theme);
        for (i, (k, label)) in [
            (Kind::Smb, "SMB share"),
            (Kind::Sftp, "SFTP on a host"),
            (Kind::Folder, "Folder here"),
        ]
        .into_iter()
        .enumerate()
        {
            kinds = kinds.child(
                segment(("dest-kind", i), label, self.kind == k, true, &theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.kind = k;
                        this.error = None;
                        this.test = None;
                        cx.notify();
                    }),
                ),
            );
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(20.0))
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(if self.id.is_some() {
                        "Edit destination"
                    } else {
                        "Add a destination"
                    }),
            )
            .child(field("Name", self.name.clone(), &theme))
            .child(kinds);
        let close = |weak: gpui::WeakEntity<Self>| {
            move |_: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |this, cx| {
                    this.open = None;
                    cx.notify();
                });
            }
        };
        match self.kind {
            Kind::Folder => {
                body = body
                    .child(caption(
                        "A folder on this computer (a NAS share mounted in Finder works too). \
                         Kept on this computer only.",
                        &theme,
                    ))
                    .child(field(
                        "Folder",
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(div().flex_1().child(self.folder.clone()))
                            .child(
                                button(
                                    "dest-choose",
                                    "Choose\u{2026}",
                                    ButtonKind::Secondary,
                                    &theme,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
                            ),
                        &theme,
                    ));
            }
            Kind::Sftp => {
                let items = hosts
                    .iter()
                    .map(|(id, name)| {
                        let id = *id;
                        DropdownItem::new(
                            name.clone(),
                            Some(id) == self.host,
                            cx.listener(move |this, _, _, cx| {
                                this.host = Some(id);
                                this.open = None;
                                this.test = None;
                                cx.notify();
                            }),
                        )
                    })
                    .collect();
                let label = self
                    .host
                    .and_then(|h| hosts.iter().find(|(id, _)| *id == h))
                    .map_or("Pick a host".to_string(), |(_, n)| n.clone());
                body = body
                    .child(caption(
                        "Saved with the host's own credential, jump hosts and route. Its host \
                         key must be trusted already (connect to it once).",
                        &theme,
                    ))
                    .child(field(
                        "Host",
                        dropdown(
                            "dest-host",
                            label,
                            self.open == Some(Open::Host),
                            !hosts.is_empty(),
                            items,
                            cx.listener(|this, _, _, cx| this.toggle(Open::Host, cx)),
                            close(cx.weak_entity()),
                            &theme,
                        ),
                        &theme,
                    ))
                    .child(field("Folder on the host", self.sftp_path.clone(), &theme));
            }
            Kind::Smb => {
                let mut items = vec![DropdownItem::new(
                    "None (guest)".to_string(),
                    self.credential.is_none(),
                    cx.listener(|this, _, _, cx| {
                        this.credential = None;
                        this.open = None;
                        this.test = None;
                        cx.notify();
                    }),
                )];
                items.extend(creds.iter().map(|(id, name)| {
                    let id = *id;
                    DropdownItem::new(
                        name.clone(),
                        Some(id) == self.credential,
                        cx.listener(move |this, _, _, cx| {
                            this.credential = Some(id);
                            this.open = None;
                            this.test = None;
                            cx.notify();
                        }),
                    )
                }));
                let label = match self.credential {
                    None => "None (guest)".to_string(),
                    Some(c) => creds
                        .iter()
                        .find(|(id, _)| *id == c)
                        .map_or("A deleted credential".to_string(), |(_, n)| n.clone()),
                };
                body = body
                    .child(caption(
                        "Reached directly over the network (port 445), without mounting the \
                         share. Signed in with a saved credential (user name and password).",
                        &theme,
                    ))
                    .child(field("Server", self.server.clone(), &theme))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .child(field("Share", self.share.clone(), &theme)),
                            )
                            .child(div().flex_1().child(field(
                                "Folder in the share",
                                self.smb_path.clone(),
                                &theme,
                            ))),
                    )
                    .child(field(
                        "Credential",
                        dropdown(
                            "dest-credential",
                            label,
                            self.open == Some(Open::Credential),
                            true,
                            items,
                            cx.listener(|this, _, _, cx| this.toggle(Open::Credential, cx)),
                            close(cx.weak_entity()),
                            &theme,
                        ),
                        &theme,
                    ));
            }
        }
        let preview = match expand(self.pattern.read(cx).text(), &sample_vars()) {
            Ok(p) => format!("For example: {}", p.join("/")),
            Err(e) => e,
        };
        body = body
            .child(field("File name", self.pattern.clone(), &theme))
            .child(caption(
                format!(
                    "{preview}. Use {{job}} (the snippet or script), {{host}}, {{folder}}, \
                     {{file}}, {{date}} and {{time}}; / makes folders."
                ),
                &theme,
            ));
        let mut keeps = segments(&theme);
        for (i, (k, label)) in [
            (KeepKind::All, "Every copy"),
            (KeepKind::Last, "The last N"),
            (KeepKind::Days, "N days"),
        ]
        .into_iter()
        .enumerate()
        {
            keeps = keeps.child(
                segment(("dest-keep", i), label, self.keep == k, true, &theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.keep = k;
                        cx.notify();
                    }),
                ),
            );
        }
        let mut keep_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(keeps);
        if self.keep != KeepKind::All {
            keep_row = keep_row.child(div().w(px(80.0)).child(self.keep_n.clone()));
        }
        body = body
            .child(field("Keep", keep_row, &theme))
            .child(caption(
                "Older copies of the same file (the same job and host, any date and time) \
                 are removed after each save; nothing else in the folder is touched.",
                &theme,
            ))
            .child(
                checkbox(
                    "dest-changed",
                    self.only_changed,
                    true,
                    "Only save when changed (skips a file the same as its newest copy)",
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.only_changed = !this.only_changed;
                    cx.notify();
                })),
            );
        match &self.test {
            None => {}
            Some(None) => body = body.child(caption("Connecting\u{2026}", &theme)),
            Some(Some(Ok(()))) => {
                body = body.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.success)
                        .child("Connected."),
                )
            }
            Some(Some(Err(e))) => body = body.child(error_text(e.clone(), &theme)),
        }
        if let Some(e) = &self.error {
            body = body.child(error_text(e.clone(), &theme));
        }
        backdrop().child(
            modal_panel(560.0, &theme)
                .track_focus(&self.focus)
                .child(
                    div()
                        .id("dest-dialog-body")
                        .max_h(px(620.0))
                        .overflow_y_scroll()
                        .child(body),
                )
                .child(
                    modal_footer(&theme)
                        .child(
                            button("dest-dialog-test", "Test", ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.run_test(cx))),
                        )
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
                            button("dest-save", "Save", ButtonKind::Primary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}
