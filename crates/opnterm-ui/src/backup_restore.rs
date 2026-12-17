// SPDX-License-Identifier: GPL-3.0-or-later
//! Whole-workspace export, "Back up OpnTerm…" and "Restore from backup…".
//!
//! A backup is one encrypted `.opnbackup` file with every unlocked Local
//! workspace (with its secrets), the settings, highlighting profiles and
//! imported skins. Restoring makes new workspaces (never merging), adds
//! profiles and skins that are not here yet, and can replace the settings.
//! Reading, writing and decrypting run off the UI thread ([`offload`]);
//! the rules and texts are in `opnterm-state` (`app_backup`).
//!
//! When the platform has no file panel, a path field appears instead.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use opnterm_core::backup::{AppBackup, BackupError, backup_version, read_backup, write_backup};
use opnterm_core::export::Selection;
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::WorkspaceKind;
use opnterm_core::secret::Secret;
use opnterm_state::{
    AppData, BackupContents, BackupSources, ItemAction, ProfileLibrary, RestoreOutcome,
    RestorePlan, RestoreVault, SettingsFile, backup_error_text, backup_file_name,
    backup_passphrase, backup_profiles, backup_settings, build_backup, export_file_name,
    needs_overwrite_confirm, plan_restore, read_backup_file, read_skins, restore_profiles,
    restore_skins, restore_workspaces, security_setting_changes, server_reminders,
    write_backup_file,
};
use opnterm_vault::KdfParams;

use crate::dialogs::Dismissed;
use crate::modal::ModalLayer;
use crate::offload::offload;
use crate::profiles::Profiles;
use crate::settings::{AppSettings, UserSkins, apply_appearance, load_user_fonts};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::transfer::ExportDialog;
use crate::vault_dialogs::SetupDialog;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, checkbox, disabled, error_text, field, modal_footer,
    modal_panel,
};

fn title(t: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(16.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(t.into())
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn bullet(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .gap(px(6.0))
        .child(div().text_color(theme.text_muted).child("\u{2022}"))
        .child(div().flex_1().child(text.into()))
}

fn masked(placeholder: &str, cx: &mut App) -> Entity<TextField> {
    let p = placeholder.to_string();
    cx.new(|cx| TextField::new("", cx).masked().placeholder(p))
}

fn skins_dir(cx: &App) -> Option<PathBuf> {
    UserSkins::get(cx).dir
}

/// Restores being applied right now. The app does not lock while one runs
/// (see [`restore_in_progress`]): a lock would close the dialog half way.
#[derive(Default)]
struct RestoresRunning(usize);

impl Global for RestoresRunning {}

/// Whether a restore is being applied (workspaces, profiles, skins and
/// settings): the app defers locking until it is done (it takes seconds).
pub fn restore_in_progress(cx: &App) -> bool {
    cx.try_global::<RestoresRunning>().is_some_and(|r| r.0 > 0)
}

fn restore_started(cx: &mut App) {
    cx.default_global::<RestoresRunning>().0 += 1;
}

fn restore_finished(cx: &mut App) {
    let r = cx.default_global::<RestoresRunning>();
    r.0 = r.0.saturating_sub(1);
}

// ----- whole-workspace export -----

/// "Export workspace…": the export dialog for all of `w` (folders, hosts,
/// credentials, snippets and trusted host keys).
pub fn export_workspace_dialog(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    w: WorkspaceId,
    cx: &mut App,
) {
    let d = data.read(cx);
    if !d.is_unlocked(w) {
        return;
    }
    let Some(name) = d.workspace(w).map(|x| x.name.clone()) else {
        return;
    };
    let file = export_file_name(&name);
    let data = data.clone();
    let view = cx.new(|cx| {
        ExportDialog::new(data, w, Selection::default(), &name, file, cx).whole_workspace(&name)
    });
    modals.update(cx, |m, cx| m.show(view, cx));
}

// ----- back up -----

/// "Back up OpnTerm…".
pub fn open_backup(data: &Entity<AppData>, modals: &Entity<ModalLayer>, cx: &mut App) {
    let data = data.clone();
    let view = cx.new(|cx| BackupDialog::new(data, cx));
    modals.update(cx, |m, cx| m.show(view, cx));
}

/// Writes everything to one encrypted `.opnbackup` file.
pub struct BackupDialog {
    data: Entity<AppData>,
    passphrase: Entity<TextField>,
    confirm: Entity<TextField>,
    path: Entity<TextField>,
    use_path_field: bool,
    overwrite: Option<PathBuf>,
    file_name: String,
    busy: bool,
    message: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for BackupDialog {}

impl Focusable for BackupDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.passphrase.focus_handle(cx)
    }
}

impl BackupDialog {
    pub fn new(data: Entity<AppData>, cx: &mut Context<Self>) -> Self {
        let passphrase = masked("At least 12 characters", cx);
        let confirm = masked("Repeat passphrase", cx);
        let file_name = backup_file_name(chrono::Local::now().date_naive());
        let default_path = home().join(&file_name);
        let path = cx.new(|cx| TextField::new(&default_path.to_string_lossy(), cx).mono());
        let mut subs = Vec::new();
        for f in [&passphrase, &confirm, &path] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.back_up(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => this.overwrite = None,
            }));
        }
        BackupDialog {
            data,
            passphrase,
            confirm,
            path,
            use_path_field: false,
            overwrite: None,
            file_name,
            busy: false,
            message: None,
            _subs: subs,
        }
    }

    fn fail(&mut self, m: impl Into<String>, cx: &mut Context<Self>) {
        self.busy = false;
        self.message = Some((false, m.into()));
        cx.notify();
    }

    fn back_up(&mut self, cx: &mut Context<Self>) {
        if self.busy || matches!(self.message, Some((true, _))) {
            return;
        }
        let pass = self.passphrase.read(cx).text().to_string();
        let again = self.confirm.read(cx).text().to_string();
        if let Err(e) = backup_passphrase(&pass, &again) {
            return self.fail(e, cx);
        }
        if self.use_path_field {
            let path = PathBuf::from(self.path.read(cx).text().trim());
            if path.as_os_str().is_empty() {
                return self.fail("Enter where to save the backup.", cx);
            }
            if needs_overwrite_confirm(path.exists(), false)
                && self.overwrite.as_ref() != Some(&path)
            {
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
                        format!("No save panel is available ({e}). Type a path and back up again."),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn write(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let pass = Secret::from(self.passphrase.read(cx).text().to_string());
        let again = self.confirm.read(cx).text().to_string();
        if let Err(e) = backup_passphrase(pass.expose(), &again) {
            return self.fail(e, cx);
        }
        let sources = BackupSources::from_data(self.data.read(cx));
        let settings = SettingsFile::new(AppSettings::get(cx)).to_json();
        let profiles = backup_profiles(&Profiles::lib(cx));
        let skins = skins_dir(cx);
        self.busy = true;
        self.overwrite = None;
        cx.notify();
        let target = path.clone();
        // Reading skins, encrypting (Argon2) and writing: off the UI thread.
        let rx = offload(cx, move || {
            let (skins, skipped) = skins.map(|d| read_skins(&d)).unwrap_or_default();
            let now = chrono::Utc::now().timestamp();
            let backup = build_backup(&sources, Some(settings), profiles, skins, now);
            let bytes = write_backup(&backup, pass.expose()).map_err(|e| e.to_string())?;
            write_backup_file(&target, &bytes).map_err(|e| e.to_string())?;
            Ok::<_, String>(skipped)
        });
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("interrupted".into()));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match r {
                    Ok(skipped) => {
                        this.passphrase.update(cx, |f, cx| f.set_text("", cx));
                        this.confirm.update(cx, |f, cx| f.set_text("", cx));
                        let mut t = format!("Saved to {}", path.display());
                        if !skipped.is_empty() {
                            t.push_str(&format!(
                                ". Left out (too large or unreadable): {}",
                                skipped.join(", ")
                            ));
                        }
                        (true, t)
                    }
                    Err(e) => (false, format!("Could not back up: {e}")),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for BackupDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let done = matches!(self.message, Some((true, _)));
        // Names only: the contents (with secrets) are read when writing.
        let sources = BackupContents::from_data(self.data.read(cx));
        let profiles = Profiles::lib(cx).user.len();
        let skins = UserSkins::get(cx).skins.len();
        let names = sources.workspaces.clone();
        let mut list = div().flex().flex_col().gap(px(4.0)).child(bullet(
            if names.is_empty() {
                "No unlocked Local workspace".to_string()
            } else {
                format!(
                    "{} with their passwords and keys: {}",
                    if names.len() == 1 {
                        "1 Local workspace".to_string()
                    } else {
                        format!("{} Local workspaces", names.len())
                    },
                    names.join(", ")
                )
            },
            &theme,
        ));
        list = list
            .child(bullet("Settings", &theme))
            .child(bullet(format!("{profiles} highlighting profiles"), &theme))
            .child(bullet(format!("{skins} imported skins"), &theme));
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(20.0))
            .child(title("Back up OpnTerm"))
            .child(div().text_color(theme.text_muted).child(
                "One encrypted file with what you need to set OpnTerm up again on a new \
                 computer:",
            ))
            .child(list);
        if !sources.locked.is_empty() {
            body = body.child(
                div()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.danger_bg)
                    .text_color(theme.danger)
                    .child(format!(
                        "Locked, so left out: {}. Unlock them first to include them.",
                        sources.locked.join(", ")
                    )),
            );
        }
        if !sources.server_accounts.is_empty() {
            let accounts = server_reminders(&sources.server_accounts).join("; ");
            body = body.child(caption(
                format!(
                    "Server workspaces are not in the file: they come back when you sign in \
                     to the server again. The backup lists the accounts to sign in to: \
                     {accounts}."
                ),
                &theme,
            ));
        }
        body = body.child(caption(
            "Never included: master passwords, recovery keys, server sign-ins, Dashboard \
             history and session logs.",
            &theme,
        ));
        if !done {
            body = body
                .child(field("Passphrase", self.passphrase.clone(), &theme))
                .child(field("Repeat passphrase", self.confirm.clone(), &theme))
                .child(caption(
                    "You need this passphrase to restore the backup. OpnTerm cannot recover it.",
                    &theme,
                ));
            if self.use_path_field {
                body = body.child(field("Save to", self.path.clone(), &theme));
            }
        }
        body = body.children(self.message.clone().map(|(ok, m)| {
            if ok {
                div().text_color(theme.success).child(m)
            } else {
                error_text(m, &theme)
            }
        }));
        let label = if self.overwrite.is_some() {
            "Replace"
        } else if self.busy {
            "Backing up\u{2026}"
        } else if self.use_path_field {
            "Back up"
        } else {
            "Back up\u{2026}"
        };
        let ok = button(
            "backup-ok",
            label,
            if self.overwrite.is_some() {
                ButtonKind::Danger
            } else {
                ButtonKind::Primary
            },
            &theme,
        );
        backdrop().child(
            modal_panel(500.0, &theme).child(body).child(
                modal_footer(&theme)
                    .child(div().flex_1())
                    .child(
                        button(
                            "backup-cancel",
                            if done {
                                "Close".to_string()
                            } else {
                                theme.strings.get("cancel", false).to_string()
                            },
                            ButtonKind::Secondary,
                            &theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    )
                    .when(!done, |d| {
                        d.child(if self.busy {
                            disabled(ok)
                        } else {
                            ok.on_click(cx.listener(|this, _, _, cx| this.back_up(cx)))
                        })
                    }),
            ),
        )
    }
}

// ----- restore -----

/// "Restore from backup…". Restored workspaces get the master password of
/// an unlocked Local workspace; without one (first launch, or only server
/// workspaces) a new master password is set first, and the returned
/// setup dialog is that step. `on_close` runs (deferred) whenever the
/// restore dialog closes, however it ends, so the app can go back to its
/// first-run setup if there is still no workspace.
pub fn open_restore(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    on_close: impl Fn(&mut App) + 'static,
    cx: &mut App,
) -> Option<Entity<SetupDialog>> {
    let on_close: Rc<dyn Fn(&mut App)> = Rc::new(on_close);
    let watch = move |view: &Entity<RestoreDialog>, cx: &mut App| {
        let on_close = on_close.clone();
        cx.subscribe(view, move |_, _: &Dismissed, cx| {
            let on_close = on_close.clone();
            cx.defer(move |cx| on_close(cx));
        })
        .detach();
    };
    let like = {
        let d = data.read(cx);
        d.workspaces()
            .iter()
            .filter(|w| matches!(w.kind, WorkspaceKind::Local) && d.account_of(w.id).is_none())
            .map(|w| w.id)
            .find(|w| d.is_unlocked(*w))
    };
    if let Some(w) = like {
        let data = data.clone();
        let view = cx.new(|cx| RestoreDialog::new(data, RestoreVault::Like(w), false, cx));
        watch(&view, cx);
        modals.update(cx, |m, cx| m.show(view, cx));
        return None;
    }
    let name = Theme::get(cx)
        .strings
        .get("local_workspace", false)
        .to_string();
    let (d2, m2) = (data.clone(), modals.clone());
    let view = cx.new(|cx| {
        SetupDialog::new(data.clone(), name, KdfParams::default(), cx).for_restore(Box::new(
            move |vault, header, cx| {
                let first = d2.read(cx).needs_setup();
                let view = cx.new(|cx| {
                    RestoreDialog::new(d2, RestoreVault::Fresh(vault, header), first, cx)
                });
                watch(&view, cx);
                m2.update(cx, |m, cx| m.show(view, cx));
            },
        ))
    });
    modals.update(cx, |m, cx| m.show(view.clone(), cx));
    Some(view)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    PickFile,
    Passphrase,
    Preview,
    Done,
}

/// Restores an `.opnbackup` file: file, passphrase, preview, restore.
pub struct RestoreDialog {
    data: Entity<AppData>,
    vault: Option<RestoreVault>,
    /// The password note in the preview.
    vault_note: String,
    first_launch: bool,
    step: Step,
    busy: bool,
    error: Option<String>,
    bytes: Arc<Vec<u8>>,
    backup: Option<Arc<AppBackup>>,
    plan: Option<RestorePlan>,
    outcome: Option<RestoreOutcome>,
    passphrase: Entity<TextField>,
    path: Entity<TextField>,
    use_path_field: bool,
    focus: FocusHandle,
    focused_for: Option<(Step, bool)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for RestoreDialog {}

impl Focusable for RestoreDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.step {
            Step::Passphrase => self.passphrase.focus_handle(cx),
            Step::PickFile if self.use_path_field => self.path.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl RestoreDialog {
    pub fn new(
        data: Entity<AppData>,
        vault: RestoreVault,
        first_launch: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let passphrase = masked("The backup\u{2019}s passphrase", cx);
        let path = cx.new(|cx| {
            TextField::new("", cx)
                .mono()
                .placeholder("/path/to/OpnTerm-backup.opnbackup")
        });
        let mut subs = Vec::new();
        for f in [&passphrase, &path] {
            subs.push(cx.subscribe(f, |this: &mut Self, _, ev, cx| match ev {
                TextFieldEvent::Submit => this.next(cx),
                TextFieldEvent::Cancel => this.cancel(cx),
                TextFieldEvent::Changed => {}
            }));
        }
        let vault_note = match &vault {
            RestoreVault::Like(w) => format!(
                "The restored workspaces use the master password of \u{201c}{}\u{201d}.",
                data.read(cx)
                    .workspace(*w)
                    .map(|w| w.name.clone())
                    .unwrap_or_default()
            ),
            RestoreVault::Fresh(..) => {
                "The restored workspaces use the master password you just chose.".into()
            }
        };
        RestoreDialog {
            data,
            vault: Some(vault),
            vault_note,
            first_launch,
            step: Step::PickFile,
            busy: false,
            error: None,
            bytes: Arc::new(Vec::new()),
            backup: None,
            plan: None,
            outcome: None,
            passphrase,
            path,
            use_path_field: false,
            focus: cx.focus_handle(),
            focused_for: None,
            _subs: subs,
        }
    }

    fn fallback_name(cx: &App) -> String {
        Theme::get(cx)
            .strings
            .get("local_workspace", false)
            .to_string()
    }

    /// Closes. A vault made for this restore on a first launch is not
    /// thrown away: it becomes an empty workspace, as the plain setup does.
    /// If even that fails, the app's `on_close` (see [`open_restore`])
    /// brings the first-run setup back.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.first_launch
            && let Some(RestoreVault::Fresh(v, h)) = self.vault.take()
        {
            let name = Self::fallback_name(cx);
            self.data.update(cx, |d, cx| {
                if let Err(e) = d.add_workspace(&name, WorkspaceKind::Local, v, h) {
                    eprintln!("OpnTerm: could not create the workspace: {e}");
                }
                cx.notify();
            });
        }
        self.backup = None;
        cx.emit(Dismissed);
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        match self.step {
            Step::PickFile => self.pick(cx),
            Step::Passphrase => self.decrypt(cx),
            Step::Preview => self.apply(cx),
            Step::Done => cx.emit(Dismissed),
        }
        cx.notify();
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        if self.use_path_field {
            let path = PathBuf::from(self.path.read(cx).text().trim());
            if path.as_os_str().is_empty() {
                self.error = Some("Enter the backup file\u{2019}s path.".into());
                return;
            }
            self.read_file(path, cx);
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Restore".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |this, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        if let Some(p) = paths.into_iter().next() {
                            this.read_file(p, cx);
                        }
                    }
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(e)) => {
                        this.use_path_field = true;
                        this.error = Some(format!(
                            "No open panel is available ({e}). Type the backup file\u{2019}s path."
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        let rx = offload(cx, move || {
            let bytes = read_backup_file(&path)?;
            backup_version(&bytes).map_err(|e| backup_error_text(&e))?;
            Ok::<_, String>(bytes)
        });
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("interrupted".into()));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(bytes) => {
                        this.bytes = Arc::new(bytes);
                        this.step = Step::Passphrase;
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn decrypt(&mut self, cx: &mut Context<Self>) {
        let pass = Secret::from(self.passphrase.read(cx).text().to_string());
        if pass.expose().is_empty() {
            self.error = Some("Enter the backup\u{2019}s passphrase.".into());
            return;
        }
        self.busy = true;
        self.error = None;
        let bytes = self.bytes.clone();
        let skins = skins_dir(cx);
        // Decrypting runs Argon2; reading this computer's skins to compare
        // is disk work: both off the UI thread.
        let rx = offload(cx, move || {
            let b = read_backup(&bytes, pass.expose())?;
            let (existing, _) = skins.map(|d| read_skins(&d)).unwrap_or_default();
            Ok::<_, BackupError>((b, existing))
        });
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(BackupError::WrongPassphrase));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok((backup, existing_skins)) => {
                        let names: Vec<String> = this
                            .data
                            .read(cx)
                            .workspaces()
                            .iter()
                            .map(|w| w.name.clone())
                            .collect();
                        let profiles = backup_profiles(&Profiles::lib(cx));
                        this.plan = Some(plan_restore(
                            &backup,
                            &names,
                            &profiles,
                            &existing_skins,
                            this.first_launch,
                        ));
                        this.backup = Some(Arc::new(backup));
                        this.passphrase.update(cx, |f, cx| f.set_text("", cx));
                        this.bytes = Arc::new(Vec::new());
                        this.step = Step::Preview;
                    }
                    Err(e) => this.error = Some(backup_error_text(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let (Some(backup), Some(plan), Some(vault)) =
            (self.backup.clone(), self.plan.clone(), self.vault.take())
        else {
            return;
        };
        let fallback = Self::fallback_name(cx);
        let mut out = RestoreOutcome::default();
        // Workspaces go into the database, like an import. A vault that
        // could not be stored at all is dropped: with no workspace the app
        // shows its first-run setup again when this dialog closes.
        self.data.update(cx, |d, cx| {
            let _ = restore_workspaces(d, &backup, &plan, vault, &fallback, &mut out);
            cx.notify();
        });
        // Profiles and skins are files: written off the UI thread. The app
        // does not lock meanwhile, and the global updates below do not
        // depend on this dialog still being open.
        self.busy = true;
        restore_started(cx);
        let lib: ProfileLibrary = (*Profiles::lib(cx)).clone();
        let skins = skins_dir(cx);
        let (b2, p2) = (backup.clone(), plan.clone());
        let rx = offload(cx, move || {
            let mut lib = lib;
            let mut out = out;
            restore_profiles(&mut lib, &b2, &p2, &mut out);
            match &skins {
                Some(d) => restore_skins(d, &b2, &p2, &mut out),
                None if p2.skins.iter().any(|s| s.1 == ItemAction::Add) => out
                    .errors
                    .push("OpnTerm has no data folder to keep skins in.".into()),
                None => {}
            }
            (lib, out)
        });
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await;
            let out = cx.update(|cx| {
                restore_finished(cx);
                let Ok((lib, mut out)) = r else {
                    return None;
                };
                if out.profiles_added > 0 {
                    Profiles::install(lib, cx);
                }
                if out.skins_added > 0
                    && let Some(d) = skins_dir(cx)
                {
                    cx.set_global(UserSkins::load(d));
                    load_user_fonts(cx);
                }
                if plan.replace_settings
                    && let Some(file) = backup_settings(&backup)
                {
                    AppSettings::update(cx, |s| {
                        // Per device: it needs a keychain item made here.
                        let login_unlock = s.login_unlock;
                        *s = file.settings;
                        s.login_unlock = login_unlock;
                    });
                    out.settings_replaced = true;
                }
                apply_appearance(cx);
                Some(out)
            });
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match out {
                    Some(out) => {
                        this.outcome = Some(out);
                        this.backup = None;
                        this.step = Step::Done;
                    }
                    None => this.error = Some("The restore was interrupted.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn focus_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = (self.step, self.use_path_field);
        if self.focused_for == Some(key) {
            return;
        }
        self.focused_for = Some(key);
        match self.step {
            Step::Passphrase => self.passphrase.update(cx, |f, cx| f.focus(window, cx)),
            Step::PickFile if self.use_path_field => {
                self.path.update(cx, |f, cx| f.focus(window, cx))
            }
            _ => self.focus.focus(window, cx),
        }
    }

    fn preview(&self, cx: &mut Context<Self>, theme: &Theme, mut body: gpui::Div) -> gpui::Div {
        let Some(plan) = &self.plan else {
            return body;
        };
        body = body.child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(plan.headline()),
        );
        if !plan.workspaces.is_empty() {
            let names: Vec<String> = plan.workspaces.iter().map(|w| w.name.clone()).collect();
            body = body.child(bullet(
                format!("New workspaces: {}", names.join(", ")),
                theme,
            ));
        }
        for n in plan.notes() {
            body = body.child(bullet(n, theme));
        }
        body = body.child(caption(self.vault_note.clone(), theme));
        if !plan.server_accounts.is_empty() {
            body = body.child(caption(
                format!(
                    "Server workspaces are not in a backup. Afterwards, sign in again to: {}.",
                    server_reminders(&plan.server_accounts).join("; ")
                ),
                theme,
            ));
        }
        if plan.has_settings {
            body = body.child(
                checkbox(
                    "replace-settings",
                    plan.replace_settings,
                    !self.busy,
                    div().child("Replace this computer\u{2019}s settings with the backup\u{2019}s"),
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.busy
                        && let Some(p) = &mut this.plan
                    {
                        p.replace_settings = !p.replace_settings;
                        cx.notify();
                    }
                })),
            );
            if let Some(file) = self.backup.as_deref().and_then(backup_settings) {
                let changes = security_setting_changes(&AppSettings::get(cx), &file.settings);
                if !changes.is_empty() {
                    body = body.child(caption(
                        if plan.replace_settings {
                            "These security settings will change:"
                        } else {
                            "Replacing the settings would change these security settings:"
                        },
                        theme,
                    ));
                    for c in changes {
                        body = body.child(bullet(c, theme));
                    }
                }
            }
        }
        body
    }
}

impl Render for RestoreDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focused_for.is_some() {
            self.focus_step(window, cx);
        } else {
            self.focused_for = Some((Step::PickFile, false));
        }
        let theme = Theme::get(cx).clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(20.0))
            .child(title("Restore from a backup"));
        let action: String;
        match self.step {
            Step::PickFile => {
                body = body.child(div().text_color(theme.text_muted).child(
                    "Choose an .opnbackup file made with Back up OpnTerm. Its workspaces are \
                     added as new workspaces; nothing here is overwritten.",
                ));
                if self.use_path_field {
                    body = body.child(field("File", self.path.clone(), &theme));
                    action = "Continue".into();
                } else {
                    action = if self.busy {
                        "Reading\u{2026}".into()
                    } else {
                        "Choose file\u{2026}".into()
                    };
                }
            }
            Step::Passphrase => {
                body = body
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child("Enter the passphrase the backup was made with."),
                    )
                    .child(field("Passphrase", self.passphrase.clone(), &theme));
                action = if self.busy {
                    "Opening\u{2026}".into()
                } else {
                    "Continue".into()
                };
            }
            Step::Preview => {
                body = self.preview(cx, &theme, body);
                action = if self.busy {
                    "Restoring\u{2026}".into()
                } else {
                    "Restore".into()
                };
            }
            Step::Done => {
                if let Some(out) = &self.outcome {
                    body = body.child(div().text_color(theme.success).child(out.summary()));
                    let names: Vec<String> = out.workspaces.iter().map(|w| w.1.clone()).collect();
                    if !names.is_empty() {
                        body =
                            body.child(bullet(format!("Workspaces: {}", names.join(", ")), &theme));
                    }
                    for e in &out.errors {
                        body = body.child(error_text(e.clone(), &theme));
                    }
                }
                if let Some(plan) = &self.plan
                    && !plan.server_accounts.is_empty()
                {
                    body =
                        body.child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(
                            "Sign in to these server accounts to get their workspaces back:",
                        ));
                    for r in server_reminders(&plan.server_accounts) {
                        body = body.child(bullet(r, &theme));
                    }
                    body = body.child(
                        div().flex().child(
                            button(
                                "restore-sign-in",
                                "Add server account\u{2026}",
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .on_click(cx.listener(
                                |_, _, window, cx| {
                                    cx.emit(Dismissed);
                                    window.dispatch_action(Box::new(crate::AddWorkspace), cx);
                                },
                            )),
                        ),
                    );
                }
                action = "Close".into();
            }
        }
        body = body.children(self.error.clone().map(|e| error_text(e, &theme)));
        let ok = button("restore-ok", action, ButtonKind::Primary, &theme);
        let done = self.step == Step::Done;
        let cancel_label =
            if self.first_launch && matches!(self.vault, Some(RestoreVault::Fresh(..))) {
                "Skip: start with an empty workspace".to_string()
            } else {
                theme.strings.get("cancel", false).to_string()
            };
        backdrop().child(
            modal_panel(520.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if !this.focus.is_focused(window) {
                        return;
                    }
                    match e.keystroke.key.as_str() {
                        "enter" => this.next(cx),
                        "escape" if this.step == Step::Done => cx.emit(Dismissed),
                        "escape" => this.cancel(cx),
                        _ => {}
                    }
                }))
                .child(body)
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .when(!done, |d| {
                            let c = button(
                                "restore-cancel",
                                cancel_label,
                                ButtonKind::Secondary,
                                &theme,
                            );
                            d.child(if self.busy {
                                disabled(c)
                            } else {
                                c.on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                            })
                        })
                        .child(if self.busy {
                            disabled(ok)
                        } else {
                            ok.on_click(cx.listener(|this, _, _, cx| this.next(cx)))
                        }),
                ),
        )
    }
}
