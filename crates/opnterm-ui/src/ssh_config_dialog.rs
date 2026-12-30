// SPDX-License-Identifier: GPL-3.0-or-later
//! "Import SSH config": reads `~/.ssh/config`, lists its hosts with how each
//! will sign in, and adds the ticked ones (and their credentials) to the
//! chosen folder. Rows, texts and the plan live in `opnterm-state`
//! (`ssh_config`, `ssh_config_import`).

use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::*, px,
};
use opnterm_core::ids::{FolderId, WorkspaceId};
use opnterm_ssh::keys::key_needs_passphrase;
use opnterm_state::{
    AppData, ConfigRow, KeyCheck, added_text, config_add_label, config_found_text, config_rows,
    local_user_name, read_key_file, read_ssh_config, ssh_config_location, ssh_config_plan,
};

use crate::dialogs::Dismissed;
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, checkbox, disabled, error_text, modal_footer, modal_panel, pill,
};

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Results,
    /// Imported; the summary.
    Done(String),
    /// Nothing to import; why.
    Nothing(String),
}

pub struct SshConfigDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    target: Option<FolderId>,
    target_name: String,
    step: Step,
    rows: Vec<ConfigRow>,
    /// Per row: the other workspaces that have it already (#89).
    also_in: Vec<Vec<String>>,
    /// What the config reader skipped.
    notes: Vec<String>,
    error: Option<String>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for SshConfigDialog {}

impl Focusable for SshConfigDialog {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// What a key file is, for the rows (`None`: missing or unreadable).
fn check_key(path: &std::path::Path) -> Option<KeyCheck> {
    let text = read_key_file(path).ok()?;
    Some(check_key_text(&text))
}

pub(crate) fn check_key_text(text: &str) -> KeyCheck {
    match key_needs_passphrase(text) {
        Some(false) => KeyCheck::NoPassphrase,
        Some(true) => KeyCheck::NeedsPassphrase,
        None => KeyCheck::NotAKey,
    }
}

impl SshConfigDialog {
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        target: Option<FolderId>,
        target_name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut d = SshConfigDialog {
            data,
            workspace,
            target,
            target_name,
            step: Step::Results,
            rows: Vec::new(),
            also_in: Vec::new(),
            notes: Vec::new(),
            error: None,
            focus: cx.focus_handle(),
        };
        d.load(cx);
        d
    }

    /// Reads the config (small files, so on this thread) and builds rows.
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some((home, path)) = ssh_config_location() else {
            self.step = Step::Nothing("Your home folder could not be found.".into());
            return;
        };
        let config = match read_ssh_config(&path, &home, &local_user_name()) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.step = Step::Nothing(format!("There is no SSH config at {}.", path.display()));
                return;
            }
            Err(e) => {
                self.step = Step::Nothing(format!("Could not read {}: {e}", path.display()));
                return;
            }
        };
        let Some(snap) = self.data.read(cx).snapshot(self.workspace).cloned() else {
            self.step = Step::Nothing("The workspace is locked.".into());
            return;
        };
        self.rows = config_rows(&config, &snap, &home, &local_user_name(), check_key);
        let data = self.data.read(cx);
        self.also_in = self
            .rows
            .iter()
            .map(|r| {
                data.also_in(
                    self.workspace,
                    opnterm_core::model::Protocol::Ssh,
                    &r.host.address,
                    r.host.port,
                    &r.user,
                )
            })
            .collect();
        // A host already in another workspace starts unticked.
        for (r, also) in self.rows.iter_mut().zip(&self.also_in) {
            if !also.is_empty() {
                r.selected = false;
            }
        }
        self.notes = config.notes;
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let Some(snap) = self.data.read(cx).snapshot(self.workspace).cloned() else {
            self.error = Some("The workspace is locked.".into());
            cx.notify();
            return;
        };
        let (creds, hosts) = match ssh_config_plan(
            &self.rows,
            self.workspace,
            self.target,
            &snap,
            read_key_file,
        ) {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        if hosts.is_empty() {
            return;
        }
        let ws = self.workspace;
        let r = self.data.update(cx, |d, cx| {
            // Credentials first: the hosts refer to them.
            let r = creds
                .iter()
                .try_for_each(|c| d.save_credential(c))
                .and_then(|()| d.save_hosts(ws, &hosts));
            cx.notify();
            r
        });
        match r {
            Ok(()) => self.step = Step::Done(added_text(hosts.len(), &self.target_name)),
            Err(e) => self.error = Some(format!("Could not save the hosts: {e}")),
        }
        cx.notify();
    }

    fn render_results(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().child(config_found_text(&self.rows)))
            .child(div().text_color(theme.text_muted).child(
                "Keys without a passphrase are copied into your encrypted vault. Keys with a \
                 passphrase are used through the SSH agent, so load them with ssh-add first.",
            ));
        for n in &self.notes {
            body = body.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child(n.clone()),
            );
        }
        if self.rows.is_empty() {
            return body;
        }
        let mut list = div()
            .id("ssh-config-rows")
            .flex()
            .flex_col()
            .max_h(px(340.0))
            .overflow_y_scroll()
            .border_1()
            .border_color(theme.border)
            .rounded(px(8.0));
        for (i, row) in self.rows.iter().enumerate() {
            let label = div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(row.host.alias.clone()),
                        )
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(theme.mono_font.clone())
                                .text_color(theme.text_muted)
                                .child(row.target_text()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .child(row.sign_in_text()),
                );
            list =
                list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(12.0))
                        .py(px(7.0))
                        .when(i > 0, |d| d.border_t_1().border_color(theme.border))
                        .child(
                            checkbox(("ssh-config-row", i), row.selected, true, label, theme)
                                .flex_1()
                                .min_w_0()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.rows[i].selected = !this.rows[i].selected;
                                    cx.notify();
                                })),
                        )
                        .children(
                            row.existing.clone().map(|name| {
                                pill(format!("saved as {name}"), theme.text_muted, theme)
                            }),
                        )
                        .children(self.also_in.get(i).filter(|a| !a.is_empty()).map(|a| {
                            pill(format!("also in {}", a.join(", ")), theme.warning, theme)
                        })),
                );
        }
        body.child(list)
    }
}

impl Render for SshConfigDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let heading = format!(
            "Import SSH config into \u{201c}{}\u{201d}",
            self.target_name
        );
        let step = self.step.clone();
        let content = match &step {
            Step::Results => self.render_results(&theme, cx),
            Step::Done(text) => div().text_color(theme.success).child(text.clone()),
            Step::Nothing(text) => div().text_color(theme.text_muted).child(text.clone()),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(20.0))
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(SharedString::from(heading)),
            )
            .child(content)
            .children(self.error.clone().map(|e| error_text(e, &theme)));

        let mut footer = modal_footer(&theme).child(div().flex_1());
        match &step {
            Step::Results => {
                let cancel = button(
                    "ssh-config-cancel",
                    s.get("cancel", false).to_string(),
                    ButtonKind::Secondary,
                    &theme,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed)));
                let ok = button(
                    "ssh-config-add",
                    config_add_label(&self.rows),
                    ButtonKind::Primary,
                    &theme,
                );
                let any = self.rows.iter().any(|r| r.selected);
                footer = footer.child(cancel).child(if any {
                    ok.on_click(cx.listener(|this, _, _, cx| this.add(cx)))
                } else {
                    disabled(ok)
                });
            }
            Step::Done(_) | Step::Nothing(_) => {
                footer = footer.child(
                    button("ssh-config-close", "Close", ButtonKind::Primary, &theme)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                );
            }
        }
        backdrop().child(
            modal_panel(640.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    match e.keystroke.key.as_str() {
                        "enter" => match this.step {
                            Step::Results => this.add(cx),
                            _ => cx.emit(Dismissed),
                        },
                        "escape" => cx.emit(Dismissed),
                        _ => {}
                    }
                }))
                .child(body)
                .child(footer),
        )
    }
}
