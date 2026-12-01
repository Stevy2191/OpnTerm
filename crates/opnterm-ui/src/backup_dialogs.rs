// SPDX-License-Identifier: GPL-3.0-or-later
//! Server backup dialogs (Settings → Workspaces, admins): where and when
//! backups go, and a new backup key (shown once). Both need the master
//! password; it is checked on this computer and the server gets only the
//! auth key. The form's rules are in `opnterm-state` (`backup`).

use std::rc::Rc;

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::*, px,
};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::secret::Secret;
use opnterm_proto::{BackupStatus, NewBackupKeyResponse};
use opnterm_state::{AppData, BackupForm, Every, TargetKind, WEEKDAYS, backup_key_file_text};
use opnterm_sync::{
    SyncError, admin_backup_probe, admin_new_backup_key, admin_set_backup, server_text,
};
use zeroize::Zeroizing;

use crate::dialogs::Dismissed;
use crate::server_dialogs::{one_time_box, title};
use crate::server_sessions::session_call;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::vault_dialogs::write_private;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, disabled, dropdown, error_text,
    field, modal_footer, modal_panel, segment, segments,
};

/// Called with the server's new backup status after a change.
pub type OnStatus = Rc<dyn Fn(BackupStatus, &mut App)>;

fn interrupted() -> SyncError {
    SyncError::Network("interrupted".into())
}

fn text_field(text: &str, placeholder: &str, cx: &mut App) -> Entity<TextField> {
    let (t, p) = (text.to_string(), placeholder.to_string());
    cx.new(|cx| TextField::new(&t, cx).placeholder(p))
}

fn masked(cx: &mut App) -> Entity<TextField> {
    cx.new(|cx| {
        TextField::new("", cx)
            .masked()
            .placeholder("Master password")
    })
}

fn subscribe<V: EventEmitter<Dismissed> + 'static>(
    fields: &[&Entity<TextField>],
    cx: &mut Context<V>,
    submit: fn(&mut V, &mut Context<V>),
    cancel: fn(&mut V, &mut Context<V>),
) -> Vec<Subscription> {
    fields
        .iter()
        .map(|f| {
            cx.subscribe(*f, move |this: &mut V, _, ev, cx| match ev {
                TextFieldEvent::Submit => submit(this, cx),
                TextFieldEvent::Cancel => cancel(this, cx),
                TextFieldEvent::Changed => {}
            })
        })
        .collect()
}

fn footer(
    theme: &Theme,
    cancel: Option<gpui::Stateful<gpui::Div>>,
    ok: gpui::Stateful<gpui::Div>,
) -> gpui::Div {
    modal_footer(theme)
        .child(div().flex_1())
        .children(cancel)
        .child(ok)
}

// ----- where and when -----

pub struct BackupSettingsDialog {
    data: Entity<AppData>,
    ws: WorkspaceId,
    form: BackupForm,
    /// The OpnTerm server's own SSH public key, for `authorized_keys`.
    public_key: String,
    host: Entity<TextField>,
    port: Entity<TextField>,
    username: Entity<TextField>,
    directory: Entity<TextField>,
    keep: Entity<TextField>,
    password: Entity<TextField>,
    /// The host key the last check found: (fingerprint, type).
    probed: Option<(String, String)>,
    open_dropdown: Option<&'static str>,
    busy: Option<&'static str>,
    note: Option<String>,
    error: Option<String>,
    on_saved: OnStatus,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for BackupSettingsDialog {}

impl Focusable for BackupSettingsDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.password.focus_handle(cx)
    }
}

impl BackupSettingsDialog {
    pub fn new(
        data: Entity<AppData>,
        ws: WorkspaceId,
        status: &BackupStatus,
        on_saved: OnStatus,
        cx: &mut Context<Self>,
    ) -> Self {
        let form = BackupForm::from_settings(status.settings.as_ref());
        let host = text_field(&form.host, "nas.example.lan", cx);
        let port = text_field(&form.port, "22", cx);
        let username = text_field(&form.username, "backup", cx);
        let directory = text_field(&form.directory, "/volume1/opnterm-backups", cx);
        let keep = text_field(&form.keep, "14", cx);
        let password = masked(cx);
        let subs = subscribe(
            &[&host, &port, &username, &directory, &keep, &password],
            cx,
            Self::save,
            Self::cancel,
        );
        BackupSettingsDialog {
            data,
            ws,
            form,
            public_key: status.sftp_public_key.clone(),
            host,
            port,
            username,
            directory,
            keep,
            password,
            probed: None,
            open_dropdown: None,
            busy: None,
            note: None,
            error: None,
            on_saved,
            _subs: subs,
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_none() {
            cx.emit(Dismissed);
        }
    }

    /// Copies the text fields into the form.
    fn read_fields(&mut self, cx: &App) {
        self.form.host = self.host.read(cx).text().to_string();
        self.form.port = self.port.read(cx).text().to_string();
        self.form.username = self.username.read(cx).text().to_string();
        self.form.directory = self.directory.read(cx).text().to_string();
        self.form.keep = self.keep.read(cx).text().to_string();
    }

    fn set_dropdown(&mut self, id: Option<&'static str>, cx: &mut Context<Self>) {
        self.open_dropdown = id;
        cx.notify();
    }

    fn probe(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.read_fields(cx);
        let (host, port) = match self.form.probe_target() {
            Ok(t) => t,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let (h, p) = (host.clone(), port);
        let Some(rx) = session_call(&self.data, self.ws, cx, move |client, shared| async move {
            admin_backup_probe(&client, &shared, &h, p).await
        }) else {
            self.error = Some(SyncError::SignedOut.user_message());
            cx.notify();
            return;
        };
        self.busy = Some("Checking the host key\u{2026}");
        self.error = None;
        self.probed = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match r {
                    Ok(p) => {
                        let fp = server_text(&p.host_key);
                        this.form.host_key = Some((format!("{host}:{port}"), fp.clone()));
                        this.probed = Some((fp, server_text(&p.key_type)));
                    }
                    Err(e) => this.error = Some(e.user_message()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.read_fields(cx);
        let settings = match self.form.settings() {
            Ok(s) => s,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let pw = Secret::from(self.password.read(cx).text().to_string());
        if pw.expose().is_empty() {
            self.error = Some("Enter your master password to change backup settings.".into());
            cx.notify();
            return;
        }
        let ws = self.ws;
        let header = self.data.read(cx).header(ws).cloned();
        let rx = header.and_then(|header| {
            session_call(&self.data, ws, cx, move |client, shared| async move {
                admin_set_backup(&client, &shared, &header, pw.expose(), settings).await
            })
        });
        let Some(rx) = rx else {
            self.error = Some(SyncError::SignedOut.user_message());
            cx.notify();
            return;
        };
        self.busy = Some("Saving\u{2026}");
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                this.password.update(cx, |f, cx| f.set_text("", cx));
                match r {
                    Ok(status) => {
                        (this.on_saved)(status, cx);
                        cx.emit(Dismissed);
                    }
                    Err(e) => this.error = Some(e.user_message()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sftp_fields(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let busy = self.busy.is_some();
        let key = self.public_key.clone();
        let mut d = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .child(field("SFTP server", self.host.clone(), theme)),
                    )
                    .child(
                        div()
                            .w(px(90.0))
                            .child(field("Port", self.port.clone(), theme)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(150.0))
                            .child(field("User", self.username.clone(), theme)),
                    )
                    .child(div().flex_1().child(field(
                        "Folder (must exist)",
                        self.directory.clone(),
                        theme,
                    ))),
            )
            .child(caption(
                "The OpnTerm server signs in with its own key. Add this line to that user\u{2019}s \
                 ~/.ssh/authorized_keys on the SFTP server (no password is stored anywhere):",
                theme,
            ))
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
                            .text_size(px(11.5))
                            .truncate()
                            .child(key.clone()),
                    )
                    .child(
                        button("bk-copy-pub", "Copy", ButtonKind::Secondary, theme)
                            .h(px(30.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(key.clone()));
                                this.note = Some("Public key copied.".into());
                                cx.notify();
                            })),
                    ),
            );
        let check = button("bk-probe", "Check host key", ButtonKind::Secondary, theme).h(px(30.0));
        let check = if busy {
            disabled(check)
        } else {
            check.on_click(cx.listener(|this, _, _, cx| this.probe(cx)))
        };
        self.read_fields(cx);
        let pinned = self.form.pinned_key().map(str::to_string);
        let key_line = match (&self.probed, &pinned) {
            (Some((fp, kt)), _) => Some(format!(
                "{kt} {fp}. Compare it with the SFTP server\u{2019}s own (ssh-keygen -lf \
                 /etc/ssh/ssh_host_*_key.pub). Saving trusts this key; backups stop if it \
                 ever changes."
            )),
            (None, Some(fp)) => Some(format!("Trusted host key: {fp}")),
            (None, None) => None,
        };
        d = d.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(check)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.0))
                        .when_some(key_line, |d, l| d.child(l)),
                ),
        );
        d
    }

    fn schedule(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let every = self.form.every;
        let mut seg = segments(theme);
        for (i, (label, e)) in [
            ("Off", Every::Off),
            ("Daily", Every::Daily),
            ("Weekly", Every::Weekly),
        ]
        .into_iter()
        .enumerate()
        {
            seg = seg.child(
                segment(("bk-every", i), label, every == e, true, theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.form.every = e;
                        cx.notify();
                    },
                )),
            );
        }
        let mut row = div()
            .flex()
            .flex_row()
            .gap(px(10.0))
            .items_center()
            .child(seg);
        if every == Every::Weekly {
            let items = (0..7u8)
                .map(|d| {
                    DropdownItem::new(
                        WEEKDAYS[usize::from(d)],
                        self.form.weekday == d,
                        cx.listener(move |this, _, _, cx| {
                            this.form.weekday = d;
                            this.set_dropdown(None, cx);
                        }),
                    )
                })
                .collect();
            let weak = cx.weak_entity();
            row = row.child(div().w(px(140.0)).child(dropdown(
                "bk-weekday",
                WEEKDAYS[usize::from(self.form.weekday % 7)],
                self.open_dropdown == Some("weekday"),
                true,
                items,
                cx.listener(|this, _, _, cx| this.set_dropdown(Some("weekday"), cx)),
                move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
                },
                theme,
            )));
        }
        if every != Every::Off {
            let items = (0..24u8)
                .map(|h| {
                    DropdownItem::new(
                        format!("{h:02}:00 UTC"),
                        self.form.hour == h,
                        cx.listener(move |this, _, _, cx| {
                            this.form.hour = h;
                            this.set_dropdown(None, cx);
                        }),
                    )
                })
                .collect();
            let weak = cx.weak_entity();
            row = row.child(div().w(px(130.0)).child(dropdown(
                "bk-hour",
                format!("{:02}:00 UTC", self.form.hour % 24),
                self.open_dropdown == Some("hour"),
                true,
                items,
                cx.listener(|this, _, _, cx| this.set_dropdown(Some("hour"), cx)),
                move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
                },
                theme,
            )));
        }
        let now = chrono::Utc::now().timestamp();
        let when = self
            .form
            .settings()
            .map(|s| opnterm_state::schedule_text(&s.schedule, now))
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(row)
            .child(caption(when, theme))
    }
}

impl Render for BackupSettingsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let target = self.form.target;
        let mut seg = segments(&theme);
        for (i, (label, t)) in [
            ("Server\u{2019}s backup folder", TargetKind::Local),
            ("SFTP server", TargetKind::Sftp),
        ]
        .into_iter()
        .enumerate()
        {
            seg = seg.child(
                segment(("bk-target", i), label, target == t, true, &theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.form.target = t;
                        this.error = None;
                        cx.notify();
                    },
                )),
            );
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(22.0))
            .child(title("Server backups"))
            .child(caption(
                "Each backup is one encrypted file holding the server\u{2019}s database and \
                 secret key. Only the backup key opens it.",
                &theme,
            ))
            .child(field("Where", seg, &theme));
        body = match target {
            TargetKind::Local => body.child(caption(
                "The folder set as OPNTERM_BACKUP_DIR in the server\u{2019}s .env (./backups \
                 by default). To keep backups on a NAS, mount its SMB or NFS share on the \
                 server\u{2019}s machine and point OPNTERM_BACKUP_DIR at it (install.sh can \
                 set this up).",
                &theme,
            )),
            TargetKind::Sftp => body.child(self.sftp_fields(&theme, cx)),
        };
        let schedule = self.schedule(&theme, cx);
        body = body
            .child(field("When", schedule, &theme))
            .child(
                div()
                    .w(px(160.0))
                    .child(field("Backups to keep", self.keep.clone(), &theme)),
            )
            .child(field("Master password", self.password.clone(), &theme))
            .children(self.busy.map(|b| caption(b, &theme)))
            .children(self.note.clone().map(|n| caption(n, &theme)))
            .children(self.error.clone().map(|e| error_text(e, &theme)));
        let busy = self.busy.is_some();
        let ok = button("bk-save", "Save", ButtonKind::Primary, &theme);
        let ok = if busy {
            disabled(ok)
        } else {
            ok.on_click(cx.listener(|this, _, _, cx| this.save(cx)))
        };
        let cancel = button(
            "bk-cancel",
            theme.strings.get("cancel", false).to_string(),
            ButtonKind::Secondary,
            &theme,
        )
        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)));
        backdrop().child(modal_panel(560.0, &theme).child(body).child(footer(
            &theme,
            Some(cancel),
            ok,
        )))
    }
}

// ----- backup key -----

pub struct BackupKeyDialog {
    data: Entity<AppData>,
    ws: WorkspaceId,
    host: String,
    replacing: bool,
    password: Entity<TextField>,
    key: Option<NewBackupKeyResponse>,
    stored: bool,
    busy: bool,
    note: Option<String>,
    error: Option<String>,
    on_created: OnStatus,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for BackupKeyDialog {}

impl Focusable for BackupKeyDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.password.focus_handle(cx)
    }
}

impl BackupKeyDialog {
    pub fn new(
        data: Entity<AppData>,
        ws: WorkspaceId,
        host: String,
        replacing: bool,
        on_created: OnStatus,
        cx: &mut Context<Self>,
    ) -> Self {
        let password = masked(cx);
        let subs = subscribe(&[&password], cx, Self::submit, Self::cancel);
        BackupKeyDialog {
            data,
            ws,
            host,
            replacing,
            password,
            key: None,
            stored: false,
            busy: false,
            note: None,
            error: None,
            on_created,
            _subs: subs,
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        // Once the key exists it must be stored before closing.
        if !self.busy && self.key.is_none() {
            cx.emit(Dismissed);
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.key.is_some() {
            if self.stored {
                cx.emit(Dismissed);
            }
            return;
        }
        let pw = Secret::from(self.password.read(cx).text().to_string());
        if pw.expose().is_empty() {
            self.error = Some("Enter your master password.".into());
            cx.notify();
            return;
        }
        let ws = self.ws;
        let header = self.data.read(cx).header(ws).cloned();
        let rx = header.and_then(|header| {
            session_call(&self.data, ws, cx, move |client, shared| async move {
                let key = admin_new_backup_key(&client, &shared, &header, pw.expose()).await?;
                let status = opnterm_sync::admin_backup_status(&client, &shared)
                    .await
                    .ok();
                Ok::<_, SyncError>((key, status))
            })
        });
        let Some(rx) = rx else {
            self.error = Some(SyncError::SignedOut.user_message());
            cx.notify();
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.password.update(cx, |f, cx| f.set_text("", cx));
                match r {
                    Ok((key, status)) => {
                        this.key = Some(key);
                        if let Some(s) = status {
                            (this.on_created)(s, cx);
                        }
                    }
                    Err(e) => this.error = Some(e.user_message()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn file_text(&self) -> Option<Zeroizing<String>> {
        let k = self.key.as_ref()?;
        Some(Zeroizing::new(backup_key_file_text(
            &self.host, &k.key, &k.key_id,
        )))
    }

    fn save_text(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.file_text() else { return };
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some("OpnTerm Server Backup Key.txt"));
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match chosen {
                    Ok(Ok(Some(path))) => match write_private(&path, text.as_bytes()) {
                        Ok(()) => format!("Saved to {}", path.display()),
                        Err(e) => format!("Could not save: {e}"),
                    },
                    Ok(Ok(None)) | Err(_) => return,
                    Ok(Err(e)) => format!("No save panel is available: {e}"),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for BackupKeyDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(22.0))
            .child(title(if self.replacing {
                "New backup key"
            } else {
                "Create the backup key"
            }))
            .child(caption(self.host.clone(), &theme));
        let primary;
        let enabled;
        if let Some(k) = &self.key {
            primary = "Done";
            enabled = self.stored;
            let key = k.key.clone();
            body = body
                .child(div().text_color(theme.text_muted).child(
                    "This is the only time the backup key is shown. Without it no backup of \
                     this server can be restored. Keep it apart from the backups, for example \
                     in your password manager.",
                ))
                .child(one_time_box(
                    div().child(key.clone()).into_any_element(),
                    &theme,
                ))
                .child(caption(format!("Key id {}", k.key_id), &theme))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            button("bkk-copy", "Copy", ButtonKind::Secondary, &theme).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(key.clone()));
                                    this.note = Some("Copied to the clipboard.".into());
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            button(
                                "bkk-save",
                                "Save as text\u{2026}",
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.save_text(cx))),
                        ),
                )
                .children(self.note.clone().map(|n| caption(n, &theme)))
                .child(
                    checkbox(
                        "bkk-stored",
                        self.stored,
                        true,
                        div().child("I\u{2019}ve stored the backup key"),
                        &theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stored = !this.stored;
                        cx.notify();
                    })),
                );
        } else {
            primary = if self.replacing {
                "Create new key"
            } else {
                "Create key"
            };
            enabled = !self.busy;
            body = body
                .child(div().text_color(theme.text_muted).child(if self.replacing {
                    "New backups will use the new key. Backups already made still need the \
                     old key, so keep it until they are gone."
                } else {
                    "Backups are encrypted with this key. The server keeps it sealed so it \
                     can make backups on its own; you get it once, to restore with."
                }))
                .child(field("Master password", self.password.clone(), &theme))
                .when(self.busy, |d| d.child(caption("Creating\u{2026}", &theme)));
        }
        body = body.children(self.error.clone().map(|e| error_text(e, &theme)));
        let ok = button("bkk-ok", primary, ButtonKind::Primary, &theme);
        let ok = if enabled {
            ok.on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
        } else {
            disabled(ok)
        };
        let cancel = self.key.is_none().then(|| {
            button(
                "bkk-cancel",
                theme.strings.get("cancel", false).to_string(),
                ButtonKind::Secondary,
                &theme,
            )
            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
        });
        backdrop().child(
            modal_panel(480.0, &theme)
                .child(body)
                .child(footer(&theme, cancel, ok)),
        )
    }
}
