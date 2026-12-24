// SPDX-License-Identifier: GPL-3.0-or-later
//! Editor tabs (#157) in the window: opening a file from a Files tab,
//! signing in again, and the questions before unsaved changes are lost.

use std::rc::Rc;

use gpui::{AppContext, Context, Entity};
use opnterm_core::files::FileEntry;
use opnterm_state::{TabId, TabKind, TabStatus};
use opnterm_ui::widgets::ButtonKind;
use opnterm_ui::{Choice, ChoiceDialog, EDITOR_TITLE_GAP, EditorEvent, EditorView, OpenedFile};

use super::{FilesTab, Shell};
use crate::files::SudoPassword;

impl Shell {
    /// A file picked in the Files tab `files`: shows its editor when it is
    /// open already, else has the tab read it.
    pub(super) fn want_edit(
        &mut self,
        files: TabId,
        entry: FileEntry,
        path: String,
        cx: &mut Context<Self>,
    ) {
        if !self.show_editor(files, &path, cx)
            && let Some(view) = self.content.files.get(&files).cloned()
        {
            view.update(cx, |v, cx| v.read_for_editor(entry, path, cx));
        }
    }

    /// Shows the editor of the file `path` on the host of `files`, if open.
    fn show_editor(&mut self, files: TabId, path: &str, cx: &mut Context<Self>) -> bool {
        let Some(ft) = self.files_tabs.get(&files) else {
            return false;
        };
        let open = self.content.editors.iter().find(|(t, v)| {
            v.read(cx).path() == path && self.editor_tabs.get(t).is_some_and(|e| e.host == ft.host)
        });
        let Some(tab) = open.map(|(t, _)| *t) else {
            return false;
        };
        self.update(cx, |w| w.activate(tab));
        true
    }

    /// Opens an editor tab for a file that the Files tab `files` read.
    pub(super) fn open_editor(&mut self, files: TabId, file: OpenedFile, cx: &mut Context<Self>) {
        if self.show_editor(files, &file.path, cx) {
            return;
        }
        let (Some(ft), Some(remote)) = (
            self.files_tabs.get(&files).copied(),
            self.content
                .files
                .get(&files)
                .and_then(|v| v.read(cx).remote()),
        ) else {
            return;
        };
        let host = self
            .workbench
            .read(cx)
            .tab(files)
            .map_or_else(String::new, |t| t.title.clone());
        let modals = self.modals.clone();
        let name = host.clone();
        let view = cx.new(|cx| EditorView::new(name, file, remote, modals, cx));
        let title = format!("{}{EDITOR_TITLE_GAP}{host}", view.read(cx).name());
        let mut tab = None;
        self.update(cx, |w| {
            let t = w.open(TabKind::Editor(ft.host), title);
            w.set_status(t, TabStatus::Connected);
            tab = Some(t);
        });
        let Some(tab) = tab else { return };
        self.editor_tabs.insert(tab, ft);
        let sub = cx.subscribe(
            &view,
            move |this: &mut Shell, view, ev: &EditorEvent, cx| match ev {
                EditorEvent::Changed => {
                    let unsaved = view.read(cx).is_unsaved();
                    if unsaved {
                        this.ask_again_before_quit();
                    }
                    let new = this.workbench.update(cx, |w, cx| {
                        let new = w.set_unsaved(tab, unsaved);
                        if new {
                            cx.notify();
                        }
                        new
                    });
                    if new && !unsaved {
                        this.file_saved(tab, view.read(cx).path().to_string(), cx);
                    }
                }
                EditorEvent::Close => this.update(cx, |w| w.close_entry(tab)),
                EditorEvent::Reconnect => this.reconnect_editor(tab, cx),
            },
        );
        self.subscriptions.insert(tab, sub);
        Rc::make_mut(&mut self.content).editors.insert(tab, view);
        cx.notify();
    }

    /// The Files tabs of the editor's host list the file anew.
    fn file_saved(&mut self, editor: TabId, path: String, cx: &mut Context<Self>) {
        let Some(host) = self.editor_tabs.get(&editor).map(|e| e.host) else {
            return;
        };
        for (t, v) in &self.content.files {
            if self.files_tabs.get(t).is_some_and(|f| f.host == host) {
                v.update(cx, |v, cx| v.file_saved(&path, cx));
            }
        }
    }

    fn reconnect_editor(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let (Some(ft), Some(view)) = (
            self.editor_tabs.get(&tab).copied(),
            self.content.editors.get(&tab).cloned(),
        ) else {
            return;
        };
        // The view asked for this and may be in use: answer it later.
        let answer = view.downgrade();
        self.sign_in_files(
            tab,
            ft,
            move |_, result, cx| {
                cx.defer(move |cx| {
                    let _ = answer.update(cx, |v, cx| match result {
                        Ok(fs) => v.reconnected(fs, cx),
                        Err(why) => v.reconnect_failed(why, cx),
                    });
                });
            },
            cx,
        );
    }

    /// The names of the open files with changes that are not saved.
    pub(super) fn unsaved_files(&self, cx: &gpui::App) -> Vec<String> {
        let mut names: Vec<String> = self
            .content
            .editors
            .values()
            .map(|v| v.read(cx))
            .filter(|v| v.is_unsaved())
            .map(|v| v.name().to_string())
            .collect();
        names.sort_unstable();
        names
    }

    /// An editor with unsaved changes is to close: save them, or not?
    pub(super) fn confirm_close_editor(
        &mut self,
        tab: TabId,
        view: Entity<EditorView>,
        cx: &mut Context<Self>,
    ) {
        let title = format!("Save changes to \u{201c}{}\u{201d}?", view.read(cx).name());
        let this = cx.weak_entity();
        let dialog = cx.new(|cx| {
            ChoiceDialog::new(
                title,
                "Your changes are lost if you close without saving.",
                vec![Choice::new("Save", ButtonKind::Primary, move |cx| {
                    view.update(cx, |v, cx| v.save_and_close(cx));
                })],
                cx,
            )
            .first(Choice::new(
                "Don\u{2019}t save",
                ButtonKind::Secondary,
                move |cx| {
                    let _ = this.update(cx, |s, cx| s.update(cx, |w| w.close_entry(tab)));
                },
            ))
        });
        self.modals.update(cx, |m, cx| m.show(dialog, cx));
    }

    /// Looks up the host's saved sudo password when it is needed.
    pub(super) fn sudo_password_of(&self, ft: FilesTab) -> SudoPassword {
        let data = self.data.downgrade();
        Box::new(move |cx| {
            let data = data.upgrade()?;
            let snap = data.read(cx).snapshot(ft.workspace)?;
            let host = snap.hosts.iter().find(|h| h.id == ft.host)?;
            opnterm_core::inherit::sudo_password_in(host, &snap.folders)
        })
    }
}
