// SPDX-License-Identifier: GPL-3.0-or-later
//! Folder settings (mockup `Credentials.dc.html`, right): default
//! credential, device type, route and legacy SSH, who inherits them, and
//! "Also apply to N hosts with their own". Counting lives in
//! `opnterm-state::folder_settings`.

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::inherit::InheritField;
use opnterm_core::model::{CredentialChoice, Folder, Inheritable, Protocol};
use opnterm_state::{
    AppData, apply_to_own, apply_to_own_label, device_choices_in, device_label_in, inherit_summary,
    jump_preview, subtree, summary_header, summary_lines,
};

use crate::dialogs::Dismissed;
use crate::modal::ModalLayer;
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, dropdown, error_text, field,
    modal_footer, modal_panel, segment, segments, tooltip,
};

pub struct FolderPanel {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    folder: Folder,
    apply_to_own: bool,
    open_dropdown: Option<&'static str>,
    error: Option<String>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for FolderPanel {}

impl Focusable for FolderPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FolderPanel {
    /// Opens the panel for `folder` in the modal layer.
    pub fn show(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: WorkspaceId,
        folder: FolderId,
        cx: &mut App,
    ) {
        let found = data
            .read(cx)
            .snapshot(workspace)
            .and_then(|s| s.folders.iter().find(|f| f.id == folder))
            .cloned();
        let Some(folder) = found else { return };
        let view = cx.new(|cx| FolderPanel {
            data,
            workspace,
            folder,
            apply_to_own: false,
            open_dropdown: None,
            error: None,
            focus: cx.focus_handle(),
        });
        modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn set_dropdown(&mut self, id: Option<&'static str>, cx: &mut Context<Self>) {
        self.open_dropdown = id;
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(problem) = self.jump_problem(cx) {
            self.error = Some(problem);
            cx.notify();
            return;
        }
        let folder = self.folder.clone();
        let apply = self.apply_to_own;
        let ws = self.workspace;
        let r = self.data.update(cx, |d, cx| {
            let r = d.save_folder(&folder).and_then(|()| {
                if !apply {
                    return Ok(());
                }
                let hosts = d
                    .snapshot(ws)
                    .map(|s| apply_to_own(s, folder.id, InheritField::Credential))
                    .unwrap_or_default();
                d.save_hosts(ws, &hosts)
            });
            cx.notify();
            r
        });
        match r {
            Ok(()) => cx.emit(Dismissed),
            Err(e) => {
                self.error = Some(format!("Could not save: {e}"));
                cx.notify();
            }
        }
    }

    /// A host inside that could not connect with this folder's "Connect
    /// through" as edited (a circle, a jump host that is not SSH, ...).
    fn jump_problem(&self, cx: &App) -> Option<String> {
        let data = self.data.read(cx);
        let ws = data.workspace(self.workspace)?;
        let mut tree = data.snapshot(self.workspace)?.clone();
        if let Some(f) = tree.folders.iter_mut().find(|f| f.id == self.folder.id) {
            *f = self.folder.clone();
        }
        let (_, inside) = subtree(&tree, self.folder.id);
        tree.hosts
            .iter()
            .filter(|h| inside.contains(&h.id))
            .find_map(|h| {
                jump_preview(h, &tree, ws)
                    .err()
                    .map(|e| format!("Connect through: {} could not connect: {e}.", h.name))
            })
    }

    fn row(label: &str, control: impl IntoElement, theme: &Theme) -> gpui::Div {
        field(label.to_string(), control, theme)
    }
}

impl Render for FolderPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = theme.strings.clone();
        let Some(snap) = self.data.read(cx).snapshot(self.workspace).cloned() else {
            return backdrop().child(
                modal_panel(420.0, &theme)
                    .p(px(20.0))
                    .child("The workspace is locked."),
            );
        };
        let d = &self.folder.defaults;

        // Default credential.
        let current = match &d.credential {
            CredentialChoice::Saved(id) => Some(*id),
            _ => None,
        };
        let value = match &d.credential {
            CredentialChoice::Saved(id) => snap
                .credentials
                .iter()
                .find(|c| c.id == *id)
                .map_or("Missing credential".to_string(), |c| c.name.clone()),
            CredentialChoice::Own(c) => c.name.clone(),
            CredentialChoice::Inherit => "None (inherit)".to_string(),
        };
        let mut items = vec![DropdownItem::new(
            "None (inherit)",
            matches!(d.credential, CredentialChoice::Inherit),
            cx.listener(|this, _, _, cx| {
                this.folder.defaults.credential = CredentialChoice::Inherit;
                this.set_dropdown(None, cx);
            }),
        )];
        for c in &snap.credentials {
            let id = c.id;
            items.push(DropdownItem::new(
                format!("{} \u{b7} {}", c.name, opnterm_state::signs_in_with(c)),
                current == Some(id),
                cx.listener(move |this, _, _, cx| {
                    this.folder.defaults.credential = CredentialChoice::Saved(id);
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        let cred_dd = dropdown(
            "folder-cred",
            value,
            self.open_dropdown == Some("cred"),
            true,
            items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("cred"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            &theme,
        );

        // Default device type.
        let profiles = crate::Profiles::lib(cx);
        let device_value = match &d.device_profile {
            Inheritable::Inherit => "Inherit".to_string(),
            Inheritable::Value(p) => device_label_in(&profiles, p),
        };
        let mut dev_items = vec![DropdownItem::new(
            "Inherit",
            matches!(d.device_profile, Inheritable::Inherit),
            cx.listener(|this, _, _, cx| {
                this.folder.defaults.device_profile = Inheritable::Inherit;
                this.set_dropdown(None, cx);
            }),
        )];
        for p in device_choices_in(&profiles) {
            let selected = d.device_profile == Inheritable::Value(p.clone());
            dev_items.push(DropdownItem::new(
                device_label_in(&profiles, &p),
                selected,
                cx.listener(move |this, _, _, cx| {
                    this.folder.defaults.device_profile = Inheritable::Value(p.clone());
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        let dev_dd = dropdown(
            "folder-device",
            device_value,
            self.open_dropdown == Some("device"),
            true,
            dev_items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("device"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            &theme,
        );

        // Route: needs a server workspace (later release).
        let needs_server = s.get("needs_server", false).to_string();
        let route = segments(&theme)
            .w(px(300.0))
            .child(
                segment("route-server", "Through a server", false, false, &theme)
                    .tooltip(tooltip(needs_server.clone())),
            )
            .child(
                segment("route-direct", "Direct", true, false, &theme)
                    .tooltip(tooltip(needs_server.clone())),
            );

        // Legacy SSH for every host inside.
        let legacy_state = match &d.algorithms {
            Inheritable::Inherit => 0,
            Inheritable::Value(p) if p.legacy_enabled => 1,
            Inheritable::Value(_) => 2,
        };
        let mut legacy = segments(&theme).w(px(300.0));
        for (i, label) in ["Inherit", "Allowed", "Off"].into_iter().enumerate() {
            legacy = legacy.child(
                segment(("legacy", i), label, legacy_state == i, true, &theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.folder.defaults.algorithms = match i {
                            0 => Inheritable::Inherit,
                            1 => Inheritable::Value(AlgorithmPolicy::with_legacy()),
                            _ => Inheritable::Value(AlgorithmPolicy::modern()),
                        };
                        cx.notify();
                    }),
                ),
            );
        }

        // Start in tmux for every SSH host inside.
        let tmux_state = match &d.tmux {
            Inheritable::Inherit => 0,
            Inheritable::Value(true) => 1,
            Inheritable::Value(false) => 2,
        };
        let mut tmux = segments(&theme).w(px(300.0));
        for (i, label) in ["Inherit", "On", "Off"].into_iter().enumerate() {
            tmux = tmux.child(
                segment(("folder-tmux", i), label, tmux_state == i, true, &theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.folder.defaults.tmux = match i {
                            0 => Inheritable::Inherit,
                            1 => Inheritable::Value(true),
                            _ => Inheritable::Value(false),
                        };
                        cx.notify();
                    }),
                ),
            );
        }

        // Offer the SSH password at sudo prompts for every host inside.
        let sudo_state = match &d.sudo_autofill {
            Inheritable::Inherit => 0,
            Inheritable::Value(true) => 1,
            Inheritable::Value(false) => 2,
        };
        let mut sudo = segments(&theme).w(px(300.0));
        for (i, label) in ["Inherit", "On", "Off"].into_iter().enumerate() {
            sudo = sudo.child(
                segment(("folder-sudo", i), label, sudo_state == i, true, &theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.folder.defaults.sudo_autofill = match i {
                            0 => Inheritable::Inherit,
                            1 => Inheritable::Value(true),
                            _ => Inheritable::Value(false),
                        };
                        cx.notify();
                    }),
                ),
            );
        }

        // Connect through a jump host, for every host inside.
        let host_name = |id: HostId| {
            snap.hosts
                .iter()
                .find(|h| h.id == id)
                .map_or_else(|| "a deleted host".to_string(), |h| h.name.clone())
        };
        let jump_value = match &d.jump_host {
            Inheritable::Inherit => "Inherit".to_string(),
            Inheritable::Value(None) => "Direct connection".to_string(),
            Inheritable::Value(Some(id)) => host_name(*id),
        };
        let mut jump_items = vec![
            DropdownItem::new(
                "Inherit",
                d.jump_host == Inheritable::Inherit,
                cx.listener(|this, _, _, cx| {
                    this.folder.defaults.jump_host = Inheritable::Inherit;
                    this.set_dropdown(None, cx);
                }),
            ),
            DropdownItem::new(
                "Direct connection",
                d.jump_host == Inheritable::Value(None),
                cx.listener(|this, _, _, cx| {
                    this.folder.defaults.jump_host = Inheritable::Value(None);
                    this.set_dropdown(None, cx);
                }),
            ),
        ];
        let mut ssh_hosts: Vec<_> = snap
            .hosts
            .iter()
            .filter(|h| h.protocol == Protocol::Ssh)
            .collect();
        ssh_hosts.sort_by_key(|h| h.name.to_lowercase());
        for h in ssh_hosts {
            let id = h.id;
            jump_items.push(DropdownItem::new(
                h.name.clone(),
                d.jump_host == Inheritable::Value(Some(id)),
                cx.listener(move |this, _, _, cx| {
                    this.folder.defaults.jump_host = Inheritable::Value(Some(id));
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        let jump_dd = dropdown(
            "folder-jump",
            jump_value,
            self.open_dropdown == Some("jump"),
            true,
            jump_items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("jump"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            &theme,
        );

        // Who inherits the credential (computed on the saved tree, with this
        // folder's edits applied).
        let mut tree = snap.clone();
        if let Some(f) = tree.folders.iter_mut().find(|f| f.id == self.folder.id) {
            *f = self.folder.clone();
        }
        let summary = inherit_summary(&tree, self.folder.id, InheritField::Credential);
        let own = summary.own;
        let mut who = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(9.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Who inherits this"),
            );
        for line in summary_lines(&summary, "credential") {
            who = who.child(caption(line, &theme));
        }
        let apply_label = div().child(apply_to_own_label(own));
        let cb = checkbox("apply-own", self.apply_to_own, own > 0, apply_label, &theme);
        who = who.child(if own > 0 {
            cb.on_click(cx.listener(|this, _, _, cx| {
                this.apply_to_own = !this.apply_to_own;
                cx.notify();
            }))
        } else {
            cb
        });

        let body: AnyElement = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .px(px(22.0))
            .py(px(18.0))
            .child(Self::row("Default credential", cred_dd, &theme))
            .child(Self::row("Default device type", dev_dd, &theme))
            .child(Self::row("Default route", route, &theme))
            .child(Self::row("Legacy SSH algorithms", legacy, &theme))
            .child(Self::row("Start in tmux (SSH)", tmux, &theme))
            .child(Self::row("Fill sudo password", sudo, &theme))
            .child(Self::row("Connect through", jump_dd, &theme).child(caption(
                "A jump host the hosts inside connect through, unless they set their \
                     own. A jump host in this folder connects directly itself.",
                &theme,
            )))
            .child(who)
            .children(self.error.clone().map(|e| error_text(e, &theme)))
            .into_any_element();

        backdrop().child(
            modal_panel(460.0, &theme)
                .id("folder-panel")
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.emit(Dismissed);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .px(px(22.0))
                        .pt(px(18.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text_muted)
                                .child(s.get("folder_settings", false).to_uppercase()),
                        )
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(SharedString::from(self.folder.name.clone())),
                        )
                        .child(caption(summary_header(&summary), &theme)),
                )
                .child(body)
                .child(
                    modal_footer(&theme)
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
                            button("save", "Save folder", ButtonKind::Primary, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}
