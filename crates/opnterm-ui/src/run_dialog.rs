// SPDX-License-Identifier: GPL-3.0-or-later
//! "Run on…" (#19): runs a library script on chosen hosts. The script, the
//! hosts (by folder; host scripts on SSH hosts, PowerShell ones also on
//! PowerShell hosts, device scripts on SSH and
//! Telnet hosts), the values of its parameters, sudo (host scripts; a
//! host's saved sudo password, else the one typed here), how many hosts
//! at once, and where a device script's files go. Run starts it and shows
//! the Runs tab.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use gpui::{
    AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Window, div,
    prelude::*, px,
};
use opnterm_core::config_targets::RunSave;
use opnterm_core::ids::{FolderId, HostId, ScriptId, WorkspaceId};
use opnterm_core::model::{Host, Protocol};
use opnterm_core::run_history::DEFAULT_PARALLEL;
use opnterm_core::scripts::{HOST_SCRIPT_WARNING, Script, ScriptKind, parameters, sorted};
use opnterm_state::AppData;
use opnterm_state::library::folder_choices;
use zeroize::Zeroizing;

use crate::dialogs::Dismissed;
use crate::runs::{RunRequest, default_folder, start};
use crate::text_field::TextField;
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, disabled, dropdown, error_text,
    field, modal_footer, modal_panel,
};

/// The "at once" choices.
const PARALLEL: [usize; 6] = [1, 2, 4, 8, 16, 32];

struct ParamField {
    name: String,
    description: String,
    input: Entity<TextField>,
}

pub struct RunDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    script: Option<ScriptId>,
    script_open: bool,
    checked: HashSet<HostId>,
    params: Vec<ParamField>,
    sudo: bool,
    sudo_password: Entity<TextField>,
    parallel: usize,
    folder: PathBuf,
    /// A backup destination (#21) for the files or the output.
    destination: Option<opnterm_core::ids::DestinationId>,
    destination_open: bool,
    error: Option<String>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for RunDialog {}

impl Focusable for RunDialog {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Whether a script of `kind` runs on `host`.
pub fn runs_on(kind: ScriptKind, host: &Host) -> bool {
    opnterm_run::runs_on(kind, host.protocol)
}

impl RunDialog {
    /// `script`: picked at the start (else the first). `hosts`: checked at
    /// the start.
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        script: Option<ScriptId>,
        hosts: Vec<HostId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let script = script.or_else(|| {
            sorted(data.read(cx).scripts(workspace))
                .first()
                .map(|s| s.id)
        });
        let sudo_password = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder("For hosts without a saved one")
        });
        let mut d = RunDialog {
            data,
            workspace,
            script: None,
            script_open: false,
            checked: hosts.into_iter().collect(),
            params: Vec::new(),
            sudo: false,
            sudo_password,
            parallel: DEFAULT_PARALLEL,
            folder: default_folder(),
            destination: None,
            destination_open: false,
            error: None,
            focus: cx.focus_handle(),
        };
        if let Some(s) = script {
            d.set_script(s, cx);
        }
        d
    }

    fn current(&self, cx: &gpui::App) -> Option<Script> {
        let id = self.script?;
        self.data
            .read(cx)
            .scripts(self.workspace)
            .iter()
            .find(|s| s.id == id)
            .cloned()
    }

    fn set_script(&mut self, id: ScriptId, cx: &mut Context<Self>) {
        self.script = Some(id);
        self.script_open = false;
        let Some(s) = self.current(cx) else { return };
        self.params = parameters(&s)
            .into_iter()
            .map(|p| ParamField {
                input: cx.new(|cx| TextField::new("", cx).placeholder(p.name.clone())),
                name: p.name,
                description: p.description,
            })
            .collect();
        // Hosts this kind can't run on are unchecked.
        let hosts = self.hosts(cx);
        self.checked
            .retain(|h| hosts.iter().any(|x| x.id == *h && runs_on(s.kind, x)));
        self.error = None;
        cx.notify();
    }

    fn hosts(&self, cx: &gpui::App) -> Vec<Host> {
        self.data
            .read(cx)
            .snapshot(self.workspace)
            .map(|s| s.hosts.clone())
            .unwrap_or_default()
    }

    /// Hosts by folder, in sidebar order: (folder path, hosts it can run on).
    fn groups(&self, kind: ScriptKind, cx: &gpui::App) -> Vec<(String, Vec<Host>)> {
        let data = self.data.read(cx);
        let Some(snap) = data.snapshot(self.workspace) else {
            return Vec::new();
        };
        let mut hosts: Vec<Host> = snap
            .hosts
            .iter()
            .filter(|h| runs_on(kind, h))
            .cloned()
            .collect();
        hosts.sort_by_key(|a| a.name.to_lowercase());
        let mut folders: Vec<(Option<FolderId>, String)> = vec![(None, "No folder".into())];
        folders.extend(
            folder_choices(snap)
                .into_iter()
                .map(|(id, path)| (Some(id), path)),
        );
        folders
            .into_iter()
            .map(|(id, path)| {
                let inside: Vec<Host> = hosts.iter().filter(|h| h.folder == id).cloned().collect();
                (path, inside)
            })
            .filter(|(_, h)| !h.is_empty())
            .collect()
    }

    /// Checked hosts without a saved sudo password.
    fn need_password(&self, cx: &gpui::App) -> usize {
        let folders = self
            .data
            .read(cx)
            .snapshot(self.workspace)
            .map(|s| s.folders.clone())
            .unwrap_or_default();
        self.hosts(cx)
            .iter()
            .filter(|h| {
                self.checked.contains(&h.id)
                    && h.protocol != Protocol::WinRm
                    && opnterm_core::inherit::sudo_password_in(h, &folders).is_none()
            })
            .count()
    }

    fn toggle(&mut self, id: HostId, cx: &mut Context<Self>) {
        if !self.checked.remove(&id) {
            self.checked.insert(id);
        }
        cx.notify();
    }

    fn toggle_group(&mut self, ids: Vec<HostId>, cx: &mut Context<Self>) {
        if ids.iter().all(|h| self.checked.contains(h)) {
            for h in ids {
                self.checked.remove(&h);
            }
        } else {
            self.checked.extend(ids);
        }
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
            let chosen = rx.await;
            let _ = this.update(cx, |v, cx| match chosen {
                Ok(Ok(Some(mut paths))) if !paths.is_empty() => {
                    v.folder = paths.remove(0);
                    cx.notify();
                }
                Ok(Err(e)) => {
                    v.error = Some(format!("No folder picker is available: {e}"));
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(script) = self.current(cx) else {
            self.error = Some("Pick a script.".into());
            return cx.notify();
        };
        // In the order of the list.
        let hosts: Vec<HostId> = self
            .groups(script.kind, cx)
            .into_iter()
            .flat_map(|(_, h)| h)
            .map(|h| h.id)
            .filter(|h| self.checked.contains(h))
            .collect();
        if hosts.is_empty() {
            self.error = Some("Check the hosts to run it on.".into());
            return cx.notify();
        }
        let values: BTreeMap<String, String> = self
            .params
            .iter()
            .map(|p| (p.name.clone(), p.input.read(cx).text().to_string()))
            .collect();
        let sudo = self.sudo && script.kind.on_host();
        let typed = self.sudo_password.read(cx).text().to_string();
        if sudo && typed.is_empty() && self.need_password(cx) > 0 {
            self.error = Some("Type the sudo password: some of the hosts have none saved.".into());
            return cx.notify();
        }
        let destination = match self.destination {
            None => None,
            Some(id) => match crate::destinations::find(self.data.read(cx), self.workspace, id, cx)
            {
                Some(d) => Some(d),
                None => {
                    self.error = Some("That destination was deleted.".into());
                    return cx.notify();
                }
            },
        };
        let req = RunRequest {
            workspace: self.workspace,
            script,
            hosts,
            values,
            sudo,
            sudo_password: (sudo && !typed.is_empty()).then(|| Zeroizing::new(typed)),
            parallel: self.parallel,
            folder: self.folder.clone(),
            save: destination.map_or(RunSave::WithRun, RunSave::One),
        };
        self.sudo_password.update(cx, |f, cx| f.set_text("", cx));
        // An approval rule may hold it on some hosts (#110): then the whole
        // run starts once every held host is approved.
        let items: Vec<crate::approvals::Item> = req
            .hosts
            .iter()
            .map(|h| {
                crate::approvals::Item::new(
                    req.workspace,
                    *h,
                    opnterm_proto::approvals::ActionKind::Snippet,
                    &format!("Run script {}", req.script.name),
                )
                .detail(req.script.kind.label())
                .text(&req.script.body)
            })
            .collect();
        let data = self.data.clone();
        crate::approvals::guard(&data.clone(), items, cx, move |_, cx| {
            start(&data, req, cx);
            true
        });
        window.dispatch_action(Box::new(crate::OpenRuns), cx);
        cx.emit(Dismissed);
    }
}

impl Render for RunDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let script = self.current(cx);
        let all = sorted(self.data.read(cx).scripts(self.workspace))
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        let items = all
            .iter()
            .map(|sc| {
                let id = sc.id;
                DropdownItem::new(
                    format!("{} \u{b7} {}", sc.name, sc.kind.label()),
                    Some(id) == self.script,
                    cx.listener(move |this, _, _, cx| this.set_script(id, cx)),
                )
            })
            .collect();
        let weak = cx.weak_entity();
        let picker = dropdown(
            "run-script",
            script.as_ref().map_or("Pick a script".to_string(), |s| {
                format!("{} \u{b7} {}", s.name, s.kind.label())
            }),
            self.script_open,
            !all.is_empty(),
            items,
            cx.listener(|this, _, _, cx| {
                this.script_open = !this.script_open;
                cx.notify();
            }),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.script_open = false;
                    cx.notify();
                });
            },
            &theme,
        );
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(20.0))
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Run a script"),
            )
            .child(field("Script", picker, &theme));
        let Some(script) = script else {
            body = body.child(caption(
                "No scripts in this workspace yet. Import or make one in the Scripts tab.",
                &theme,
            ));
            return self.frame(body, false, &theme, cx);
        };
        if script.kind.on_host() {
            body = body.child(caption(HOST_SCRIPT_WARNING, &theme));
        } else {
            body = body.child(caption(
                "A device script types its commands into a terminal session on each \
                 host, and saves the files it writes on this computer.",
                &theme,
            ));
        }
        // Hosts.
        let groups = self.groups(script.kind, cx);
        let mut list = div()
            .id("run-hosts")
            .flex()
            .flex_col()
            .gap(px(4.0))
            .max_h(px(240.0))
            .overflow_y_scroll();
        if groups.is_empty() {
            list = list.child(caption(
                match script.kind {
                    ScriptKind::Rhai => "No SSH or Telnet hosts in this workspace.",
                    ScriptKind::PowerShell => "No SSH or PowerShell hosts in this workspace.",
                    _ => "No SSH hosts in this workspace.",
                },
                &theme,
            ));
        }
        let mut n = 0usize;
        for (gi, (path, hosts)) in groups.into_iter().enumerate() {
            let ids: Vec<HostId> = hosts.iter().map(|h| h.id).collect();
            let all_on = ids.iter().all(|h| self.checked.contains(h));
            list = list.child(
                checkbox(
                    ("run-group", gi),
                    all_on,
                    true,
                    div()
                        .text_size(px(12.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(path),
                    &theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_group(ids.clone(), cx))),
            );
            for h in hosts {
                let id = h.id;
                list = list.child(
                    div().pl(px(22.0)).child(
                        checkbox(
                            ("run-host", n),
                            self.checked.contains(&id),
                            true,
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .child(h.name.clone())
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(h.address.clone()),
                                ),
                            &theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(id, cx))),
                    ),
                );
                n += 1;
            }
        }
        body = body.child(field(
            format!("Hosts ({} checked)", self.checked.len()),
            list,
            &theme,
        ));
        // Parameters.
        for p in &self.params {
            let label = if p.description.is_empty() {
                p.name.clone()
            } else {
                format!("{} ({})", p.name, p.description)
            };
            body = body.child(field(label, p.input.clone(), &theme));
        }
        // How it runs.
        if script.kind.on_host() {
            body = body.child(
                checkbox(
                    "run-sudo",
                    self.sudo,
                    true,
                    "Run with sudo (as root)",
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sudo = !this.sudo;
                    cx.notify();
                })),
            );
            let missing = self.need_password(cx);
            if self.sudo && missing > 0 {
                body = body.child(field(
                    format!(
                        "Sudo password ({} without a saved one)",
                        match missing {
                            1 => "1 host".to_string(),
                            n => format!("{n} hosts"),
                        }
                    ),
                    self.sudo_password.clone(),
                    &theme,
                ));
            }
        }
        let mut at_once = div().flex().flex_row().gap(px(6.0));
        for (i, p) in PARALLEL.into_iter().enumerate() {
            let on = self.parallel == p;
            at_once = at_once.child(
                div()
                    .id(("run-parallel", i))
                    .px(px(10.0))
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .rounded(px(13.0))
                    .border_1()
                    .cursor_pointer()
                    .border_color(if on { theme.accent } else { theme.border })
                    .when(on, |d| d.bg(theme.accent_soft))
                    .child(p.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.parallel = p;
                        cx.notify();
                    })),
            );
        }
        body = body.child(field("Hosts at once", at_once, &theme));
        let dests = crate::destinations::listed(self.data.read(cx), self.workspace, cx);
        let none_label = if script.kind.on_host() {
            "Nowhere (the output stays in the run's log)"
        } else {
            "A folder on this computer"
        };
        if !dests.is_empty() {
            let mut items = vec![DropdownItem::new(
                none_label.to_string(),
                self.destination.is_none(),
                cx.listener(|this, _, _, cx| {
                    this.destination = None;
                    this.destination_open = false;
                    cx.notify();
                }),
            )];
            for d in &dests {
                let id = d.id;
                items.push(DropdownItem::new(
                    format!("{} \u{b7} {}", d.name, d.place.kind_label()),
                    self.destination == Some(id),
                    cx.listener(move |this, _, _, cx| {
                        this.destination = Some(id);
                        this.destination_open = false;
                        cx.notify();
                    }),
                ));
            }
            let chosen = self
                .destination
                .and_then(|id| dests.iter().find(|d| d.id == id));
            let label = chosen.map_or(none_label.to_string(), |d| {
                format!("{} \u{b7} {}", d.name, d.place.kind_label())
            });
            let weak = cx.weak_entity();
            body = body.child(field(
                if script.kind.on_host() {
                    "Save each host's output to"
                } else {
                    "Save files to"
                },
                dropdown(
                    "run-destination",
                    label,
                    self.destination_open,
                    true,
                    items,
                    cx.listener(|this, _, _, cx| {
                        this.destination_open = !this.destination_open;
                        cx.notify();
                    }),
                    move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.destination_open = false;
                            cx.notify();
                        });
                    },
                    &theme,
                ),
                &theme,
            ));
            if let Some(d) = chosen {
                body = body.child(caption(
                    if script.kind.on_host() {
                        format!(
                            "When the script exits 0, its output is saved as {{file}} = \
                             output.txt, named by the destination: {}.",
                            d.pattern
                        )
                    } else {
                        format!(
                            "Each file the script writes is {{file}}, named by the \
                             destination: {}.",
                            d.pattern
                        )
                    },
                    &theme,
                ));
            }
        }
        if !script.kind.on_host() && self.destination.is_none() {
            body = body.child(field(
                "Save files in",
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(self.folder.display().to_string()),
                    )
                    .child(
                        button(
                            "run-folder",
                            "Choose\u{2026}",
                            ButtonKind::Secondary,
                            &theme,
                        )
                        .h(px(26.0))
                        .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
                    ),
                &theme,
            ));
        }
        if let Some(e) = &self.error {
            body = body.child(error_text(e.clone(), &theme));
        }
        let ready = !self.checked.is_empty();
        let _ = s;
        self.frame(body, ready, &theme, cx)
    }
}

impl RunDialog {
    fn frame(
        &self,
        body: gpui::Div,
        ready: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let s = &theme.strings;
        let run = button("run", "Run", ButtonKind::Primary, theme);
        backdrop().child(
            modal_panel(600.0, theme)
                .track_focus(&self.focus)
                .child(
                    div()
                        .id("run-dialog-body")
                        .max_h(px(620.0))
                        .overflow_y_scroll()
                        .child(body),
                )
                .child(
                    modal_footer(theme)
                        .child(div().flex_1())
                        .child(
                            button(
                                "cancel",
                                s.get("cancel", false).to_string(),
                                ButtonKind::Secondary,
                                theme,
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        )
                        .child(if ready {
                            run.on_click(cx.listener(|this, _, window, cx| this.run(window, cx)))
                        } else {
                            disabled(run)
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::model::HostSettings;
    use opnterm_core::order::OrderKey;

    fn host(protocol: Protocol) -> Host {
        Host {
            id: HostId::new(),
            workspace: WorkspaceId::new(),
            folder: None,
            name: "h".into(),
            protocol,
            address: "10.0.0.1".into(),
            port: None,
            order_key: OrderKey(String::new()),
            settings: HostSettings::default(),
        }
    }

    #[test]
    fn host_scripts_run_on_ssh_device_scripts_on_ssh_and_telnet() {
        assert!(runs_on(ScriptKind::Bash, &host(Protocol::Ssh)));
        assert!(!runs_on(ScriptKind::Bash, &host(Protocol::Telnet)));
        assert!(runs_on(ScriptKind::PowerShell, &host(Protocol::WinRm)));
        assert!(!runs_on(ScriptKind::Bash, &host(Protocol::WinRm)));
        assert!(runs_on(ScriptKind::Rhai, &host(Protocol::Ssh)));
        assert!(runs_on(ScriptKind::Rhai, &host(Protocol::Telnet)));
        assert!(!runs_on(ScriptKind::Rhai, &host(Protocol::Serial)));
    }
}
