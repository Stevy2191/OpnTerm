// SPDX-License-Identifier: GPL-3.0-or-later
//! Export and import dialogs. Export writes through the save panel; import
//! reads through the open panel, then asks for the passphrase if the file
//! has one, previews counts and conflicts, and applies with the chosen
//! conflict policy. Steps and texts live in `opnterm-state` (`transfer`).
//!
//! When the platform has no file panel (e.g. Linux without a desktop
//! portal), a path field appears instead.

use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use opnterm_core::export::{ExportError, Selection, export, read_export};
use opnterm_core::ids::{FolderId, WorkspaceId};
use opnterm_core::import_apps::IMPORT_FILES_TEXT;
use opnterm_core::secret::Secret;
use opnterm_state::{
    AppData, DataError, ImportFlow, ImportStep, KeyCheck, POLICIES, TRUST_HOST_KEYS_NOTE,
    export_options, import_error_text, mismatch_warning, needs_overwrite_confirm, policy_label,
    preview_counts, preview_notes, read_key_file, trust_host_keys_label,
};

use crate::dialogs::Dismissed;
use crate::offload::offload;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::vault_dialogs::write_private;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, checkbox, disabled, error_text, field, modal_footer,
    modal_panel, segment, segments,
};

fn title(t: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(16.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(t.into())
}

fn home() -> PathBuf {
    opnterm_core::home_os()
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Exports the sidebar selection (a folder or a host) to an `.opnterm`
/// file.
pub struct ExportDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    selection: Selection,
    title: SharedString,
    file_name: String,
    include_secrets: bool,
    passphrase: Entity<TextField>,
    confirm: Entity<TextField>,
    /// Shown when no save panel is available.
    path: Entity<TextField>,
    use_path_field: bool,
    /// The typed path exists; Export again writes over it.
    overwrite: Option<PathBuf>,
    busy: bool,
    message: Option<(bool, String)>,
    /// What is exported, under the title (a whole workspace).
    note: Option<SharedString>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for ExportDialog {}

impl Focusable for ExportDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.passphrase.focus_handle(cx)
    }
}

impl ExportDialog {
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        selection: Selection,
        name: &str,
        file_name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let passphrase = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder("At least 12 characters")
        });
        let confirm = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder("Repeat passphrase")
        });
        let default_path = home().join(&file_name);
        let path = cx.new(|cx| TextField::new(&default_path.to_string_lossy(), cx).mono());
        let mut subs = Vec::new();
        for f in [&passphrase, &confirm, &path] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.export(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {
                    this.overwrite = None;
                }
            }));
        }
        ExportDialog {
            data,
            workspace,
            selection,
            title: format!("Export \u{201c}{name}\u{201d}").into(),
            file_name,
            include_secrets: false,
            passphrase,
            confirm,
            path,
            use_path_field: false,
            overwrite: None,
            busy: false,
            message: None,
            note: None,
            _subs: subs,
        }
    }

    /// For a whole workspace (an empty selection): says so in the title
    /// and what the file holds.
    pub fn whole_workspace(mut self, name: &str) -> Self {
        self.title = format!("Export workspace \u{201c}{name}\u{201d}").into();
        self.note = Some(
            "Every folder, host, credential, snippet and trusted host key of this workspace \
             goes into one .opnterm file."
                .into(),
        );
        self
    }

    fn fail(&mut self, m: impl Into<String>, cx: &mut Context<Self>) {
        self.busy = false;
        self.message = Some((false, m.into()));
        cx.notify();
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        if self.busy || matches!(self.message, Some((true, _))) {
            return;
        }
        let pass = self.passphrase.read(cx).text().to_string();
        let again = self.confirm.read(cx).text().to_string();
        if let Err(e) = export_options(self.include_secrets, &pass, &again) {
            return self.fail(e, cx);
        }
        if self.data.read(cx).snapshot(self.workspace).is_none() {
            return self.fail("The workspace is locked.", cx);
        }
        if self.use_path_field {
            let path = PathBuf::from(self.path.read(cx).text().trim());
            if path.as_os_str().is_empty() {
                return self.fail("Enter where to save the file.", cx);
            }
            let exists = path.exists();
            if needs_overwrite_confirm(exists, false) && self.overwrite.as_ref() != Some(&path) {
                self.message = Some((
                    false,
                    format!(
                        "{} already exists. Press Replace to write over it.",
                        path.display()
                    ),
                ));
                self.overwrite = Some(path);
                cx.notify();
                return;
            }
            self.write(path, cx);
            return;
        }
        let rx = cx.prompt_for_new_path(&home(), Some(&self.file_name));
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(path))) => this.write(path, cx),
                Ok(Ok(None)) | Err(_) => {
                    this.busy = false;
                    cx.notify();
                }
                Ok(Err(e)) => {
                    this.use_path_field = true;
                    this.fail(
                        format!("No save panel is available ({e}). Type a path and export again."),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn write(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let pass = self.passphrase.read(cx).text().to_string();
        let again = self.confirm.read(cx).text().to_string();
        let opts = match export_options(self.include_secrets, &pass, &again) {
            Ok(o) => o,
            Err(e) => return self.fail(e, cx),
        };
        let Some(snap) = self.data.read(cx).snapshot(self.workspace).cloned() else {
            return self.fail("The workspace is locked.", cx);
        };
        let selection = self.selection.clone();
        self.busy = true;
        self.overwrite = None;
        cx.notify();
        // Encrypting with a passphrase runs Argon2: keep it off the UI thread.
        let target = path.clone();
        let rx = offload(cx, move || {
            let bytes = export(&snap, &selection, &opts).map_err(|e| e.to_string())?;
            write_private(&target, &bytes).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("interrupted".into()));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match r {
                    Ok(()) => {
                        this.passphrase.update(cx, |f, cx| f.set_text("", cx));
                        this.confirm.update(cx, |f, cx| f.set_text("", cx));
                        (true, format!("Saved to {}", path.display()))
                    }
                    Err(e) => (false, format!("Could not export: {e}")),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ExportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let done = matches!(self.message, Some((true, _)));
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(20.0))
            .child(title(self.title.clone()))
            .children(self.note.clone().map(|n| caption(n, &theme)))
            .child(
                checkbox(
                    "include-secrets",
                    self.include_secrets,
                    !done,
                    div().child("Include passwords and keys"),
                    &theme,
                )
                .when(!done, |c| {
                    c.on_click(cx.listener(|this, _, window, cx| {
                        this.include_secrets = !this.include_secrets;
                        this.message = None;
                        if this.include_secrets {
                            this.passphrase.update(cx, |f, cx| f.focus(window, cx));
                        }
                        cx.notify();
                    }))
                }),
            );
        if self.include_secrets {
            body = body
                .child(field("Passphrase", self.passphrase.clone(), &theme))
                .child(field("Repeat passphrase", self.confirm.clone(), &theme))
                .child(caption(
                    "Saved passwords and keys are encrypted with this passphrase. \
                     You need it to import the file.",
                    &theme,
                ));
        } else {
            body = body.child(caption(
                "Passwords and keys are left out. After an import they show as \
                 needing a secret.",
                &theme,
            ));
        }
        if self.use_path_field {
            body = body.child(field("Save to", self.path.clone(), &theme));
        }
        body = body.children(self.message.clone().map(|(ok, m)| {
            if ok {
                div().text_color(theme.success).child(m)
            } else {
                error_text(m, &theme)
            }
        }));
        let label = if self.overwrite.is_some() {
            "Replace".to_string()
        } else if self.use_path_field {
            s.get("export", false).to_string()
        } else {
            format!("{}\u{2026}", s.get("export", false))
        };
        let export_btn = button(
            "export",
            label,
            if self.overwrite.is_some() {
                ButtonKind::Danger
            } else {
                ButtonKind::Primary
            },
            &theme,
        );
        backdrop().child(
            modal_panel(460.0, &theme).child(body).child(
                modal_footer(&theme)
                    .child(div().flex_1())
                    .child(
                        button(
                            "cancel",
                            if done {
                                "Close".to_string()
                            } else {
                                s.get("cancel", false).to_string()
                            },
                            ButtonKind::Secondary,
                            &theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    )
                    .when(!done, |d| {
                        d.child(if self.busy {
                            disabled(export_btn)
                        } else {
                            export_btn.on_click(cx.listener(|this, _, _, cx| this.export(cx)))
                        })
                    }),
            ),
        )
    }
}

// ----- import -----

/// A private key file another app's export names (PuTTY's `.ppk` too).
fn key_at(path: &Path) -> Option<(String, KeyCheck)> {
    // Not a device or a pipe, which may never end.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let text = read_key_file(path).ok()?;
    let check = crate::ssh_config_dialog::check_key_text(&text);
    Some((text, check))
}

/// Imports an `.opnterm` file, or another app's export, into a workspace (or one of its folders).
pub struct ImportDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    target: Option<FolderId>,
    target_name: String,
    flow: ImportFlow,
    passphrase: Entity<TextField>,
    path: Entity<TextField>,
    use_path_field: bool,
    focus: FocusHandle,
    /// Which field last got the keyboard (step, path field shown), so a
    /// step change moves focus once.
    focused_for: Option<(u8, bool)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for ImportDialog {}

impl Focusable for ImportDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.flow.step {
            ImportStep::Passphrase => self.passphrase.focus_handle(cx),
            _ if self.use_path_field => self.path.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl ImportDialog {
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        target: Option<FolderId>,
        target_name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let passphrase = cx.new(|cx| {
            TextField::new("", cx)
                .masked()
                .placeholder("The file\u{2019}s passphrase")
        });
        let path = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("/path/to/file.opnterm")
        });
        let mut subs = Vec::new();
        for f in [&passphrase, &path] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.next(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {}
            }));
        }
        ImportDialog {
            data,
            workspace,
            target,
            target_name,
            flow: ImportFlow::default(),
            passphrase,
            path,
            use_path_field: false,
            focus: cx.focus_handle(),
            focused_for: None,
            _subs: subs,
        }
    }

    /// Gives the keyboard to the field the current step needs.
    fn focus_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = match self.flow.step {
            ImportStep::PickFile => 0,
            ImportStep::Passphrase => 1,
            ImportStep::Preview => 2,
            ImportStep::Done(_) => 3,
        };
        let key = (step, self.use_path_field);
        if self.focused_for == Some(key) {
            return;
        }
        self.focused_for = Some(key);
        match step {
            1 => self.passphrase.update(cx, |f, cx| f.focus(window, cx)),
            0 if self.use_path_field => self.path.update(cx, |f, cx| f.focus(window, cx)),
            _ => self.focus.focus(window, cx),
        }
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        match self.flow.step {
            ImportStep::PickFile => self.pick(cx),
            ImportStep::Passphrase => self.decrypt(cx),
            ImportStep::Preview => self.apply(cx),
            ImportStep::Done(_) => cx.emit(Dismissed),
        }
        cx.notify();
    }

    fn read(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(snap) = self.data.read(cx).snapshot(self.workspace).cloned() else {
            self.flow.error = Some("The workspace is locked.".into());
            return;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.flow
            .file_read(&name, std::fs::read(path), &snap, &key_at);
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        if self.use_path_field {
            let path = PathBuf::from(self.path.read(cx).text().trim());
            self.read(&path, cx);
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |this, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        if let Some(p) = paths.first() {
                            this.read(p, cx);
                        }
                    }
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(e)) => {
                        this.use_path_field = true;
                        this.flow.error = Some(format!(
                            "No open panel is available ({e}). Type the file\u{2019}s path."
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn decrypt(&mut self, cx: &mut Context<Self>) {
        let pass = Secret::from(self.passphrase.read(cx).text().to_string());
        if !self.flow.submit_passphrase(pass.expose()) {
            return;
        }
        let bytes = self.flow.bytes().to_vec();
        // Decrypting runs Argon2: keep it off the UI thread.
        let rx = offload(cx, move || read_export(&bytes, Some(pass.expose())));
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(ExportError::WrongPassphrase));
            let _ = this.update(cx, |this, cx| {
                let snap = this
                    .data
                    .read(cx)
                    .snapshot(this.workspace)
                    .cloned()
                    .unwrap_or_default();
                this.flow.bundle_read(r, &snap);
                if this.flow.step == ImportStep::Preview {
                    this.passphrase.update(cx, |f, cx| f.set_text("", cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(bundle) = self.flow.take_bundle() else {
            return;
        };
        let (ws, target, policy) = (self.workspace, self.target, self.flow.policy);
        let trust_host_keys = self.flow.trust_host_keys;
        let r = self.data.update(cx, |d, cx| {
            let r = d.import(ws, bundle, target, policy, trust_host_keys);
            cx.notify();
            r
        });
        self.flow.applied(r.map_err(|e| match e {
            DataError::Import(e) => import_error_text(&e),
            e => e.to_string(),
        }));
    }
}

impl Render for ImportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focused_for.is_some() {
            self.focus_step(window, cx);
        } else {
            // The modal layer focuses the dialog first; just record it.
            self.focused_for = Some((0, false));
        }
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(20.0))
            .child(title(format!(
                "{} into \u{201c}{}\u{201d}",
                s.get("import", false),
                self.target_name
            )));
        let action: String;
        let mut done = false;
        match &self.flow.step {
            ImportStep::PickFile => {
                body = body.child(div().text_color(theme.text_muted).child(IMPORT_FILES_TEXT));
                if self.use_path_field {
                    body = body.child(field("File", self.path.clone(), &theme));
                    action = "Continue".into();
                } else {
                    action = "Choose file\u{2026}".into();
                }
            }
            ImportStep::Passphrase => {
                body = body
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child("This file includes passwords and keys. Enter its passphrase."),
                    )
                    .child(field("Passphrase", self.passphrase.clone(), &theme));
                action = if self.flow.busy {
                    "Opening\u{2026}".into()
                } else {
                    "Continue".into()
                };
            }
            ImportStep::Preview => {
                if let Some(p) = self.flow.preview() {
                    body = body.child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(preview_counts(p)),
                    );
                    for n in self.flow.notes.iter().cloned().chain(preview_notes(p)) {
                        body = body.child(div().text_color(theme.text_muted).child(n));
                    }
                    if let Some(w) = mismatch_warning(p) {
                        body = body.child(
                            div()
                                .p(px(10.0))
                                .rounded(px(8.0))
                                .bg(theme.danger_bg)
                                .text_color(theme.danger)
                                .child(w),
                        );
                    }
                    if let Some(label) = trust_host_keys_label(p) {
                        body = body.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    checkbox(
                                        "trust-host-keys",
                                        self.flow.trust_host_keys,
                                        !self.flow.busy,
                                        div().child(label),
                                        &theme,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if !this.flow.busy {
                                                this.flow.trust_host_keys =
                                                    !this.flow.trust_host_keys;
                                                cx.notify();
                                            }
                                        },
                                    )),
                                )
                                .child(caption(TRUST_HOST_KEYS_NOTE, &theme)),
                        );
                    }
                }
                if self.flow.has_conflicts() {
                    let mut seg = segments(&theme);
                    for (i, p) in POLICIES.into_iter().enumerate() {
                        seg = seg.child(
                            segment(
                                ("policy", i),
                                policy_label(p),
                                self.flow.policy == p,
                                true,
                                &theme,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.flow.policy = p;
                                    cx.notify();
                                },
                            )),
                        );
                    }
                    body = body.child(field("Hosts that already exist", seg, &theme));
                }
                action = s.get("import", false).to_string();
            }
            ImportStep::Done(summary) => {
                body = body.child(div().text_color(theme.success).child(summary.clone()));
                action = "Close".into();
                done = true;
            }
        }
        body = body.children(self.flow.error.clone().map(|e| error_text(e, &theme)));
        let ok = button("import-ok", action, ButtonKind::Primary, &theme);
        backdrop().child(
            modal_panel(460.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    // Fields handle their own Enter / Escape.
                    if !this.focus.is_focused(window) {
                        return;
                    }
                    match e.keystroke.key.as_str() {
                        "enter" if !this.flow.busy => this.next(cx),
                        "escape" => cx.emit(Dismissed),
                        _ => {}
                    }
                }))
                .child(body)
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .when(!done, |d| {
                            d.child(
                                button(
                                    "import-cancel",
                                    s.get("cancel", false).to_string(),
                                    ButtonKind::Secondary,
                                    &theme,
                                )
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                            )
                        })
                        .child(if self.flow.busy {
                            disabled(ok)
                        } else {
                            ok.on_click(cx.listener(|this, _, _, cx| this.next(cx)))
                        }),
                ),
        )
    }
}
