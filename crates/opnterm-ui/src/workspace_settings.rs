// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings → Workspaces (mockup `Settings.dc.html`): every workspace with
//! its kind and lock state; for a server workspace the account (server,
//! email, sign-in state, two-factor, master password, sign out) and, for
//! admins, the server's settings, invites and users. Calls run on the app's
//! tokio runtime; errors are shown with `SyncError::user_message`.

mod level2;
mod push;
mod server_page;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::*, px,
};
use opnterm_core::export::{Selection, export_bundle, preview_import};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::WorkspaceKind;
use opnterm_core::sync_store::ConflictReason;
use opnterm_core::words::THIS_COMPUTER;
use opnterm_proto::server_sessions::RunningList;
use opnterm_proto::{AdminSettings, AdminUser, BackupStatus, CreateInviteResponse, ErrorCode};
use opnterm_state::{
    AppData, ServerStatus, StatusTone, SyncStatus, account_state_text, admin_forbidden, admin_rows,
    backup_rows, backup_summary, clock, conflict_reason_text, invite_expiry_text, invite_link_view,
    pin_sessions_key, rejected_text, schedule_text, server_version_text, sessions_key_view,
    target_text,
};
use opnterm_sync::{
    ServerAddress, SyncError, admin_backup_run, admin_backup_status, admin_create_invite,
    admin_set_disabled, admin_set_server_sessions, admin_set_settings, admin_settings, admin_users,
    check_server, sign_out,
};

use crate::account_dialogs::{ServerPasswordDialog, TwoFactorDialog, TwoFactorOffDialog};
use crate::backup_dialogs::{BackupKeyDialog, BackupSettingsDialog, OnStatus};
use crate::dialogs::ConfirmDialog;
use crate::modal::ModalLayer;
use crate::offload::spawn_async;
use crate::server_dialogs::AddWorkspaceDialog;
use crate::server_sessions::{ServerSessions, client_for, retry, session_call};
use crate::sync_runner::{SyncRunner, ask_hand_over_again, sync_now};
use crate::theme::Theme;
use crate::vault_dialogs::UnlockDialog;
use crate::widgets::{ButtonKind, button, caption, disabled, error_text, pill, switch};

/// What the admin group shows for one server workspace.
#[derive(Default)]
struct AdminView {
    settings: Option<AdminSettings>,
    users: Vec<AdminUser>,
    invite: Option<CreateInviteResponse>,
    loading: bool,
    error: Option<String>,
    /// The server said this account is not an admin.
    hidden: bool,
    /// Your two-factor state when last shown.
    totp_seen: Option<bool>,
    /// Server backups (None: not loaded, or the server has none).
    backup: Option<BackupStatus>,
    /// The server is older and has no backups.
    backup_unsupported: bool,
    backup_error: Option<String>,
    /// Asking for the status every few seconds while a backup runs.
    polling: bool,
}

/// The four admin pages of Settings (Server \u{b7} admin).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminPart {
    /// Users & invites.
    Users,
    /// Features.
    Features,
    /// Server sessions.
    Sessions,
    /// Server & updates.
    Updates,
}

impl AdminPart {
    /// What the server's web page manages for this page, for the link row.
    fn managed_text(self) -> &'static str {
        match self {
            AdminPart::Users => "Users, invites, sign-in rules and recovery",
            AdminPart::Features => "Server features, network discovery and push with ntfy",
            AdminPart::Sessions => {
                "Server sessions, activity, tunnels and how long run history is kept"
            }
            AdminPart::Updates => "Server information, backups and updates",
        }
    }
}

/// What a [`WorkspacesPane`] shows when it is a page of Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneView {
    /// The Workspaces page.
    Workspaces,
    /// One of the admin pages.
    Admin(AdminPart),
}

/// Whether any workspace is a server one, and the first server workspace
/// whose signed-in user is an admin there (what the admin pages need; the
/// same calls guard them as before).
pub fn server_access(data: &Entity<AppData>, cx: &App) -> (bool, Option<WorkspaceId>) {
    let d = data.read(cx);
    let mut has_server = false;
    let mut admin = None;
    for w in d.workspaces() {
        if !matches!(w.kind, WorkspaceKind::Server { .. }) {
            continue;
        }
        has_server = true;
        if admin.is_none()
            && d.server_status(w.id) == Some(ServerStatus::SignedIn)
            && ServerSessions::live_for(data, w.id, cx).is_some_and(|(_, s)| s.user().is_admin)
        {
            admin = Some(w.id);
        }
    }
    (has_server, admin)
}

/// How often the status is asked for while a backup runs.
const BACKUP_POLL: Duration = Duration::from_secs(2);
/// How often the Server tab asks again.
const SERVER_PAGE_REFRESH: Duration = Duration::from_secs(20);
/// How long End waits for Undo (#117).
const UNDO_FOR: Duration = Duration::from_secs(5);

pub struct WorkspacesPane {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    selected: Option<WorkspaceId>,
    /// "OpnTerm server 0.3.1" or why it is unknown, per server workspace.
    versions: HashMap<WorkspaceId, String>,
    /// The server has its own admin area on its web page (0.3.1 and later):
    /// "Manage server\u{2026}" opens it in place of the app's controls.
    web_admin: HashMap<WorkspaceId, bool>,
    admin: HashMap<WorkspaceId, AdminView>,
    /// The server-sessions status per server workspace (`None`: asking).
    sessions: HashMap<WorkspaceId, Option<Result<opnterm_proto::server_sessions::Status, String>>>,
    /// "Running on the server" per server workspace (`None`: asking).
    running: HashMap<WorkspaceId, Option<Result<RunningList, String>>>,
    /// Sessions ended here that the server may still list: left out of
    /// `running` until it doesn't (#117).
    ending: std::collections::HashSet<uuid::Uuid>,
    /// "Kept on the server" (level 2) per server workspace.
    kept: HashMap<WorkspaceId, level2::KeptState>,
    /// Admin: every account's tunnels on the server.
    admin_tunnels: HashMap<WorkspaceId, level2::AdminTunnelsState>,
    /// Which Settings page this is (the Workspaces page by default).
    view: PaneView,
    /// Shown as the Server tab (#86): only what runs and is kept on the
    /// servers, for each signed-in account, refreshed every little while.
    page: bool,
    /// A long call is running (its text is shown).
    busy: Option<&'static str>,
    note: Option<String>,
    error: Option<String>,
    /// The Server tab's Kept hosts filter (#117).
    kept_filter: Option<Entity<crate::text_field::TextField>>,
    /// The account's push choices (#111), per server workspace.
    push: HashMap<WorkspaceId, push::PushView>,
    /// The Server tab's Approvals (#110), per account.
    approvals: HashMap<opnterm_core::ids::AccountId, Entity<crate::approvals_view::ApprovalsView>>,
    _subs: Vec<Subscription>,
}

fn status_color(tone: StatusTone, theme: &Theme) -> gpui::Hsla {
    match tone {
        StatusTone::Good => theme.success,
        StatusTone::Neutral => theme.text_muted,
        StatusTone::Busy => theme.warning,
        StatusTone::Bad => theme.danger,
    }
}

fn row(label: &str, note: Option<String>, control: impl IntoElement, theme: &Theme) -> gpui::Div {
    div()
        .relative()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme.border.opacity(0.55))
        .child(crate::settings::track_row(label))
        .child(
            div()
                .flex()
                .flex_col()
                .w(px(280.0))
                .flex_shrink_0()
                .gap(px(6.0))
                .pt(px(4.0))
                .child(div().child(label.to_string()))
                .children(note.map(|n| caption(n, theme))),
        )
        .child(div().flex_1().min_w_0().flex().child(control))
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn small_i(
    id: (&'static str, usize),
    label: &str,
    kind: ButtonKind,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    button(id, label.to_string(), kind, theme).h(px(30.0))
}

fn small(
    id: &'static str,
    label: &str,
    kind: ButtonKind,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    button(id, label.to_string(), kind, theme).h(px(30.0))
}

impl WorkspacesPane {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let subs = vec![
            cx.observe(&data, |_, _, cx| cx.notify()),
            cx.observe_global::<ServerSessions>(|_, cx| cx.notify()),
        ];
        WorkspacesPane {
            data,
            modals,
            selected: None,
            versions: HashMap::new(),
            web_admin: HashMap::new(),
            admin: HashMap::new(),
            sessions: HashMap::new(),
            running: HashMap::new(),
            ending: Default::default(),
            kept: HashMap::new(),
            admin_tunnels: HashMap::new(),
            page: false,
            view: PaneView::Workspaces,
            kept_filter: None,
            approvals: HashMap::new(),
            push: HashMap::new(),
            busy: None,
            note: None,
            error: None,
            _subs: subs,
        }
    }

    /// Switches the Settings page this pane shows.
    pub fn set_view(&mut self, view: PaneView, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            self.note = None;
            self.error = None;
            cx.notify();
        }
    }

    /// The first server's address and version, for About.
    pub fn server_line(&self, cx: &App) -> Option<String> {
        let d = self.data.read(cx);
        let w = d
            .workspaces()
            .iter()
            .find(|w| matches!(w.kind, WorkspaceKind::Server { .. }))?;
        let WorkspaceKind::Server { url } = &w.kind else {
            return None;
        };
        let host = ServerAddress::parse(url).ok()?.display_host();
        Some(match self.versions.get(&w.id) {
            Some(v) if v.starts_with("OpnTerm server ") => {
                format!("{host} \u{b7} {}", v.trim_start_matches("OpnTerm server "))
            }
            _ => host,
        })
    }

    /// Asks the first server for its version (About shows it).
    pub fn load_first_version(&mut self, cx: &mut Context<Self>) {
        let first = self
            .data
            .read(cx)
            .workspaces()
            .iter()
            .find(|w| matches!(w.kind, WorkspaceKind::Server { .. }))
            .map(|w| w.id);
        if let Some(ws) = first {
            self.load_version(ws, cx);
        }
    }

    /// The Server tab's view (#86): Running sessions, Kept hosts and
    /// Scheduled snippets for each signed-in server account, as on the web
    /// page's Server page; refreshed every 20 seconds while it exists.
    pub fn server_page(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut pane = Self::new(data, modals, cx);
        pane.page = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SERVER_PAGE_REFRESH).await;
                let alive = this.update(cx, |this, cx| {
                    for ws in this.page_workspaces(cx) {
                        this.load_running(ws, true, cx);
                        this.load_kept(ws, true, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        pane
    }

    /// One signed-in server workspace per account (server sessions belong
    /// to the account, not the workspace).
    fn page_workspaces(&self, cx: &App) -> Vec<WorkspaceId> {
        let d = self.data.read(cx);
        let mut seen = Vec::new();
        let mut out = Vec::new();
        for w in d.workspaces() {
            if !matches!(w.kind, WorkspaceKind::Server { .. })
                || d.server_status(w.id) != Some(ServerStatus::SignedIn)
            {
                continue;
            }
            let Some(a) = crate::server_sessions::account_of(&self.data, w.id, cx) else {
                continue;
            };
            if ServerSessions::live(a, cx).is_none() || seen.contains(&a) {
                continue;
            }
            seen.push(a);
            out.push(w.id);
        }
        out
    }

    /// The Server tab's content.
    fn render_page(&mut self, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let mut out = div().flex().flex_col().gap(px(4.0)).child(caption(
            "What the OpnTerm server runs and keeps for you, with no device on: sessions you \
             can attach to again, hosts whose credential it keeps, with their tunnels, and \
             scheduled snippets.",
            theme,
        ));
        let workspaces = self.page_workspaces(cx);
        if workspaces.is_empty() {
            return out.child(caption(
                "Sign in to a server workspace (Settings, Workspaces) to see what runs on its \
                 server.",
                theme,
            ));
        }
        let several = workspaces.len() > 1;
        for ws in workspaces {
            self.load_sessions(ws, false, cx);
            if several {
                let account = ServerSessions::live_for(&self.data, ws, cx)
                    .map(|(_, s)| opnterm_sync::server_text(&s.user().email))
                    .unwrap_or_default();
                out = out.child(
                    div()
                        .pt(px(14.0))
                        .text_size(px(15.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(account),
                );
            }
            let shown = self.server_page_for(ws, cx, theme);
            if shown.is_none() {
                let text = match self.sessions.get(&ws) {
                    Some(None) | None => "Asking the server\u{2026}",
                    Some(Some(Ok(st))) if !st.allowed => {
                        "This server runs nothing for you: an admin allows server sessions \
                         for your account on the server\u{2019}s web page."
                    }
                    Some(Some(Err(_))) => "The server could not be asked.",
                    Some(Some(Ok(_))) => "Nothing runs on the server for you now.",
                };
                out = out.child(caption(text, theme));
            }
            out = out.children(shown);
            if let Some(a) = crate::server_sessions::account_of(&self.data, ws, cx) {
                let (data, modals) = (self.data.clone(), self.modals.clone());
                let view = self
                    .approvals
                    .entry(a)
                    .or_insert_with(|| {
                        cx.new(|cx| crate::approvals_view::ApprovalsView::new(data, modals, a, cx))
                    })
                    .clone();
                out = out.child(view);
            }
        }
        out.children(self.note.clone().map(|n| caption(n, theme).pt(px(8.0))))
            .children(self.error.clone().map(|e| error_text(e, theme)))
    }

    /// The selected workspace (the first server workspace, else the first).
    fn current(&self, cx: &App) -> Option<WorkspaceId> {
        let d = self.data.read(cx);
        self.selected
            .filter(|id| d.workspace(*id).is_some())
            .or_else(|| {
                d.workspaces()
                    .iter()
                    .find(|w| matches!(w.kind, WorkspaceKind::Server { .. }))
                    .or(d.workspaces().first())
                    .map(|w| w.id)
            })
    }

    fn select(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        if self.selected != Some(ws) {
            self.selected = Some(ws);
            self.note = None;
            self.error = None;
        }
        cx.notify();
    }

    fn url(&self, ws: WorkspaceId, cx: &App) -> Option<String> {
        match &self.data.read(cx).workspace(ws)?.kind {
            WorkspaceKind::Server { url } => Some(url.clone()),
            WorkspaceKind::Local => None,
        }
    }

    /// Asks the server for its version once per workspace.
    fn load_version(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        if self.versions.contains_key(&ws) {
            return;
        }
        let Some(url) = self.url(ws, cx) else { return };
        let Ok(client) = client_for(&url) else { return };
        self.versions.insert(ws, "checking\u{2026}".into());
        let rx = spawn_async(cx, async move { check_server(&client).await });
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let text = match r {
                    Ok(info) => {
                        this.web_admin.insert(ws, info.browser_terminals.is_some());
                        format!(
                            "OpnTerm server {}",
                            server_version_text(&info.server_version)
                        )
                    }
                    Err(SyncError::UnsupportedServer { .. }) => {
                        "speaks another protocol version".into()
                    }
                    Err(_) => "not reachable".into(),
                };
                this.versions.insert(ws, text);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks the server about server sessions once (Refresh asks again), and
    /// pins its key the first time it is seen.
    fn load_sessions(&mut self, ws: WorkspaceId, force: bool, cx: &mut Context<Self>) {
        if self.sessions.contains_key(&ws) && !force {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            opnterm_sync::server_sessions(&client, &shared).await
        }) else {
            return;
        };
        self.sessions.insert(ws, None);
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let r = match r {
                    Ok(st) => Ok(st),
                    // An older server: no server sessions at all.
                    Err(SyncError::Api(e)) if e.code == ErrorCode::NotFound => {
                        Ok(opnterm_proto::server_sessions::Status {
                            per_session: false,
                            stored: false,
                            allowed: false,
                            key: None,
                        })
                    }
                    Err(e) => Err(e.user_message()),
                };
                if let Ok(st) = &r {
                    let pinned = this.pinned_key(ws, cx);
                    if let Some(key) = sessions_key_view(pinned.as_ref(), st).pin {
                        let saved = this.data.update(cx, |d, _| pin_sessions_key(d, ws, key));
                        if let Err(e) = saved {
                            this.error = Some(e);
                        }
                    }
                }
                this.sessions.insert(ws, Some(r));
                cx.notify();
            });
        })
        .detach();
    }

    fn load_running(&mut self, ws: WorkspaceId, force: bool, cx: &mut Context<Self>) {
        if self.running.contains_key(&ws) && !force {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            opnterm_sync::running_server_sessions(&client, &shared).await
        }) else {
            return;
        };
        self.running.insert(ws, None);
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())))
                .map_err(|e| e.user_message());
            let _ = this.update(cx, |this, cx| {
                let r = r.map(|mut list| {
                    let listed: std::collections::HashSet<uuid::Uuid> =
                        list.sessions.iter().map(|s| s.id).collect();
                    this.ending.retain(|id| {
                        listed.contains(id) || crate::server_close::PendingEnds::contains(*id, cx)
                    });
                    list.sessions.retain(|s| !this.ending.contains(&s.id));
                    list
                });
                this.running.insert(ws, Some(r));
                cx.notify();
            });
        })
        .detach();
    }

    /// "End": the row goes at once, and the server is asked 5 s later, so
    /// the note's Undo can take it back (#117).
    fn end_running(
        &mut self,
        ws: WorkspaceId,
        ids: Vec<uuid::Uuid>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        use crate::server_close::{PendingEnds, toast};
        for id in &ids {
            self.ending.insert(*id);
            PendingEnds::add(*id, ws, cx);
        }
        if let Some(Some(Ok(list))) = self.running.get_mut(&ws) {
            list.sessions.retain(|s| !ids.contains(&s.id));
        }
        cx.notify();
        let pane = cx.weak_entity();
        let undo_ids = ids.clone();
        let undo: crate::server_close::Action = Rc::new(move |cx: &mut App| {
            for id in &undo_ids {
                PendingEnds::take(*id, cx);
            }
            let _ = pane.update(cx, |this, cx| {
                for id in &undo_ids {
                    this.ending.remove(id);
                }
                this.load_running(ws, true, cx);
            });
        });
        toast(text, Some(("Undo", undo)), cx);
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = this.update(cx, |_, cx| {
                let still: Vec<uuid::Uuid> = ids
                    .into_iter()
                    .filter(|id| PendingEnds::take(*id, cx))
                    .collect();
                for id in still {
                    let Some(rx) = session_call(&data, ws, cx, move |client, shared| async move {
                        opnterm_sync::end_server_session(&client, &shared, id).await
                    }) else {
                        continue;
                    };
                    cx.spawn(async move |this, cx| {
                        if let Ok(Err(e)) = rx.recv().await {
                            let _ = this.update(cx, |this, cx| {
                                this.ending.remove(&id);
                                this.load_running(ws, true, cx);
                                toast(
                                    format!(
                                        "The session wasn\u{2019}t ended: {}",
                                        e.user_message()
                                    ),
                                    None,
                                    cx,
                                );
                            });
                        }
                    })
                    .detach();
                }
            });
        })
        .detach();
    }

    fn pinned_key(&self, ws: WorkspaceId, cx: &App) -> Option<[u8; 32]> {
        self.data
            .read(cx)
            .server_session(ws)
            .ok()
            .flatten()
            .and_then(|r| r.sessions_key)
    }

    /// "Trust the new key": asks first, then pins it.
    fn trust_key(&mut self, ws: WorkspaceId, key: [u8; 32], cx: &mut Context<Self>) {
        let fp = opnterm_sync::pin::fingerprint(&key);
        let data = self.data.clone();
        let pane = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                "Trust the new sessions key?".to_string(),
                format!(
                    "The server now shows {fp}. Only trust it if your admin confirms they \
                     changed the key. Hosts set to server sessions are handed to whoever holds \
                     this key."
                ),
                "Trust it",
                move |cx| {
                    data.update(cx, |d, _| pin_sessions_key(d, ws, key))?;
                    let _ = pane.update(cx, |this, cx| this.load_sessions(ws, true, cx));
                    Ok(())
                },
                cx,
            )
        });
        self.show(view, cx);
    }

    /// The sessions-key row (signed in, server workspaces).
    fn sessions_row(
        &mut self,
        ws: WorkspaceId,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> Option<gpui::Div> {
        self.load_sessions(ws, false, cx);
        let st = match self.sessions.get(&ws)? {
            None => {
                return Some(row(
                    "Server sessions",
                    Some("Checking\u{2026}".into()),
                    div(),
                    theme,
                ));
            }
            Some(Err(e)) => {
                return Some(row(
                    "Server sessions",
                    Some(e.clone()),
                    small("sess-retry", "Try again", ButtonKind::Secondary, theme).on_click(
                        cx.listener(move |this, _, _, cx| this.load_sessions(ws, true, cx)),
                    ),
                    theme,
                ));
            }
            Some(Ok(st)) => st.clone(),
        };
        let v = sessions_key_view(self.pinned_key(ws, cx).as_ref(), &st);
        let control = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .children(v.fingerprint.clone().map(|fp| {
                div()
                    .font_family(theme.mono_font.clone())
                    .text_size(px(12.0))
                    .child(fp)
            }))
            .children(v.trust.map(|key| {
                small(
                    "sess-trust",
                    "Trust the new key\u{2026}",
                    ButtonKind::Secondary,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.trust_key(ws, key, cx)))
            }));
        let r = row(v.label, Some(v.note), control, theme);
        Some(if v.trust.is_some() {
            r.text_color(theme.warning)
        } else {
            r
        })
    }

    fn set_user_sessions(
        &mut self,
        ws: WorkspaceId,
        user: uuid::Uuid,
        allowed: bool,
        cx: &mut Context<Self>,
    ) {
        if self.admin.get(&ws).is_some_and(|a| a.loading) {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, move |client, shared| async move {
            admin_set_server_sessions(&client, &shared, user, allowed).await?;
            admin_users(&client, &shared).await
        }) else {
            return;
        };
        self.admin.entry(ws).or_default().loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let a = this.admin.entry(ws).or_default();
                a.loading = false;
                match r {
                    Ok(u) => {
                        a.users = u.users;
                        a.error = None;
                    }
                    Err(e) => this.admin_failed(ws, e),
                }
                // Your own access may have changed.
                this.load_sessions(ws, true, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Loads the admin settings and users of `ws` (admins only).
    fn load_admin(&mut self, ws: WorkspaceId, force: bool, cx: &mut Context<Self>) {
        let Some((_, shared)) = ServerSessions::live_for(&self.data, ws, cx) else {
            return;
        };
        if !shared.user().is_admin {
            return;
        }
        let a = self.admin.entry(ws).or_default();
        // Loaded, or it failed: only Refresh (or an action) loads again, so
        // a failing server is not asked on every redraw.
        let tried = a.settings.is_some() || a.error.is_some();
        if a.hidden || a.loading || (tried && !force) {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            let s = admin_settings(&client, &shared).await?;
            let u = admin_users(&client, &shared).await?;
            let b = admin_backup_status(&client, &shared).await;
            Ok::<_, SyncError>((s, u.users, b))
        }) else {
            return;
        };
        self.admin.entry(ws).or_default().loading = true;
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let a = this.admin.entry(ws).or_default();
                a.loading = false;
                match r {
                    Ok((s, users, b)) => {
                        a.settings = Some(s);
                        a.users = users;
                        a.error = None;
                        this.backup_result(ws, b, cx);
                    }
                    Err(e) => this.admin_failed(ws, e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A backup status (or why there is none); polls while a backup runs.
    fn backup_result(
        &mut self,
        ws: WorkspaceId,
        r: Result<BackupStatus, SyncError>,
        cx: &mut Context<Self>,
    ) {
        let a = self.admin.entry(ws).or_default();
        match r {
            Ok(s) => {
                let running = s.running;
                a.backup = Some(s);
                a.backup_error = None;
                if running {
                    self.poll_backup(ws, cx);
                }
            }
            // An older server: no backups to show.
            Err(SyncError::Api(e)) if e.code == ErrorCode::NotFound => {
                a.backup_unsupported = true;
            }
            Err(e) => a.backup_error = Some(e.user_message()),
        }
        cx.notify();
    }

    fn set_backup(&mut self, ws: WorkspaceId, s: BackupStatus, cx: &mut Context<Self>) {
        self.backup_result(ws, Ok(s), cx);
    }

    fn backup_callback(&self, ws: WorkspaceId, cx: &mut Context<Self>) -> OnStatus {
        let weak = cx.weak_entity();
        Rc::new(move |s, cx: &mut App| {
            let _ = weak.update(cx, |this, cx| this.set_backup(ws, s, cx));
        })
    }

    fn run_backup(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            admin_backup_run(&client, &shared).await
        }) else {
            return;
        };
        let a = self.admin.entry(ws).or_default();
        a.backup_error = None;
        if let Some(b) = a.backup.as_mut() {
            b.running = true;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| match r {
                Ok(s) => this.set_backup(ws, s, cx),
                Err(e) => {
                    let a = this.admin.entry(ws).or_default();
                    if let Some(b) = a.backup.as_mut() {
                        b.running = false;
                    }
                    a.backup_error = Some(e.user_message());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Asks for the backup status every few seconds until no backup runs.
    fn poll_backup(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let a = self.admin.entry(ws).or_default();
        if a.polling {
            return;
        }
        a.polling = true;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BACKUP_POLL).await;
                let rx = this
                    .update(cx, |_, cx| {
                        session_call(&data, ws, cx, |client, shared| async move {
                            admin_backup_status(&client, &shared).await
                        })
                    })
                    .ok()
                    .flatten();
                let Some(rx) = rx else { break };
                let r = rx
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
                let running = matches!(&r, Ok(s) if s.running);
                let alive = this
                    .update(cx, |this, cx| {
                        let a = this.admin.entry(ws).or_default();
                        match r {
                            Ok(s) => a.backup = Some(s),
                            Err(e) => a.backup_error = Some(e.user_message()),
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || !running {
                    break;
                }
            }
            let _ = this.update(cx, |this, _| {
                this.admin.entry(ws).or_default().polling = false;
            });
        })
        .detach();
    }

    fn admin_failed(&mut self, ws: WorkspaceId, e: SyncError) {
        let a = self.admin.entry(ws).or_default();
        if admin_forbidden(&e) {
            a.hidden = true;
            self.note = Some("This account is not an admin on this server.".into());
        } else {
            a.error = Some(e.user_message());
        }
    }

    fn set_admin(&mut self, ws: WorkspaceId, want: AdminSettings, cx: &mut Context<Self>) {
        if self.admin.get(&ws).is_some_and(|a| a.loading) {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            admin_set_settings(&client, &shared, &want).await
        }) else {
            return;
        };
        self.admin.entry(ws).or_default().loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let a = this.admin.entry(ws).or_default();
                a.loading = false;
                match r {
                    Ok(s) => {
                        a.settings = Some(s);
                        a.error = None;
                    }
                    Err(e) => this.admin_failed(ws, e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create_invite(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        if self.admin.get(&ws).is_some_and(|a| a.loading) {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            admin_create_invite(&client, &shared).await
        }) else {
            return;
        };
        self.admin.entry(ws).or_default().loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let a = this.admin.entry(ws).or_default();
                a.loading = false;
                match r {
                    Ok(inv) => {
                        a.invite = Some(inv);
                        a.error = None;
                    }
                    Err(e) => this.admin_failed(ws, e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_user_disabled(
        &mut self,
        ws: WorkspaceId,
        user: uuid::Uuid,
        disabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.admin.get(&ws).is_some_and(|a| a.loading) {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, move |client, shared| async move {
            admin_set_disabled(&client, &shared, user, disabled).await?;
            admin_users(&client, &shared).await
        }) else {
            return;
        };
        self.admin.entry(ws).or_default().loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                let a = this.admin.entry(ws).or_default();
                a.loading = false;
                match r {
                    Ok(u) => {
                        a.users = u.users;
                        a.error = None;
                    }
                    Err(e) => this.admin_failed(ws, e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sign_out(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let Some((client, shared)) = ServerSessions::live_for(&self.data, ws, cx) else {
            return;
        };
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("Signing out\u{2026}");
        self.note = None;
        self.error = None;
        let rx = spawn_async(cx, async move { sign_out(&client, &shared).await });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                // Signed out here either way: the token is forgotten.
                if let Some(a) = this.data.read(cx).account_of(ws) {
                    ServerSessions::remove(a, cx);
                }
                this.data.update(cx, |d, cx| {
                    let _ = d.clear_server_session(ws);
                    d.set_server_status(ws, ServerStatus::SignedOut);
                    cx.notify();
                });
                this.admin.remove(&ws);
                match r {
                    Ok(()) => {
                        this.note = Some(format!(
                            "Signed out. The workspace stays on {THIS_COMPUTER} and unlocks \
                             with its master password."
                        ))
                    }
                    Err(e) => {
                        this.error = Some(format!(
                            "Signed out on {THIS_COMPUTER}, but the server could not be told: \
                             {}",
                            e.user_message()
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sign_in_again(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let (data, modals) = (self.data.clone(), self.modals.clone());
        if let Some(view) = AddWorkspaceDialog::sign_in_again(data, modals, ws, cx) {
            self.show(view, cx);
        }
    }

    fn show<V: crate::modal::ModalView>(&self, view: Entity<V>, cx: &mut Context<Self>) {
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }
}

impl WorkspacesPane {
    fn list(
        &self,
        current: Option<WorkspaceId>,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let d = self.data.read(cx);
        let mut list = div()
            .flex()
            .flex_col()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border);
        let rows: Vec<_> = d
            .workspaces()
            .iter()
            .map(|w| {
                let locked = !d.is_unlocked(w.id);
                let status = d.server_status(w.id);
                (w.clone(), locked, status)
            })
            .collect();
        for (i, (w, locked, status)) in rows.into_iter().enumerate() {
            let id = w.id;
            let selected = current == Some(id);
            let (subtitle, server) = match &w.kind {
                WorkspaceKind::Local => (format!("{THIS_COMPUTER} only \u{b7} not synced"), false),
                WorkspaceKind::Server { url } => (
                    ServerAddress::parse(url)
                        .map(|a| a.display_host())
                        .unwrap_or_else(|_| url.clone()),
                    true,
                ),
            };
            let role = ServerSessions::live_for(&self.data, id, cx)
                .map(|(_, s)| if s.user().is_admin { "Admin" } else { "Member" });
            let state = if locked {
                theme.strings.get("vault_locked", false).to_string()
            } else if server {
                account_state_text(status, false).to_string()
            } else {
                "unlocked".to_string()
            };
            let initial = w
                .name
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            list = list.child(
                div()
                    .id(("ws-row", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme.accent_soft))
                    .when(!selected, |d| d.hover(|h| h.bg(theme.bg_input)))
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .size(px(26.0))
                            .rounded(px(6.0))
                            .bg(theme.bg_input)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(initial),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(w.name.clone()))
                            .child(caption(subtitle, theme).truncate()),
                    )
                    .children(role.map(|r| pill(r, theme.accent, theme)))
                    .children(status.filter(|_| server && !locked).map(|st| {
                        crate::chrome::status_dot(status_color(st.tone(), theme), 7.0, theme)
                    }))
                    .child(caption(state, theme).flex_shrink_0())
                    .on_click(cx.listener(move |this, _, _, cx| this.select(id, cx))),
            );
        }
        list
    }

    fn account(&mut self, ws: WorkspaceId, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let (locked, status, url, name) = {
            let d = self.data.read(cx);
            let w = d.workspace(ws);
            (
                !d.is_unlocked(ws),
                d.server_status(ws),
                self.url(ws, cx).unwrap_or_default(),
                w.map(|w| w.name.clone()).unwrap_or_default(),
            )
        };
        let mut out = div().flex().flex_col();
        if locked {
            return out.child(row(
                "Unlock to manage this account",
                Some(
                    "The account\u{2019}s sign-in is stored in the workspace\u{2019}s vault."
                        .into(),
                ),
                small(
                    "acct-unlock",
                    theme.strings.get("unlock", false),
                    ButtonKind::Primary,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (data, modals) = (this.data.clone(), this.modals.clone());
                    let view = cx.new(|cx| UnlockDialog::new(data, ws, cx).with_modals(modals));
                    this.show(view, cx);
                })),
                theme,
            ));
        }
        self.load_version(ws, cx);
        let live = ServerSessions::live_for(&self.data, ws, cx);
        let signed_in = live.is_some() && status == Some(ServerStatus::SignedIn);
        let user = live.as_ref().map(|(_, s)| s.user());
        let version = self.versions.get(&ws).cloned().unwrap_or_default();
        out = out.child(row(
            "Server",
            Some(version),
            div()
                .font_family(theme.mono_font.clone())
                .text_size(px(12.5))
                .child(url),
            theme,
        ));
        out = out.child(row(
            "Account",
            None,
            div().child(
                user.as_ref()
                    .map(|u| opnterm_sync::server_text(&u.email))
                    .unwrap_or(name),
            ),
            theme,
        ));
        let state = account_state_text(status, false);
        let busy = self.busy.is_some();
        let status_control = match status {
            Some(ServerStatus::SignedOut) => Some(
                small(
                    "acct-sign-in",
                    "Sign in again\u{2026}",
                    ButtonKind::Primary,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.sign_in_again(ws, cx))),
            ),
            Some(ServerStatus::Offline) => Some(
                small("acct-retry", "Try again", ButtonKind::Secondary, theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.versions.remove(&ws);
                        this.sessions.remove(&ws);
                        retry(&this.data.clone(), ws, cx);
                    }),
                ),
            ),
            _ => None,
        };
        out = out.child(row(
            "Status",
            None,
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .children(status.map(|st| {
                    crate::chrome::status_dot(status_color(st.tone(), theme), 8.0, theme)
                }))
                .child(state)
                .children(status_control),
            theme,
        ));
        if signed_in {
            out = out.children(self.sessions_row(ws, cx, theme));
            // Running sessions, kept hosts and scheduled snippets are on
            // the Server tab, as on the web page's Server page (#86).
            if matches!(self.sessions.get(&ws), Some(Some(Ok(st))) if st.allowed) {
                out = out.child(row(
                    "Running sessions, kept hosts and scheduled snippets",
                    Some("On the Server tab, beside Dashboard and Discovery.".into()),
                    small("open-server", "Open Server", ButtonKind::Secondary, theme).on_click(
                        |_, window, cx| window.dispatch_action(Box::new(crate::OpenServer), cx),
                    ),
                    theme,
                ));
            }
        }
        out = out.child(self.sync_group(ws, signed_in, cx, theme));
        if signed_in && let Some(g) = self.push_group(ws, cx, theme) {
            out = out.child(g);
        }
        let need = |b: gpui::Stateful<gpui::Div>| if signed_in && !busy { b } else { disabled(b) };
        let totp_on = user.as_ref().is_some_and(|u| u.totp_enabled);
        let totp_button = if totp_on {
            need(small(
                "acct-2fa-off",
                "Turn off\u{2026}",
                ButtonKind::Secondary,
                theme,
            ))
            .when(signed_in && !busy, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    let data = this.data.clone();
                    let view = cx.new(|cx| TwoFactorOffDialog::new(data, ws, cx));
                    this.show(view, cx);
                }))
            })
        } else {
            need(small(
                "acct-2fa-on",
                "Set up\u{2026}",
                ButtonKind::Secondary,
                theme,
            ))
            .when(signed_in && !busy, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    let data = this.data.clone();
                    let view = cx.new(|cx| TwoFactorDialog::new(data, ws, cx));
                    this.show(view, cx);
                }))
            })
        };
        let offline_note = (!signed_in).then(|| "Available while signed in.".to_string());
        out = out
            .child(row(
                if totp_on {
                    "Two-factor sign-in: on"
                } else {
                    "Two-factor sign-in: off"
                },
                offline_note.clone().or(Some(
                    "A code from an authenticator app at every sign-in.".into(),
                )),
                totp_button,
                theme,
            ))
            .child(row(
                "Master password",
                offline_note.clone().or(Some(
                    "Changed on the server too; your other computers are signed out.".into(),
                )),
                need(small(
                    "acct-password",
                    "Change\u{2026}",
                    ButtonKind::Secondary,
                    theme,
                ))
                .when(signed_in && !busy, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        let (data, modals) = (this.data.clone(), this.modals.clone());
                        let view = cx.new(|cx| ServerPasswordDialog::new(data, modals, ws, cx));
                        this.show(view, cx);
                    }))
                }),
                theme,
            ))
            .child(row(
                "Sign out",
                Some(
                    "Ends this computer\u{2019}s session. The workspace stays here and unlocks \
                     offline; sign in again any time."
                        .into(),
                ),
                need(small(
                    "acct-sign-out",
                    "Sign out",
                    ButtonKind::Secondary,
                    theme,
                ))
                .when(signed_in && !busy, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| this.sign_out(ws, cx)))
                }),
                theme,
            ));
        out = out.child(row(
            "Remove from this computer",
            Some(
                "Signs out and removes this account and all its workspaces from this computer \
                 only. The server keeps everything; sign in again to get them back."
                    .into(),
            ),
            small(
                "acct-remove",
                "Remove\u{2026}",
                ButtonKind::Secondary,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.remove_account(ws, cx))),
            theme,
        ));
        if let Some(b) = self.busy {
            out = out.child(caption(b, theme).pt(px(8.0)));
        }
        out
    }

    /// Sync: its state with "Sync now", the conflict notices (Restore /
    /// Dismiss), items that could not be uploaded, and "Copy from Local".
    fn sync_group(
        &mut self,
        ws: WorkspaceId,
        signed_in: bool,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let mut out = div().flex().flex_col();
        let Some(a) = self.data.read(cx).account_of(ws) else {
            return out;
        };
        let status = SyncRunner::status(a, cx);
        let (count, conflicts, rejected, locals) = {
            let d = self.data.read(cx);
            let rejected: Vec<String> = SyncRunner::rejected(a, cx)
                .into_iter()
                .map(|(id, code)| format!("{} - {}", d.record_label(a, id), rejected_text(code)))
                .collect();
            let locals: Vec<(WorkspaceId, String, bool)> = d
                .workspaces()
                .iter()
                .filter(|w| matches!(w.kind, WorkspaceKind::Local))
                .map(|w| (w.id, w.name.clone(), d.is_unlocked(w.id)))
                .collect();
            (
                d.synced_count(a),
                d.conflicts(ws).unwrap_or_default(),
                rejected,
                locals,
            )
        };
        let state = match &status {
            Some(SyncStatus::Syncing) => "Syncing\u{2026}".to_string(),
            Some(SyncStatus::Moving) => "Switching over\u{2026}".into(),
            Some(SyncStatus::Offline) => {
                "Offline - changes will sync when the server is reachable".into()
            }
            Some(SyncStatus::Error(m)) => m.clone(),
            Some(SyncStatus::NeedsTabsClosed) => {
                "A workspace deleted on another device still has tabs open here.".into()
            }
            Some(SyncStatus::Idle { last: Some(t) }) => format!("Synced at {}", clock(*t)),
            Some(SyncStatus::Idle { last: None }) | None if signed_in => "Not synced yet".into(),
            _ => "Syncs while signed in".into(),
        };
        let running = SyncRunner::is_running(a, cx);
        let button = small("sync-now", "Sync now", ButtonKind::Secondary, theme);
        let button = if signed_in && !running {
            button.on_click(cx.listener(move |this, _, _, cx| {
                sync_now(&this.data.clone(), a, cx);
                cx.notify();
            }))
        } else {
            disabled(button)
        };
        out = out.child(row(
            "Sync",
            Some(format!(
                "{state} \u{b7} {count} item{} on the server",
                if count == 1 { "" } else { "s" }
            )),
            button,
            theme,
        ));
        if let Some((note, declined)) = SyncRunner::hand_over_note(a, cx) {
            let control = div().when(declined, |d| {
                d.child(
                    small(
                        "hand-over",
                        "Switch over\u{2026}",
                        ButtonKind::Secondary,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        ask_hand_over_again(&this.data.clone(), a, cx);
                        cx.notify();
                    })),
                )
            });
            out = out.child(
                row("Not switched over yet", Some(note), control, theme).text_color(theme.warning),
            );
        }
        if !conflicts.is_empty() {
            let n_conflicts = conflicts.len();
            let mut list = div().flex().flex_col();
            for (i, (id, n)) in conflicts.into_iter().enumerate() {
                let restore_label = match n.reason {
                    ConflictReason::BothEdited => "Restore",
                    ConflictReason::DeletedElsewhere => "Delete",
                };
                list = list.child(row(
                    &n.label,
                    Some(format!(
                        "{} \u{b7} {}",
                        conflict_reason_text(n.reason),
                        clock(n.at)
                    )),
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(6.0))
                        .child(
                            small_i(
                                ("conflict-restore", i),
                                restore_label,
                                ButtonKind::Secondary,
                                theme,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let r = this.data.update(cx, |d, cx| {
                                        let r = d.restore_conflict(ws, id);
                                        cx.notify();
                                        r
                                    });
                                    this.error = r.err().map(|e| e.to_string());
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            small_i(("conflict-dismiss", i), "Dismiss", ButtonKind::Ghost, theme)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let r = this.data.update(cx, |d, cx| {
                                        let r = d.dismiss_conflict(ws, id);
                                        cx.notify();
                                        r
                                    });
                                    this.error = r.err().map(|e| e.to_string());
                                    cx.notify();
                                })),
                        ),
                    theme,
                ));
            }
            out = out
                .child(
                    div()
                        .pt(px(14.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("Conflicts ({n_conflicts})")),
                )
                .child(caption(
                    "Both devices changed the same thing; the later change was kept. \
                     Restore puts this version back.",
                    theme,
                ))
                .child(list);
        }
        if !rejected.is_empty() {
            out = out.child(row(
                "Not synced",
                Some(format!(
                    "{} - kept on {THIS_COMPUTER} only.",
                    rejected.join("; ")
                )),
                div(),
                theme,
            ));
        }
        for (i, (local, name, unlocked)) in locals.into_iter().enumerate() {
            let control = if unlocked {
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(
                        small_i(
                            ("copy-local", i),
                            "Copy\u{2026}",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.copy_from_local(local, ws, cx)),
                        ),
                    )
                    .child(
                        small_i(
                            ("move-local", i),
                            "Move\u{2026}",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.move_from_local(local, ws, cx)),
                        ),
                    )
                    .into_any_element()
            } else {
                small_i(
                    ("copy-local-unlock", i),
                    theme.strings.get("unlock", false),
                    ButtonKind::Secondary,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let data = this.data.clone();
                    let view = cx.new(|cx| UnlockDialog::new(data, local, cx));
                    this.show(view, cx);
                }))
                .into_any_element()
            };
            out = out.child(row(
                &format!("Copy or move from {name}"),
                Some(format!(
                    "Copies its folders, hosts, credentials, snippets and host keys into this \
                     workspace, where they sync. Copy leaves {name} as it is; Move then \
                     deletes its hosts and folders there, so each host lives in one place."
                )),
                control,
                theme,
            ));
        }
        out
    }

    /// "Remove from this computer": signs the account out here and drops
    /// it with its workspaces (local only).
    fn remove_account(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let Some(a) = self.data.read(cx).account_of(ws) else {
            return;
        };
        let email = self
            .data
            .read(cx)
            .account(a)
            .map(|r| r.email.clone())
            .unwrap_or_default();
        let data = self.data.clone();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Remove {email} from this computer?"),
                "Its workspaces disappear from this computer. Your other computers and the \
                 server keep them.",
                "Remove",
                move |cx| {
                    crate::server_sessions::sign_out_here(&data, a, cx);
                    data.update(cx, |d, cx| {
                        let r = d.remove_account(a);
                        cx.notify();
                        r
                    })
                    .map_err(|e| e.to_string())
                },
                cx,
            )
        });
        self.selected = None;
        self.show(view, cx);
    }

    /// "Move from Local…" (#88): the hosts and folders go into `target`,
    /// then are deleted from `source`.
    fn move_from_local(
        &mut self,
        source: WorkspaceId,
        target: WorkspaceId,
        cx: &mut Context<Self>,
    ) {
        let (name, target_name, hosts) = {
            let d = self.data.read(cx);
            let name = |w| d.workspace(w).map(|w| w.name.clone()).unwrap_or_default();
            let hosts = d.snapshot(source).map_or(0, |s| s.hosts.len());
            (name(source), name(target), hosts)
        };
        let body = format!(
            "{hosts} host{} and their folders, credentials and host keys go into \
             {target_name}, then the hosts and folders are deleted from {name}. Its \
             credentials and snippets stay there too.",
            plural(hosts),
        );
        let data = self.data.clone();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Move from {name}?"),
                body,
                "Move",
                move |cx| {
                    data.update(cx, |d, cx| {
                        let r = d.move_to(source, target, &Selection::default(), None);
                        cx.notify();
                        r
                    })
                    .map(|_| ())
                    .map_err(|e| e.to_string())
                },
                cx,
            )
            .safe()
        });
        self.show(view, cx);
    }

    /// "Copy from Local…": what will be copied, then the copy.
    fn copy_from_local(
        &mut self,
        source: WorkspaceId,
        target: WorkspaceId,
        cx: &mut Context<Self>,
    ) {
        let (preview, name, target_name) = {
            let d = self.data.read(cx);
            let (Some(src), Some(dst)) = (d.snapshot(source), d.snapshot(target)) else {
                return;
            };
            let bundle = export_bundle(src, &Selection::default(), true);
            (
                preview_import(&bundle, dst),
                d.workspace(source)
                    .map(|w| w.name.clone())
                    .unwrap_or_default(),
                d.workspace(target)
                    .map(|w| w.name.clone())
                    .unwrap_or_default(),
            )
        };
        let already = match preview.conflicts.len() {
            0 => String::new(),
            1 => format!(" 1 host is in {target_name} already and stays as it is."),
            n => format!(" {n} hosts are in {target_name} already and stay as they are."),
        };
        let body = format!(
            "{} folder{}, {} host{}, {} credential{} and {} snippet{} from {name} into \
             {target_name}.{already} {name} is left as it is; delete it when you are happy.",
            preview.folders,
            plural(preview.folders),
            preview.hosts,
            plural(preview.hosts),
            preview.credentials,
            plural(preview.credentials),
            preview.snippets,
            plural(preview.snippets),
        );
        let data = self.data.clone();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Copy from {name}?"),
                body,
                "Copy",
                move |cx| {
                    data.update(cx, |d, cx| {
                        let r = d.copy_from_local(source, target, &Selection::default());
                        cx.notify();
                        r
                    })
                    .map(|_| ())
                    .map_err(|e| e.to_string())
                },
                cx,
            )
            .safe()
        });
        self.show(view, cx);
    }

    /// An admin's link to the server's web page, where its users, invites,
    /// sign-in rules, features, backups and tunnels are managed.
    fn manage_server_group(
        &mut self,
        ws: WorkspaceId,
        part: AdminPart,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let url = self.url(ws, cx).unwrap_or_default();
        let host = ServerAddress::parse(&url)
            .map(|a| a.display_host())
            .unwrap_or_default();
        let page = format!("{}/", url.trim_end_matches('/'));
        div().flex().flex_col().child(row(
            &format!("{host} server settings"),
            Some(format!(
                "You\u{2019}re an admin on {host}. {} are managed on the server\u{2019}s web \
                 page.",
                part.managed_text()
            )),
            small(
                "adm-manage",
                "Manage server\u{2026}",
                ButtonKind::Primary,
                theme,
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                crate::settings::open_link(&page, cx);
            })),
            theme,
        ))
    }

    fn admin_group(
        &mut self,
        ws: WorkspaceId,
        part: AdminPart,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> Option<gpui::Div> {
        let (_, shared) = ServerSessions::live_for(&self.data, ws, cx)?;
        let me = shared.user();
        if !me.is_admin {
            return None;
        }
        match self.web_admin.get(&ws) {
            Some(true) => return Some(self.manage_server_group(ws, part, cx, theme)),
            Some(false) => {}
            // Not known yet (checking, or the server is not reachable).
            None => return None,
        }
        // An older server: the app's own admin controls.
        // Your two-factor changed since the list was loaded: reload once.
        let a = self.admin.entry(ws).or_default();
        let stale = a.totp_seen.is_some_and(|t| t != me.totp_enabled);
        a.totp_seen = Some(me.totp_enabled);
        self.load_admin(ws, stale, cx);
        let a = self.admin.get(&ws)?;
        if a.hidden {
            return None;
        }
        let host = self
            .url(ws, cx)
            .and_then(|u| ServerAddress::parse(&u).ok())
            .map(|a| a.display_host())
            .unwrap_or_default();
        let mut g = div().flex().flex_col();
        if part == AdminPart::Updates {
            let version = self.versions.get(&ws).cloned().unwrap_or_default();
            g = g.child(row(
                "Server information",
                Some(version),
                div()
                    .font_family(theme.mono_font.clone())
                    .text_size(px(12.5))
                    .child(self.url(ws, cx).unwrap_or_default()),
                theme,
            ));
        }
        let a = self.admin.get(&ws)?;
        let loading = a.loading;
        if let Some(s) = a.settings.clone() {
            let reg = s.registration_open;
            let tfa = s.require_2fa;
            if part == AdminPart::Users {
                g = g
                    .child(row(
                        "Allow new users to register",
                        Some(
                            "When off, people can only join with an invite link from an admin."
                                .into(),
                        ),
                        switch("adm-reg", reg, !loading, theme).when(!loading, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.set_admin(
                                    ws,
                                    AdminSettings {
                                        account_unlock: None,
                                        history_days: None,
                                        session_limits: None,
                                        registration_open: !reg,
                                        require_2fa: tfa,
                                        web_client: None,
                                        server_sessions: None,
                                        signin_animation: None,
                                        update_check: None,
                                        server_sessions_new_accounts: None,
                                        discovery: None,
                                        remember_days: None,
                                        monitoring: None,
                                        device_unlock: None,
                                    },
                                    cx,
                                )
                            }))
                        }),
                        theme,
                    ))
                    .child(row(
                        "Require two-factor for everyone",
                        Some(
                            "Users without it set it up at their next sign-in; nobody can turn it \
                         off while this is on."
                                .into(),
                        ),
                        switch("adm-2fa", tfa, !loading, theme).when(!loading, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.set_admin(
                                    ws,
                                    AdminSettings {
                                        account_unlock: None,
                                        history_days: None,
                                        session_limits: None,
                                        registration_open: reg,
                                        require_2fa: !tfa,
                                        web_client: None,
                                        server_sessions: None,
                                        signin_animation: None,
                                        update_check: None,
                                        server_sessions_new_accounts: None,
                                        discovery: None,
                                        remember_days: None,
                                        monitoring: None,
                                        device_unlock: None,
                                    },
                                    cx,
                                )
                            }))
                        }),
                        theme,
                    ));
            }
            // None: the server has no web client files (or predates them).
            if let Some(web) = s.web_client.filter(|_| part == AdminPart::Features) {
                let url = self.url(ws, cx).unwrap_or_default();
                g = g.child(row(
                    "Browser terminals",
                    Some(format!(
                        "Lets people open sessions and files on this server's web page \
                         ({}/app/). Encryption still happens in their browser; the server \
                         never sees passwords or keys, but it connects to their hosts for them \
                         and logs which ones. On older servers this also turns the page off.",
                        url.trim_end_matches('/')
                    )),
                    switch("adm-web", web, !loading, theme).when(!loading, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.set_admin(
                                ws,
                                AdminSettings {
                                    account_unlock: None,
                                    history_days: None,
                                    session_limits: None,
                                    registration_open: reg,
                                    require_2fa: tfa,
                                    web_client: Some(!web),
                                    server_sessions: None,
                                    signin_animation: None,
                                    update_check: None,
                                    server_sessions_new_accounts: None,
                                    discovery: None,
                                    remember_days: None,
                                    monitoring: None,
                                    device_unlock: None,
                                },
                                cx,
                            )
                        }))
                    }),
                    theme,
                ));
            }
            // None: the server predates server sessions.
            if let Some(p) = s.server_sessions.filter(|_| part == AdminPart::Sessions) {
                let set = move |policy: opnterm_proto::server_sessions::Policy| AdminSettings {
                    account_unlock: None,
                    history_days: None,
                    session_limits: None,
                    registration_open: reg,
                    require_2fa: tfa,
                    web_client: None,
                    server_sessions: Some(policy),
                    signin_animation: None,
                    update_check: None,
                    server_sessions_new_accounts: None,
                    discovery: None,
                    remember_days: None,
                    monitoring: None,
                    device_unlock: None,
                };
                g = g
                    .child(row(
                        "Server sessions",
                        Some(
                            "Lets users you allow have this server run SSH and Telnet sessions \
                             for hosts they choose, so a session survives a closed browser. The \
                             credential is handed over per session and forgotten when it \
                             starts. Needs OPNTERM_SESSIONS_KEY."
                                .into(),
                        ),
                        switch("adm-sess", p.per_session, !loading, theme).when(!loading, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                let policy = opnterm_proto::server_sessions::Policy {
                                    per_session: !p.per_session,
                                    // Level 2 needs level 1.
                                    stored: p.stored && !p.per_session,
                                };
                                this.set_admin(ws, set(policy), cx)
                            }))
                        }),
                        theme,
                    ))
                    .child(row(
                        "Credentials kept on the server",
                        Some(
                            "Also lets allowed users have the server keep a host\u{2019}s \
                             credential, so sessions start and reconnect without their device. \
                             Someone who takes over the running server can use those \
                             credentials."
                                .into(),
                        ),
                        switch("adm-sess-2", p.stored, !loading && p.per_session, theme).when(
                            !loading && p.per_session,
                            |b| {
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    let policy = opnterm_proto::server_sessions::Policy {
                                        per_session: true,
                                        stored: !p.stored,
                                    };
                                    this.set_admin(ws, set(policy), cx)
                                }))
                            },
                        ),
                        theme,
                    ));
            }
        }
        if part == AdminPart::Users {
            let invite_btn = small(
                "adm-invite",
                "Create invite link",
                ButtonKind::Secondary,
                theme,
            );
            g = g.child(row(
                "Invite someone",
                Some("A link for one new account. It works once and for 7 days.".into()),
                if loading {
                    disabled(invite_btn)
                } else {
                    invite_btn
                        .on_click(cx.listener(move |this, _, _, cx| this.create_invite(ws, cx)))
                },
                theme,
            ));
            let workspace_url = self.url(ws, cx).unwrap_or_default();
            let invite = a
                .invite
                .clone()
                .map(|inv| (invite_link_view(&inv.url, &workspace_url), inv.expires_at));
            if let Some((Err(e), _)) = &invite {
                g = g.child(error_text(e.clone(), theme));
            }
            if let Some((Ok(view), expires_at)) = invite {
                let url = view.url.clone();
                g = g.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .py(px(8.0))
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
                                        .p(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(theme.bg_input)
                                        .font_family(theme.mono_font.clone())
                                        .text_size(px(12.0))
                                        .truncate()
                                        .child(view.url.clone()),
                                )
                                .child(
                                    small("adm-invite-copy", "Copy", ButtonKind::Secondary, theme)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                url.clone(),
                                            ));
                                            this.note = Some("Invite link copied.".into());
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(caption(invite_expiry_text(expires_at), theme))
                        .children(
                            view.warning.map(|w| {
                                div().text_size(px(12.0)).text_color(theme.warning).child(w)
                            }),
                        ),
                );
            }
        }
        let kept_on = a
            .settings
            .as_ref()
            .and_then(|s| s.server_sessions)
            .is_some_and(|p| p.stored);
        if kept_on && part == AdminPart::Sessions {
            g = g.child(self.admin_tunnels_group(ws, cx, theme));
        }
        if part == AdminPart::Updates
            && let Some(b) = self.backup_group(ws, &host, loading, cx, theme)
        {
            g = g.child(b);
        }
        let a = self.admin.get(&ws)?;
        let rows = admin_rows(&a.users, me.id);
        let sessions_on = a
            .settings
            .as_ref()
            .and_then(|s| s.server_sessions)
            .is_some_and(|p| p.per_session || p.stored);
        let mut users = div().flex().flex_col().pt(px(10.0)).child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .child(div().flex_1().child(format!("Users ({})", rows.len())))
                .child(
                    small("adm-refresh", "Refresh", ButtonKind::Ghost, theme).when(!loading, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| this.load_admin(ws, true, cx)))
                    }),
                ),
        );
        for (i, r) in rows.into_iter().enumerate() {
            let (id, action) = (r.id, r.action);
            let (sess_label, sess_allow) = r.sessions_action;
            users = users.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .py(px(7.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(if r.you {
                                format!("{} (you)", r.email)
                            } else {
                                r.email.clone()
                            }))
                            .child(caption(
                                format!("{} \u{b7} {}", r.details, r.created),
                                theme,
                            )),
                    )
                    .when(sessions_on, |row| {
                        let b = button(("adm-user-sess", i), sess_label, ButtonKind::Ghost, theme)
                            .h(px(28.0));
                        row.child(if loading {
                            disabled(b)
                        } else {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.set_user_sessions(ws, id, sess_allow, cx)
                            }))
                        })
                    })
                    .children(action.map(|(label, disable)| {
                        let b = button(("adm-user", i), label, ButtonKind::Secondary, theme)
                            .h(px(28.0));
                        if loading {
                            disabled(b)
                        } else {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.set_user_disabled(ws, id, disable, cx)
                            }))
                        }
                    })),
            );
        }
        if part == AdminPart::Users {
            g = g.child(users);
        }
        if loading {
            g = g.child(caption("Working\u{2026}", theme).pt(px(6.0)));
        }
        if let Some(e) = a.error.clone() {
            g = g.child(error_text(e, theme));
        }
        Some(g)
    }
}

impl WorkspacesPane {
    /// Server backups: status, Back up now, where and when, the key, and
    /// the backups kept. None for a server without backups.
    fn backup_group(
        &mut self,
        ws: WorkspaceId,
        host: &str,
        loading: bool,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> Option<gpui::Div> {
        let a = self.admin.get(&ws)?;
        if a.backup_unsupported {
            return None;
        }
        let mut g = div().flex().flex_col().pt(px(14.0)).child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Backups"),
        );
        let Some(s) = a.backup.clone() else {
            return Some(match a.backup_error.clone() {
                Some(e) => g.child(error_text(e, theme)),
                None => g.child(caption("Loading\u{2026}", theme)),
            });
        };
        let summary = backup_summary(&s);
        let ready = s.settings.is_some() && s.key_id.is_some();
        let now_btn = small("bk-now", "Back up now", ButtonKind::Primary, theme);
        let now_btn = if ready && !s.running && !loading {
            now_btn.on_click(cx.listener(move |this, _, _, cx| this.run_backup(ws, cx)))
        } else {
            disabled(now_btn)
        };
        g = g.child(row(
            &summary.text,
            summary.detail.clone(),
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(crate::chrome::status_dot(
                    status_color(summary.tone, theme),
                    8.0,
                    theme,
                ))
                .child(now_btn),
            theme,
        ));
        let now = chrono::Utc::now().timestamp();
        let where_when = match &s.settings {
            Some(set) => format!(
                "{} \u{b7} {} \u{b7} keeps {}",
                target_text(&set.target),
                schedule_text(&set.schedule, now),
                set.keep
            ),
            None => "Not chosen yet.".into(),
        };
        let local_note = s
            .settings
            .as_ref()
            .filter(|set| set.target == opnterm_proto::BackupTarget::Local && !s.local_available)
            .map(|_| {
                " The server\u{2019}s backup folder is missing or not writable: set \
                 OPNTERM_BACKUP_DIR and re-run the installer."
            })
            .unwrap_or("");
        let status_for_dialog = s.clone();
        g = g.child(row(
            "Where and when",
            Some(format!("{where_when}{local_note}")),
            small(
                "bk-settings",
                if s.settings.is_some() {
                    "Change\u{2026}"
                } else {
                    "Set up\u{2026}"
                },
                ButtonKind::Secondary,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let (data, on) = (this.data.clone(), this.backup_callback(ws, cx));
                let st = status_for_dialog.clone();
                let view = cx.new(|cx| BackupSettingsDialog::new(data, ws, &st, on, cx));
                this.show(view, cx);
            })),
            theme,
        ));
        let has_key = s.key_id.is_some();
        let key_note = match (&s.key_id, s.key_created_at) {
            (Some(id), Some(at)) => format!(
                "Key {id}, created {}. Needed to restore; the server can\u{2019}t show it again.",
                chrono::DateTime::from_timestamp(at, 0)
                    .map(|d| d
                        .with_timezone(&chrono::Local)
                        .format("%-d %b %Y")
                        .to_string())
                    .unwrap_or_default()
            ),
            _ => "No key yet: backups can\u{2019}t run without one.".into(),
        };
        let host = host.to_string();
        g = g.child(row(
            "Backup key",
            Some(key_note),
            small(
                "bk-key",
                if has_key {
                    "New key\u{2026}"
                } else {
                    "Create\u{2026}"
                },
                ButtonKind::Secondary,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let (data, on) = (this.data.clone(), this.backup_callback(ws, cx));
                let h = host.clone();
                let view = cx.new(|cx| BackupKeyDialog::new(data, ws, h, has_key, on, cx));
                this.show(view, cx);
            })),
            theme,
        ));
        let rows = backup_rows(&s);
        if !rows.is_empty() {
            let mut list = div().flex().flex_col().py(px(6.0));
            for (when, size) in rows {
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .py(px(3.0))
                        .child(div().flex_1().child(when))
                        .child(caption(size, theme)),
                );
            }
            g = g.child(list);
        }
        g = g.child(caption(
            "To restore, stop the server and run install.sh --restore <backup file> on its \
             machine. You\u{2019}ll need the backup key.",
            theme,
        ));
        if let Some(e) = self.admin.get(&ws).and_then(|a| a.backup_error.clone()) {
            g = g.child(error_text(e, theme));
        }
        Some(g)
    }
}

impl WorkspacesPane {
    /// One admin page of Settings, for the first server workspace the
    /// signed-in user is an admin of.
    fn render_admin(
        &mut self,
        part: AdminPart,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let Some(ws) = server_access(&self.data, cx).1 else {
            return div().child(caption(
                "Sign in to a server workspace as an admin to manage its server.",
                theme,
            ));
        };
        self.load_version(ws, cx);
        let shown = self.admin_group(ws, part, cx, theme);
        let waiting = shown.is_none();
        div()
            .flex()
            .flex_col()
            .children(shown)
            .when(waiting, |d| {
                d.child(caption("Asking the server\u{2026}", theme))
            })
            .children(self.note.clone().map(|n| caption(n, theme).pt(px(8.0))))
            .children(self.error.clone().map(|e| error_text(e, theme)))
    }
}

impl Render for WorkspacesPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        if self.page {
            return self.render_page(cx, &theme);
        }
        if let PaneView::Admin(part) = self.view {
            return self.render_admin(part, cx, &theme);
        }
        let current = self.current(cx);
        let list = self.list(current, cx, &theme);
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .pt(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .pb(px(8.0))
                    .child(div().flex_1().child(caption(
                        "Each workspace has its own vault and master password.",
                        &theme,
                    )))
                    .child(
                        small(
                            "ws-add",
                            "Add workspace\u{2026}",
                            ButtonKind::Primary,
                            &theme,
                        )
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(crate::AddWorkspace), cx)
                        }),
                    ),
            )
            .child(list);
        let Some(ws) = current else {
            return out;
        };
        let server = self.url(ws, cx).is_some();
        out = out.child(
            div()
                .pt(px(18.0))
                .text_size(px(15.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(
                    self.data
                        .read(cx)
                        .workspace(ws)
                        .map(|w| w.name.clone())
                        .unwrap_or_default(),
                ),
        );
        if server {
            let account = self.account(ws, cx, &theme);
            out = out.child(account);
        } else {
            out = out.child(caption(
                format!(
                    "Stays on {THIS_COMPUTER}; nothing is sent anywhere. Change its master \
                     password under Security."
                ),
                &theme,
            ));
        }
        out.children(self.note.clone().map(|n| caption(n, &theme).pt(px(8.0))))
            .children(self.error.clone().map(|e| error_text(e, &theme)))
    }
}
