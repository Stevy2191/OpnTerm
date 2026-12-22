// SPDX-License-Identifier: GPL-3.0-or-later
//! The Credentials page (mockups `DesktopCredentials.dc.html` and
//! `DesktopCredentialNew.dc.html`): the list of a workspace's credentials on
//! the left, the selected one on the right, and the new/edit credential
//! dialog. Rows and the detail come from `opnterm_core::credentials`.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use opnterm_core::credentials::{
    CredentialFilter, DefaultFor, credential_detail, credential_rows, duplicate_name,
    install_command, install_result,
};
use opnterm_core::ids::{CredentialId, HostId, WorkspaceId};
use opnterm_core::model::{Credential, CredentialChoice, CredentialKind, Protocol};
use opnterm_core::secret::Secret;
use opnterm_ssh::agent::detect_agent_sockets;
use opnterm_ssh::keys::{KeyType, generate_key, key_info};
use opnterm_state::{
    AppData, CredentialDraft, InstallOutcome, SignInKind, connect_plan, credential_usage,
    private_key_kind, private_key_label, used_by_label, winning_credential,
};

use crate::connector::ConnectorHandle;
use crate::dialogs::{ConfirmDialog, Dismissed};
use crate::folder_panel::FolderPanel;
use crate::host_editor::HostEditor;
use crate::icons::{credential_kind, icon};
use crate::modal::ModalLayer;
use crate::server_close::toast;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, error_text, modal_footer, modal_panel, modal_room,
    segment, segments,
};

/// Called with the id of a credential once the dialog saved it.
type Saved = Box<dyn Fn(CredentialId, &mut App)>;

/// Width of the list column.
const LIST_WIDTH: f32 = 300.0;
/// Width of the labels in the detail pane and the dialog.
const LABEL_WIDTH: f32 = 150.0;

/// The Credentials page of one window: one workspace's credentials.
pub struct CredentialsView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workspace: WorkspaceId,
    filter: CredentialFilter,
    search: Entity<TextField>,
    selected: Option<CredentialId>,
    _subs: Vec<Subscription>,
}

impl CredentialsView {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| TextField::new("", cx).placeholder("Search name or username"));
        let subs = vec![
            cx.observe(&data, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |_, _, ev, cx| {
                if matches!(ev, TextFieldEvent::Changed) {
                    cx.notify();
                }
            }),
        ];
        CredentialsView {
            data,
            modals,
            workspace,
            filter: CredentialFilter::All,
            search,
            selected: None,
            _subs: subs,
        }
    }

    /// Shows another workspace's credentials.
    pub fn set_workspace(&mut self, w: WorkspaceId, cx: &mut Context<Self>) {
        if self.workspace != w {
            self.workspace = w;
            self.selected = None;
            cx.notify();
        }
    }

    pub fn workspace(&self) -> WorkspaceId {
        self.workspace
    }

    fn edit(&mut self, id: Option<CredentialId>, cx: &mut Context<Self>) {
        let (data, modals, w) = (self.data.clone(), self.modals.clone(), self.workspace);
        let me = cx.weak_entity();
        let view = cx.new(|cx| {
            CredentialDialog::new(data, modals, w, id, cx).on_saved(move |id, cx| {
                let _ = me.update(cx, |v, cx| {
                    v.selected = Some(id);
                    v.filter = CredentialFilter::All;
                    cx.notify();
                });
            })
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn snapshot(
        &self,
        cx: &App,
    ) -> Option<(
        opnterm_core::model::Workspace,
        opnterm_core::repo::WorkspaceSnapshot,
    )> {
        let d = self.data.read(cx);
        Some((
            d.workspace(self.workspace)?.clone(),
            d.snapshot(self.workspace)?.clone(),
        ))
    }

    fn duplicate(&mut self, id: CredentialId, cx: &mut Context<Self>) {
        let Some((_, snap)) = self.snapshot(cx) else {
            return;
        };
        let Some(base) = snap.credentials.iter().find(|c| c.id == id) else {
            return;
        };
        let names: Vec<String> = snap.credentials.iter().map(|c| c.name.clone()).collect();
        let mut copy = base.clone();
        copy.id = CredentialId::new();
        copy.name = duplicate_name(&names, &base.name);
        let new_id = copy.id;
        let saved = self.data.update(cx, |d, cx| {
            let r = d.save_credential(&copy);
            cx.notify();
            r
        });
        match saved {
            Ok(()) => {
                self.selected = Some(new_id);
                self.filter = CredentialFilter::All;
                self.search.update(cx, |f, cx| f.set_text("", cx));
                cx.notify();
            }
            Err(e) => toast(format!("Could not duplicate: {e}"), None, cx),
        }
    }

    /// Delete with the usual warning; afterwards the page moves to the next
    /// row (the one below, else the one above).
    fn delete(&mut self, id: CredentialId, next: Option<CredentialId>, cx: &mut Context<Self>) {
        let Some((_, snap)) = self.snapshot(cx) else {
            return;
        };
        let Some(base) = snap.credentials.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        let me = cx.weak_entity();
        confirm_delete(
            &self.data,
            &self.modals,
            self.workspace,
            base,
            move |cx| {
                let _ = me.update(cx, |v, cx| {
                    v.selected = next;
                    cx.notify();
                });
            },
            cx,
        );
    }

    fn open_host(&mut self, host: HostId, cx: &mut Context<Self>) {
        let (data, modals, w) = (self.data.clone(), self.modals.clone(), self.workspace);
        let view = cx.new(|cx| HostEditor::new(data, modals, w, Some(host), None, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn open_install(&mut self, id: CredentialId, cx: &mut Context<Self>) {
        let (data, modals, w) = (self.data.clone(), self.modals.clone(), self.workspace);
        let view = cx.new(|cx| InstallDialog::new(data, w, id, cx));
        modals.update(cx, |m, cx| m.show(view, cx));
    }
}

/// The Credentials page in a dialog, for the host editor's "Credentials…"
/// button: the editor is a modal, so the page cannot be used from its tab.
pub struct CredentialsDialog {
    view: Entity<CredentialsView>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for CredentialsDialog {}

impl Focusable for CredentialsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CredentialsDialog {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> Self {
        CredentialsDialog {
            view: cx.new(|cx| CredentialsView::new(data, modals, workspace, cx)),
            focus: cx.focus_handle(),
        }
    }
}

impl Render for CredentialsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let height = (modal_room(window) - px(40.0)).min(px(640.0));
        backdrop().child(
            modal_panel(1040.0, &theme)
                .track_focus(&self.focus)
                .h(height)
                .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.emit(Dismissed);
                    }
                }))
                .child(div().flex_1().min_h_0().child(self.view.clone()))
                .child(
                    modal_footer(&theme).child(div().flex_1()).child(
                        button("done", "Done", ButtonKind::Secondary, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    ),
                ),
        )
    }
}

/// The "Delete …?" warning for `base`, naming the folders and hosts that use
/// it. `after` runs once it is deleted.
fn confirm_delete<T: 'static>(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    ws: WorkspaceId,
    base: Credential,
    after: impl Fn(&mut App) + 'static,
    cx: &mut Context<T>,
) {
    let data = data.clone();
    let usage = {
        let d = data.read(cx);
        match (d.workspace(ws), d.snapshot(ws)) {
            (Some(w), Some(s)) => credential_usage(s, w, base.id),
            _ => Default::default(),
        }
    };
    let body = if usage.is_used() {
        format!(
            "It is used by {}. Those hosts will have no credential until you pick another.",
            used_by_label(&usage)
        )
    } else {
        "This cannot be undone.".to_string()
    };
    let action = Theme::get(cx).strings.get("delete", false).to_string();
    let view = cx.new(|cx| {
        ConfirmDialog::new(
            format!("Delete \u{201c}{}\u{201d}?", base.name),
            body,
            action,
            move |cx| {
                let r = data.update(cx, |d, cx| {
                    let r = d.delete(ws, base.id.0);
                    cx.notify();
                    r
                });
                if r.is_ok() {
                    after(cx);
                }
                r.map_err(|e| e.to_string())
            },
            cx,
        )
    });
    modals.update(cx, |m, cx| m.show(view, cx));
}

/// One labelled row of the detail pane.
fn detail_row(label: &str, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .gap(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme.border.opacity(0.55))
        .child(
            div()
                .w(px(LABEL_WIDTH))
                .flex_shrink_0()
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
}

fn help(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    caption(text, theme).line_height(px(17.0))
}

fn mono(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .font_family(theme.mono_font.clone())
        .child(text.into())
}

fn kind_line(k: &CredentialKind) -> &'static str {
    match k {
        CredentialKind::VaultKey { .. } => "Key sign-in",
        CredentialKind::VaultPassword { .. } => "Password sign-in",
        CredentialKind::Agent { .. } => "SSH agent sign-in",
        CredentialKind::AskEveryTime => "Asks when you connect",
    }
}

fn badge(kind: &CredentialKind, size: f32, radius: f32, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(radius))
        .bg(theme.accent_soft)
        .child(icon(
            credential_kind(kind),
            if size > 40.0 { 20.0 } else { 16.0 },
            theme.accent,
        ))
}

impl Render for CredentialsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let workspaces: Vec<(WorkspaceId, String, bool)> = {
            let d = self.data.read(cx);
            d.workspaces()
                .iter()
                .map(|w| (w.id, w.name.clone(), d.is_unlocked(w.id)))
                .collect()
        };
        let snapshot = self.snapshot(cx);

        // The left column: title and New, the workspace (when there are
        // several), search, filter chips, rows, footer.
        let mut header = div().flex().flex_row().items_center().gap(px(8.0)).child(
            div()
                .flex_1()
                .text_size(px(16.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Credentials"),
        );
        if snapshot.is_some() {
            header = header.child(
                button("new-cred", "+ New", ButtonKind::Primary, &theme)
                    .h(px(30.0))
                    .text_size(px(12.0))
                    .on_click(cx.listener(|this, _, _, cx| this.edit(None, cx))),
            );
        }
        let mut left = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(LIST_WIDTH))
            .h_full()
            .min_h_0()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(14.0))
            .border_r_1()
            .border_color(theme.border)
            .child(header);
        if workspaces.len() > 1 {
            let mut switcher = segments(&theme);
            for (i, (id, name, unlocked)) in workspaces.iter().enumerate() {
                let id = *id;
                let seg = segment(
                    ("ws", i),
                    name.clone(),
                    id == self.workspace,
                    *unlocked,
                    &theme,
                );
                switcher = switcher.child(if *unlocked {
                    seg.on_click(cx.listener(move |this, _, _, cx| this.set_workspace(id, cx)))
                } else {
                    seg
                });
            }
            left = left.child(switcher);
        }

        let Some((ws, snap)) = snapshot else {
            let page = div()
                .flex()
                .size_full()
                .bg(theme.bg)
                .text_color(theme.text)
                .child(left.child(caption(
                    "Unlock this workspace to see its credentials.",
                    &theme,
                )))
                .child(div().flex_1());
            return page.into_any_element();
        };

        let query = self.search.read(cx).text().to_string();
        let rows = credential_rows(&snap, &ws, self.filter, &query, &key_info);
        let selected = self
            .selected
            .filter(|id| rows.iter().any(|r| r.id == *id))
            .or_else(|| rows.first().map(|r| r.id));
        let position = rows.iter().position(|r| Some(r.id) == selected);
        // After a delete: the row below, else the one above.
        let next_after = position.and_then(|p| {
            rows.get(p + 1)
                .or_else(|| p.checked_sub(1).and_then(|q| rows.get(q)))
                .map(|r| r.id)
        });

        let mut chips = segments(&theme).self_start();
        for f in CredentialFilter::ALL {
            chips = chips.child(
                segment(
                    SharedString::from(format!("filter-{}", f.label())),
                    f.label(),
                    self.filter == f,
                    true,
                    &theme,
                )
                .flex_none()
                .text_size(px(12.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = f;
                    cx.notify();
                })),
            );
        }
        let mut list = div()
            .id("cred-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(2.0))
            .overflow_y_scroll();
        for (i, r) in rows.iter().enumerate() {
            let id = r.id;
            let kind = snap
                .credentials
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.kind.clone())
                .unwrap_or(CredentialKind::AskEveryTime);
            list = list.child(
                div()
                    .id(("cred", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .when(Some(id) == selected, |d| d.bg(theme.bg_panel))
                    .when(Some(id) != selected, |d| {
                        d.hover(|s| s.bg(theme.bg_panel.opacity(0.5)))
                    })
                    .child(badge(&kind, 32.0, 8.0, &theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(r.name.clone()),
                            )
                            .child(
                                help(r.subtitle.clone(), &theme)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis(),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(id);
                        cx.notify();
                    })),
            );
        }
        if rows.is_empty() && !snap.credentials.is_empty() {
            list = list.child(caption("No credential matches.", &theme).px(px(4.0)));
        }
        let left = left
            .child(
                div()
                    .h(px(32.0))
                    .flex()
                    .items_center()
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_input)
                    .border_1()
                    .border_color(theme.border)
                    .child(div().flex_1().min_w_0().child(self.search.clone())),
            )
            .child(chips)
            .child(list)
            .child(help("Synced to all your devices, encrypted. Your server can read them to connect for you.", &theme).px(px(4.0)));

        // The right pane.
        let right = div()
            .id("cred-detail")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(32.0))
            .py(px(20.0));
        let chosen = selected.and_then(|id| snap.credentials.iter().find(|c| c.id == id));
        let right = match chosen {
            None if snap.credentials.is_empty() => right.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .pt(px(80.0))
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("No credentials yet"),
                    )
                    .child(caption(
                        "A credential holds a password, a key or an agent once, for every host that uses it.",
                        &theme,
                    ))
                    .child(
                        button("new-cred-empty", "+ New", ButtonKind::Primary, &theme)
                            .on_click(cx.listener(|this, _, _, cx| this.edit(None, cx))),
                    ),
            ),
            None => right.child(caption("Nothing selected.", &theme)),
            Some(c) => {
                let id = c.id;
                let detail = credential_detail(&snap, &ws, id, &key_info);
                let user = match &c.domain {
                    Some(d) => format!("{d}\\{}", c.username),
                    None if c.username.is_empty() => "(asked when you connect)".into(),
                    None => c.username.clone(),
                };
                let mut pane = div()
                    .flex()
                    .flex_col()
                    .max_w(px(860.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(14.0))
                            .mb(px(8.0))
                            .child(badge(&c.kind, 44.0, 10.0, &theme))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(18.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(c.name.clone()),
                                    )
                                    .child(help(kind_line(&c.kind), &theme)),
                            )
                            .child(
                                button("edit", "Edit", ButtonKind::Secondary, &theme)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.edit(Some(id), cx)
                                    })),
                            )
                            .child(
                                button("duplicate", "Duplicate", ButtonKind::Secondary, &theme)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.duplicate(id, cx)
                                    })),
                            )
                            .child(
                                button("delete", "Delete", ButtonKind::Secondary, &theme)
                                    .text_color(theme.danger)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete(id, next_after, cx)
                                    })),
                            ),
                    )
                    .child(detail_row("Username", &theme).child(mono(user, &theme)));
                if let Some(d) = &detail {
                    let mut signs = div().flex_1().min_w_0().child(mono(
                        d.signs_in_with.clone(),
                        &theme,
                    ));
                    if matches!(c.kind, CredentialKind::VaultKey { .. }) {
                        signs = signs.child(
                            help(
                                "The private key is never shown, exported plain, or sent to the server unencrypted.",
                                &theme,
                            )
                            .mt(px(4.0)),
                        );
                    }
                    pane = pane.child(detail_row("Signs in with", &theme).child(signs));
                    if let Some(pk) = d.public_key.clone() {
                        let copy = pk.clone();
                        pane = pane.child(
                            detail_row("Public key", &theme).child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                mono(pk, &theme)
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(12.0))
                                                    .text_color(theme.text_muted)
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis(),
                                            )
                                            .child(
                                                button("copy-pk", "Copy", ButtonKind::Secondary, &theme)
                                                    .on_click(cx.listener(move |_, _, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(copy.clone()),
                                                        );
                                                        toast("Public key copied", None, cx);
                                                    })),
                                            )
                                            .child(
                                                button(
                                                    "install-pk",
                                                    "Install on a host\u{2026}",
                                                    ButtonKind::Secondary,
                                                    &theme,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_install(id, cx)
                                                })),
                                            ),
                                    )
                                    .child(
                                        help(
                                            "Install adds it to the host\u{2019}s authorized_keys, signing in once with what the host uses now.",
                                            &theme,
                                        )
                                        .mt(px(4.0)),
                                    ),
                            ),
                        );
                    }
                    let mut defaults = div().flex().flex_row().flex_wrap().gap(px(6.0));
                    for (i, (target, name)) in d.default_for.iter().enumerate() {
                        let target = *target;
                        let (label, w) = match target {
                            DefaultFor::Workspace => (format!("{name} workspace"), self.workspace),
                            DefaultFor::Folder(_) => {
                                (format!("\u{25b8} {name} folder"), self.workspace)
                            }
                        };
                        let chip = div()
                            .id(("default", i))
                            .flex()
                            .items_center()
                            .h(px(26.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(theme.border)
                            .text_size(px(12.0))
                            .child(label);
                        defaults = defaults.child(match target {
                            DefaultFor::Folder(f) => {
                                let (data, modals) = (self.data.clone(), self.modals.clone());
                                chip.cursor_pointer()
                                    .hover(|s| s.bg(theme.bg_panel))
                                    .on_click(move |_, _, cx| {
                                        FolderPanel::show(data.clone(), modals.clone(), w, f, cx)
                                    })
                            }
                            DefaultFor::Workspace => chip,
                        });
                    }
                    pane = pane.child(
                        detail_row("Default for", &theme).child(if d.default_for.is_empty() {
                            div()
                                .flex_1()
                                .text_color(theme.text_muted)
                                .child("Not a folder or workspace default.")
                        } else {
                            div().flex_1().child(defaults).child(
                                help("Hosts in a folder use it unless they pick another.", &theme)
                                    .mt(px(4.0)),
                            )
                        }),
                    );
                    let mut used = div().flex().flex_row().flex_wrap().items_center();
                    for (i, (host, name)) in d.used_by.iter().enumerate() {
                        let host = *host;
                        used = used.child(
                            div()
                                .id(("used", i))
                                .flex()
                                .items_center()
                                .h(px(26.0))
                                .px(px(10.0))
                                .mr(px(6.0))
                                .mb(px(6.0))
                                .rounded(px(7.0))
                                .bg(theme.bg_panel)
                                .text_size(px(12.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.border))
                                .child(name.clone())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_host(host, cx)
                                })),
                        );
                    }
                    if d.used_by_more > 0 {
                        used = used.child(
                            help(format!("+{} more", d.used_by_more), &theme).mb(px(6.0)),
                        );
                    }
                    pane = pane.child(
                        detail_row("Used by", &theme).child(if d.used_by.is_empty() {
                            div()
                                .flex_1()
                                .text_color(theme.text_muted)
                                .child("Not used by any host.")
                        } else {
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(used)
                                .child(help("Click a host to open it.", &theme).mt(px(4.0)))
                        }),
                    );
                    pane = pane.child(detail_row("Notes", &theme).child(
                        div().flex_1().min_w_0().child(if d.notes.is_empty() {
                            div()
                                .text_color(theme.text_muted)
                                .child("No notes. Edit the credential to add some.")
                        } else {
                            div().child(d.notes.clone())
                        }),
                    ));
                }
                right.child(pane)
            }
        };

        div()
            .flex()
            .flex_row()
            .size_full()
            .min_h_0()
            .bg(theme.bg)
            .text_color(theme.text)
            .child(left)
            .child(right)
            .into_any_element()
    }
}

/// Picks a host and adds a credential's public key to its
/// `authorized_keys`, one host at a time.
pub struct InstallDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    credential: CredentialId,
    focus: FocusHandle,
    /// The host being installed on (its name), while it runs.
    running: Option<String>,
    cancelled: Rc<Cell<bool>>,
}

impl EventEmitter<Dismissed> for InstallDialog {}

impl Focusable for InstallDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl InstallDialog {
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        credential: CredentialId,
        cx: &mut Context<Self>,
    ) -> Self {
        InstallDialog {
            data,
            workspace,
            credential,
            focus: cx.focus_handle(),
            running: None,
            cancelled: Rc::new(Cell::new(false)),
        }
    }

    /// The workspace's SSH hosts, those already using this credential last.
    fn hosts(&self, cx: &App) -> Vec<(HostId, String, bool)> {
        let d = self.data.read(cx);
        let (Some(ws), Some(snap)) = (d.workspace(self.workspace), d.snapshot(self.workspace))
        else {
            return Vec::new();
        };
        let mut hosts: Vec<(HostId, String, bool)> = snap
            .hosts
            .iter()
            .filter(|h| h.protocol == Protocol::Ssh)
            .map(|h| {
                let uses = matches!(
                    winning_credential(h, snap, ws),
                    Some((_, CredentialChoice::Saved(x))) if *x == self.credential
                );
                (h.id, h.name.clone(), uses)
            })
            .collect();
        hosts.sort_by_key(|(_, n, uses)| (*uses, n.to_lowercase()));
        hosts
    }

    fn install(&mut self, host: HostId, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let (plan, public_key, name) = {
            let d = self.data.read(cx);
            let (Some(ws), Some(snap)) = (d.workspace(self.workspace), d.snapshot(self.workspace))
            else {
                return;
            };
            let Some(h) = snap.hosts.iter().find(|h| h.id == host) else {
                return;
            };
            let public_key = snap
                .credentials
                .iter()
                .find(|c| c.id == self.credential)
                .and_then(|c| match &c.kind {
                    CredentialKind::VaultKey { private_key, .. } => {
                        key_info(private_key.expose()).map(|i| i.public_key)
                    }
                    _ => None,
                });
            (connect_plan(h, snap, ws), public_key, h.name.clone())
        };
        let Some(public_key) = public_key else {
            toast("This credential has no public key to install.", None, cx);
            cx.emit(Dismissed);
            return;
        };
        self.running = Some(name.clone());
        cx.notify();
        let cancelled = self.cancelled.clone();
        let me = cx.weak_entity();
        ConnectorHandle::exec(
            plan,
            install_command(&public_key),
            cx,
            Box::new(move |result, cx| {
                if cancelled.get() {
                    return;
                }
                let text = match result
                    .and_then(|(status, out, err)| install_result(status, &out, &err))
                {
                    Ok(InstallOutcome::Added) => format!("Key added to {name}"),
                    Ok(InstallOutcome::AlreadyThere) => format!("Key was already on {name}"),
                    Err(e) => format!("Could not install the key on {name}: {e}"),
                };
                toast(text, None, cx);
                let _ = me.update(cx, |_, cx| cx.emit(Dismissed));
            }),
        );
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() {
            self.cancelled.set(true);
        }
        cx.emit(Dismissed);
    }
}

impl Render for InstallDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let hosts = self.hosts(cx);
        let mut body = div()
            .id("install-hosts")
            .flex()
            .flex_col()
            .gap(px(2.0))
            .max_h(px(320.0))
            .overflow_y_scroll();
        if let Some(name) = &self.running {
            body = body.child(caption(
                format!("Adding the key to {name}\u{2026} Sign in if asked."),
                &theme,
            ));
        } else if hosts.is_empty() {
            body = body.child(caption("This workspace has no SSH hosts.", &theme));
        }
        if self.running.is_none() {
            for (i, (id, name, uses)) in hosts.iter().enumerate() {
                let id = *id;
                body = body.child(
                    div()
                        .id(("install-host", i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.bg_panel))
                        .child(div().flex_1().min_w_0().child(name.clone()))
                        .when(*uses, |d| d.child(caption("uses this credential", &theme)))
                        .on_click(cx.listener(move |this, _, _, cx| this.install(id, cx))),
                );
            }
        }
        backdrop().child(
            modal_panel(440.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        this.cancel(cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .px(px(22.0))
                        .py(px(18.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("Install on a host"),
                        )
                        .child(caption(
                            "OpnTerm signs in with what the host uses now and adds the public key to its authorized_keys.",
                            &theme,
                        ))
                        .child(body),
                )
                .child(
                    modal_footer(&theme).child(div().flex_1()).child(
                        button("install-cancel", "Cancel", ButtonKind::Secondary, &theme)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    ),
                ),
        )
    }
}

/// The Bitwarden agent socket, if one exists.
fn bitwarden_socket() -> Option<PathBuf> {
    let env = std::env::var("SSH_AUTH_SOCK").ok();
    let home = opnterm_core::home_os()
        .map(PathBuf::from)
        .unwrap_or_default();
    detect_agent_sockets(env.as_deref(), Path::new(&home))
        .into_iter()
        .find(|s| s.label.starts_with("Bitwarden"))
        .map(|s| s.path)
}

/// New / edit credential.
pub struct CredentialDialog {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workspace: WorkspaceId,
    base: Option<Credential>,
    sign_in: SignInKind,
    name: Entity<TextField>,
    username: Entity<TextField>,
    domain: Entity<TextField>,
    password: Entity<TextField>,
    /// A newly pasted private key. Never rendered; only its type is shown.
    private_key: Option<Secret>,
    key_error: Option<String>,
    key_passphrase: Entity<TextField>,
    socket: Entity<TextField>,
    key_hint: Entity<TextField>,
    notes: Entity<TextField>,
    /// The type "Generate new key" makes.
    key_type: KeyType,
    /// A key is being made (RSA 4096 takes seconds).
    generating: bool,
    /// The key just generated: "ED25519 SHA256:Pq7d\u{2026}9xTa".
    generated: Option<String>,
    /// The passphrase that encrypted the generated key.
    generated_with: Option<String>,
    /// Called with the id of the credential once it is saved.
    on_saved: Option<Saved>,
    message: Option<(bool, String)>,
    errors: Vec<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for CredentialDialog {}

impl Focusable for CredentialDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl CredentialDialog {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        id: Option<CredentialId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = id.and_then(|id| {
            data.read(cx)
                .snapshot(workspace)?
                .credentials
                .iter()
                .find(|c| c.id == id)
                .cloned()
        });
        let d = base
            .as_ref()
            .map(CredentialDraft::from_credential)
            .unwrap_or_default();
        let keep = |has: bool, p: &str| {
            if has {
                "Leave empty to keep the saved one".to_string()
            } else {
                p.to_string()
            }
        };
        let has_pw = d.keeps_secret(base.as_ref()) && d.sign_in == SignInKind::Password;
        let has_key = d.keeps_secret(base.as_ref()) && d.sign_in == SignInKind::Key;
        let name = cx.new(|cx| TextField::new(&d.name, cx).placeholder("netadmin (switches)"));
        let username = cx.new(|cx| {
            TextField::new(&d.username, cx)
                .mono()
                .placeholder("admin or DOMAIN\\admin")
        });
        let domain = cx.new(|cx| TextField::new(&d.domain, cx).mono().placeholder("Optional"));
        let password = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder(keep(has_pw, "Password"))
        });
        let key_passphrase = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder(keep(has_key, "Key passphrase (optional)"))
        });
        let socket = cx.new(|cx| {
            TextField::new(&d.socket, cx)
                .mono()
                .placeholder("Default agent (SSH_AUTH_SOCK)")
        });
        let key_hint =
            cx.new(|cx| TextField::new(&d.key_hint, cx).placeholder("Optional: which key to use"));
        let notes = cx.new(|cx| {
            TextField::new(&d.notes, cx)
                .multiline()
                .placeholder("Where this key came from, when to rotate it\u{2026}")
        });
        let mut subs = Vec::new();
        // A key generated with one passphrase is no good with another: the
        // passphrase encrypts it when it is made.
        subs.push(
            cx.subscribe(&key_passphrase, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Changed if this.generated.take().is_some() => {
                    this.private_key = None;
                    this.key_error = Some("The passphrase changed. Generate the key again.".into());
                    cx.notify();
                }
                TextFieldEvent::Changed => {}
                TextFieldEvent::Submit => this.save(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
            }),
        );
        for f in [&name, &username, &domain, &password, &socket, &key_hint] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.save(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {}
            }));
        }
        CredentialDialog {
            data,
            modals,
            workspace,
            sign_in: d.sign_in,
            base,
            name,
            username,
            domain,
            password,
            private_key: None,
            key_error: None,
            key_passphrase,
            socket,
            key_hint,
            notes,
            key_type: KeyType::Ed25519,
            generating: false,
            generated: None,
            generated_with: None,
            on_saved: None,
            message: None,
            errors: Vec::new(),
            _subs: subs,
        }
    }

    /// Calls `f` with the credential's id once it is saved.
    pub fn on_saved(mut self, f: impl Fn(CredentialId, &mut App) + 'static) -> Self {
        self.on_saved = Some(Box::new(f));
        self
    }

    fn draft(&self, cx: &App) -> CredentialDraft {
        let t = |f: &Entity<TextField>| f.read(cx).text().to_string();
        CredentialDraft {
            name: t(&self.name),
            username: t(&self.username),
            domain: t(&self.domain),
            sign_in: self.sign_in,
            password: t(&self.password),
            private_key: self
                .private_key
                .as_ref()
                .map(|k| k.expose().to_string())
                .unwrap_or_default(),
            key_passphrase: t(&self.key_passphrase),
            socket: t(&self.socket),
            key_hint: t(&self.key_hint),
            notes: t(&self.notes),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        // A key still being made would be left out, saving the old one.
        if self.generating {
            return;
        }
        // A generated key only works with the passphrase that encrypted it.
        if let Some(used) = &self.generated_with
            && self.generated.is_some()
            && self.key_passphrase.read(cx).text() != used.as_str()
        {
            self.errors = vec!["The passphrase changed. Generate the key again.".into()];
            cx.notify();
            return;
        }
        match self
            .draft(cx)
            .to_credential(self.base.as_ref(), self.workspace)
        {
            Ok(c) => {
                let r = self.data.update(cx, |d, cx| {
                    let r = d.save_credential(&c);
                    cx.notify();
                    r
                });
                match r {
                    Ok(()) => {
                        if let Some(f) = &self.on_saved {
                            f(c.id, cx);
                        }
                        cx.emit(Dismissed)
                    }
                    Err(e) => self.errors = vec![format!("Could not save: {e}")],
                }
            }
            Err(errs) => self.errors = errs.iter().map(|e| e.message().to_string()).collect(),
        }
        cx.notify();
    }

    /// Takes a private key from the clipboard. The key text is never put in
    /// a text field or drawn; the dialog only shows its type.
    fn paste_key(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|c| c.text());
        match text {
            Some(t) if private_key_kind(&t).is_some() => {
                self.private_key = Some(Secret::from(t.trim().to_string()));
                self.generated = None;
                self.key_error = None;
            }
            _ => self.key_error = Some("The clipboard does not hold a private key.".into()),
        }
        cx.notify();
    }

    /// Makes a key pair on this device, off the UI path. The passphrase now
    /// in its field encrypts the private key.
    fn generate(&mut self, cx: &mut Context<Self>) {
        if self.generating {
            return;
        }
        let kind = self.key_type;
        let username = self.username.read(cx).text().trim().to_string();
        let comment = if username.is_empty() {
            "opnterm".to_string()
        } else {
            format!("{username}@opnterm")
        };
        let passphrase = self.key_passphrase.read(cx).text().to_string();
        let used = passphrase.clone();
        self.generating = true;
        self.key_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_spawn(async move {
                    generate_key(
                        kind,
                        &comment,
                        Some(passphrase.as_str()).filter(|p| !p.is_empty()),
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.generating = false;
                match made {
                    // The passphrase was edited while the key was made.
                    Ok(_) if this.key_passphrase.read(cx).text() != used.as_str() => {
                        this.key_error =
                            Some("The passphrase changed. Generate the key again.".into());
                    }
                    Ok(k) => {
                        let algorithm = match kind {
                            KeyType::Ed25519 => "ED25519",
                            KeyType::Rsa4096 => "RSA 4096",
                        };
                        this.generated = Some(format!("{algorithm} {}", k.fingerprint));
                        this.private_key = Some(Secret::from(k.private_key));
                        this.generated_with = Some(used);
                    }
                    Err(e) => this.key_error = Some(format!("Could not make a key: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn key_row(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let stored = match self.base.as_ref().map(|b| &b.kind) {
            // A key stripped by a plain export is stored blank: it is not "saved".
            Some(CredentialKind::VaultKey { private_key, .. })
                if !private_key.expose().trim().is_empty() =>
            {
                Some(private_key)
            }
            _ => None,
        };
        let status = if self.generating {
            div()
                .text_color(theme.text_muted)
                .child(if self.key_type == KeyType::Rsa4096 {
                    "Generating\u{2026} RSA 4096 takes a few seconds."
                } else {
                    "Generating\u{2026}"
                })
        } else if let Some(g) = &self.generated {
            div()
                .text_color(theme.success)
                .child(format!("\u{2713} {g} created"))
        } else {
            match (&self.private_key, stored) {
                (Some(k), _) => div().child(private_key_label(k.expose())),
                (None, Some(k)) => {
                    div().child(format!("{} \u{b7} saved", private_key_label(k.expose())))
                }
                (None, None) => div()
                    .text_color(theme.text_muted)
                    .child("No private key yet"),
            }
        }
        .font_family(theme.mono_font.clone())
        .text_size(px(12.0))
        .mt(px(8.0));
        let mut types = segments(theme);
        for t in [KeyType::Ed25519, KeyType::Rsa4096] {
            types = types.child(
                segment(
                    SharedString::from(format!("keytype-{}", t.label())),
                    t.label(),
                    self.key_type == t,
                    !self.generating,
                    theme,
                )
                .text_size(px(12.0))
                .when(!self.generating, |s| {
                    s.on_click(cx.listener(move |this, _, _, cx| {
                        this.key_type = t;
                        cx.notify();
                    }))
                }),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        button("paste-key", "Paste from clipboard", ButtonKind::Secondary, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.paste_key(cx))),
                    )
                    .child(
                        button("generate-key", "Generate new key", ButtonKind::Primary, theme)
                            .when(self.generating, crate::widgets::disabled)
                            .when(!self.generating, |b| {
                                b.on_click(cx.listener(|this, _, _, cx| this.generate(cx)))
                            }),
                    ),
            )
            .child(
                div()
                    .mt(px(10.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_input)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(caption("Type", theme))
                            .child(types),
                    )
                    .child(status),
            )
            .child(
                caption(
                    "Generated on this device. Copy the public key or install it on hosts afterwards.",
                    theme,
                )
                .mt(px(4.0)),
            )
            .children(self.key_error.clone().map(|e| error_text(e, theme).mt(px(4.0))))
    }

    fn detect(&mut self, cx: &mut Context<Self>) {
        match bitwarden_socket() {
            Some(p) => {
                self.socket
                    .update(cx, |f, cx| f.set_text(&p.to_string_lossy(), cx));
                self.message = Some((true, "Found the Bitwarden SSH agent.".into()));
            }
            None => {
                self.message = Some((
                    false,
                    "No Bitwarden SSH agent found. Turn on the SSH agent in Bitwarden\u{2019}s settings.".into(),
                ))
            }
        }
        cx.notify();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(base) = self.base.clone() else {
            return;
        };
        let me = cx.weak_entity();
        confirm_delete(
            &self.data,
            &self.modals,
            self.workspace,
            base,
            move |cx| {
                let _ = me.update(cx, |_, cx| cx.emit(Dismissed));
            },
            cx,
        );
    }
}

/// A labelled row of the dialog (label left, control right), like the
/// detail pane.
fn form_row(label: &str, control: impl IntoElement, theme: &Theme) -> gpui::Div {
    detail_row(label, theme).child(div().flex_1().min_w_0().child(control))
}

fn text_box(field: &Entity<TextField>, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .min_h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(theme.bg_input)
        .border_1()
        .border_color(theme.border)
        .child(div().flex_1().min_w_0().child(field.clone()))
}

impl Render for CredentialDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = theme.strings.clone();
        let mut kinds = segments(&theme);
        for k in SignInKind::ALL {
            kinds = kinds.child(
                segment(
                    SharedString::from(format!("kind-{k:?}")),
                    k.label(),
                    self.sign_in == k,
                    true,
                    &theme,
                )
                .text_size(px(12.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sign_in = k;
                    this.errors.clear();
                    cx.notify();
                })),
            );
        }
        let secret: gpui::Div = match self.sign_in {
            SignInKind::Password => div().child(form_row(
                "Password",
                text_box(&self.password, &theme),
                &theme,
            )),
            SignInKind::Key => div()
                .child(form_row(
                    "Private key",
                    self.key_row(&theme, cx),
                    &theme,
                ))
                .child(form_row(
                    "Passphrase",
                    text_box(&self.key_passphrase, &theme),
                    &theme,
                )),
            SignInKind::Agent => div()
                .child(form_row(
                    "Agent socket",
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().flex_1().child(text_box(&self.socket, &theme)))
                        .child(
                            button("detect", "Detect Bitwarden agent", ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.detect(cx))),
                        ),
                    &theme,
                ))
                .child(form_row("Key", text_box(&self.key_hint, &theme), &theme))
                .children(self.message.clone().map(|(ok, m)| {
                    div().pt(px(8.0)).child(if ok {
                        div().text_size(px(12.0)).text_color(theme.success).child(m)
                    } else {
                        error_text(m, &theme)
                    })
                })),
            SignInKind::AskEveryTime => div().pt(px(8.0)).child(caption(
                "OpnTerm asks for the password each time you connect. The username above is prefilled.",
                &theme,
            )),
        };
        let title = if self.base.is_some() {
            "Edit credential"
        } else {
            "New credential"
        };
        backdrop().child(
            modal_panel(560.0, &theme)
                .child(
                    div()
                        .px(px(20.0))
                        .py(px(16.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(px(16.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .id("credential-form")
                        .flex()
                        .flex_col()
                        .px(px(20.0))
                        .pt(px(2.0))
                        .pb(px(12.0))
                        .max_h(px(520.0))
                        .overflow_y_scroll()
                        .child(form_row("Name", text_box(&self.name, &theme), &theme))
                        .child(form_row(
                            "Username",
                            div()
                                .flex()
                                .flex_col()
                                .child(text_box(&self.username, &theme))
                                .child(help("Add a domain for Windows hosts.", &theme).mt(px(4.0))),
                            &theme,
                        ))
                        .child(form_row("Domain", text_box(&self.domain, &theme), &theme))
                        .child(form_row("Signs in with", kinds, &theme))
                        .child(secret)
                        .child(form_row(
                            "Notes",
                            text_box(&self.notes, &theme)
                                .h(px(64.0))
                                .items_start()
                                .py(px(6.0)),
                            &theme,
                        ))
                        .children(
                            self.errors
                                .iter()
                                .map(|e| error_text(e.clone(), &theme).pt(px(8.0))),
                        ),
                )
                .child(
                    modal_footer(&theme)
                        .when(self.base.is_some(), |d| {
                            d.child(
                                button(
                                    "delete",
                                    s.get("delete", false).to_string(),
                                    ButtonKind::Ghost,
                                    &theme,
                                )
                                .text_color(theme.danger)
                                .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                            )
                        })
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
                            button(
                                "save",
                                s.get("save", false).to_string(),
                                ButtonKind::Primary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}
