// SPDX-License-Identifier: GPL-3.0-or-later
//! The Scripts tab (#18): a workspace's script library. Import… (or drop
//! files on the tab), New, and for the picked script an editor with syntax
//! colouring, its name, description, kind and "Show for", the parameters
//! it asks for, Save, Revert, Duplicate, Export… (byte-for-byte as
//! imported) and Delete (asks first). Scripts are kept and checked by
//! `opnterm_core::scripts` and saved in the workspace's vault, so they sync
//! with server workspaces.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, ExternalPaths, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::*, px,
};
use opnterm_core::ids::{ScriptId, WorkspaceId};
use opnterm_core::scripts::{
    HOST_SCRIPT_WARNING, Script, ScriptKind, Token, duplicate, editor_text, encode, export_name,
    from_editor, highlight, import, new_script, parameters, size_text, sorted,
};
use opnterm_state::AppData;

use crate::dialogs::ConfirmDialog;
use crate::modal::ModalLayer;
use crate::profiles::Profiles;
use crate::text_field::{Colors, TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, button, caption, disabled, dropdown, error_text, field, segment,
    segments,
};
use opnterm_core::ids::{FolderId, HostId};
use opnterm_core::run_history::last_runs;
use std::collections::HashSet;

/// The script being edited: saved already, or new.
struct Draft {
    /// As saved (`None`: new, not saved yet).
    saved: Option<Script>,
    script: Script,
}

pub struct ScriptsView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    workspace: Option<WorkspaceId>,
    draft: Option<Draft>,
    name: Entity<TextField>,
    description: Entity<TextField>,
    body: Entity<TextField>,
    search: Entity<TextField>,
    note: Option<(String, bool)>,
    /// The hosts ticked under "Run on".
    run_hosts: HashSet<HostId>,
    /// The "Or pick a folder" list is open.
    folder_menu: bool,
    _subs: Vec<gpui::Subscription>,
}

fn colors(kind: ScriptKind, cx: &gpui::App) -> Colors {
    let t = Theme::get(cx);
    let (muted, ok, accent, warn, danger) =
        (t.text_muted, t.success, t.accent, t.warning, t.danger);
    Rc::new(move |text: &str| {
        highlight(kind, text)
            .into_iter()
            .map(|(r, tok)| {
                let c = match tok {
                    Token::Comment => muted,
                    Token::String => ok,
                    Token::Keyword => accent,
                    Token::Variable | Token::Number => warn,
                    Token::Param => danger,
                };
                (r, c)
            })
            .collect()
    })
}

impl ScriptsView {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        workspace: Option<WorkspaceId>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        let name = cx.new(|cx| TextField::new("", cx).placeholder("Name"));
        let description = cx.new(|cx| TextField::new("", cx).placeholder("What it does"));
        let palette = colors(ScriptKind::Bash, cx);
        let body = cx.new(|cx| TextField::new("", cx).code(palette));
        let search = cx.new(|cx| TextField::new("", cx).placeholder("Search scripts"));
        let redraw = |_: &mut Self, _, e: &TextFieldEvent, cx: &mut Context<Self>| {
            if matches!(e, TextFieldEvent::Changed) {
                cx.notify()
            }
        };
        let subs = vec![
            cx.subscribe(&name, redraw),
            cx.subscribe(&description, redraw),
            cx.subscribe(&body, redraw),
            cx.subscribe(&search, redraw),
        ];
        ScriptsView {
            data,
            modals,
            workspace,
            draft: None,
            name,
            description,
            body,
            search,
            note: None,
            run_hosts: HashSet::new(),
            folder_menu: false,
            _subs: subs,
        }
    }

    /// The workspace shown, when it is still there (else the first one).
    fn workspace(&self, cx: &gpui::App) -> Option<WorkspaceId> {
        let data = self.data.read(cx);
        let all = data.workspaces();
        self.workspace
            .filter(|w| all.iter().any(|x| x.id == *w))
            .or_else(|| all.first().map(|w| w.id))
    }

    fn scripts(&self, cx: &gpui::App) -> Vec<Script> {
        match self.workspace(cx) {
            Some(ws) => self.data.read(cx).scripts(ws).to_vec(),
            None => Vec::new(),
        }
    }

    /// The draft with the fields' text in it.
    fn edited(&self, cx: &gpui::App) -> Option<Script> {
        let d = self.draft.as_ref()?;
        let mut s = d.script.clone();
        s.name = self.name.read(cx).text().trim().to_string();
        s.description = self.description.read(cx).text().trim().to_string();
        let original = d.saved.as_ref().map_or(d.script.body.as_str(), |o| &o.body);
        s.body = from_editor(original, self.body.read(cx).text());
        Some(s)
    }

    fn dirty(&self, cx: &gpui::App) -> bool {
        match (self.draft.as_ref(), self.edited(cx)) {
            (Some(d), Some(e)) => d.saved.as_ref() != Some(&e),
            _ => false,
        }
    }

    fn load(&mut self, saved: Option<Script>, script: Script, cx: &mut Context<Self>) {
        let palette = colors(script.kind, cx);
        self.name.update(cx, |f, cx| f.set_text(&script.name, cx));
        self.description
            .update(cx, |f, cx| f.set_text(&script.description, cx));
        let text = editor_text(&script.body);
        self.body.update(cx, |f, cx| {
            f.set_text(&text, cx);
            f.set_colors(palette, cx);
        });
        self.draft = Some(Draft { saved, script });
        cx.notify();
    }

    /// Runs `go` now, or after asking to drop unsaved changes.
    fn leave_then(
        &mut self,
        cx: &mut Context<Self>,
        go: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        if !self.dirty(cx) {
            return go(self, cx);
        }
        let name = self
            .draft
            .as_ref()
            .map(|d| d.script.name.clone())
            .unwrap_or_default();
        let this = cx.weak_entity();
        let go = Rc::new(go);
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Drop your changes to {name}?"),
                "They were not saved.",
                "Drop changes",
                move |cx| {
                    let go = go.clone();
                    this.update(cx, |v, cx| go(v, cx))
                        .map_err(|_| "The tab is closed.".to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn pick(&mut self, id: ScriptId, cx: &mut Context<Self>) {
        if self.draft.as_ref().is_some_and(|d| d.script.id == id) {
            return;
        }
        self.leave_then(cx, move |v, cx| {
            if let Some(s) = v.scripts(cx).into_iter().find(|s| s.id == id) {
                v.note = None;
                v.load(Some(s.clone()), s, cx);
            }
        });
    }

    fn new_script(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace(cx) else { return };
        self.leave_then(cx, move |v, cx| {
            v.note = None;
            v.load(None, new_script(ws, "New script", ScriptKind::Bash), cx);
        });
    }

    fn set_workspace(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        self.leave_then(cx, move |v, cx| {
            v.workspace = Some(ws);
            v.draft = None;
            v.note = None;
            v.run_hosts.clear();
            cx.notify();
        });
    }

    fn set_kind(&mut self, kind: ScriptKind, cx: &mut Context<Self>) {
        let palette = colors(kind, cx);
        if let Some(d) = self.draft.as_mut() {
            d.script.kind = kind;
        }
        self.body.update(cx, |f, cx| f.set_colors(palette, cx));
        cx.notify();
    }

    fn set_profile(&mut self, profile: Option<String>, cx: &mut Context<Self>) {
        if let Some(d) = self.draft.as_mut() {
            d.script.profile = profile;
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.edited(cx) else { return };
        let r = self.data.update(cx, |d, _| d.save_script(&s));
        match r {
            Ok(()) => {
                self.note = Some((format!("Saved {}.", s.name), false));
                self.load(Some(s.clone()), s, cx);
            }
            Err(e) => self.note = Some((e.to_string(), true)),
        }
        cx.notify();
    }

    fn revert(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_ref() else { return };
        let back = d.saved.clone().unwrap_or_else(|| d.script.clone());
        let saved = d.saved.clone();
        self.note = None;
        self.load(saved, back, cx);
    }

    fn duplicate(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.edited(cx) else { return };
        self.leave_then(cx, move |v, cx| {
            let copy = duplicate(&s);
            let r = v.data.update(cx, |d, _| d.save_script(&copy));
            match r {
                Ok(()) => {
                    v.note = Some((format!("Made {}.", copy.name), false));
                    v.load(Some(copy.clone()), copy, cx);
                }
                Err(e) => v.note = Some((e.to_string(), true)),
            }
        });
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_ref() else { return };
        let Some(saved) = d.saved.clone() else {
            // Never saved: nothing to delete.
            self.draft = None;
            cx.notify();
            return;
        };
        let this = cx.weak_entity();
        let data = self.data.clone();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Delete {}?", saved.name),
                "The script is deleted from this workspace (and the other devices it syncs to).",
                "Delete",
                move |cx| {
                    data.update(cx, |d, _| d.delete_script(saved.workspace, saved.id))
                        .map_err(|e| e.to_string())?;
                    let name = saved.name.clone();
                    let _ = this.update(cx, |v, cx| {
                        v.draft = None;
                        v.note = Some((format!("Deleted {name}."), false));
                        cx.notify();
                    });
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// "Run on…" (#19): the run dialog with this script picked.
    fn run_on(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_ref() else { return };
        let Some(saved) = d.saved.as_ref() else {
            return;
        };
        let (ws, id, data) = (saved.workspace, saved.id, self.data.clone());
        let view =
            cx.new(|cx| crate::run_dialog::RunDialog::new(data, ws, Some(id), Vec::new(), cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// "Run on N hosts": the run dialog with the ticked hosts checked (it
    /// still asks for parameters, sudo and how many at once).
    fn run_on_ticked(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.draft.as_ref().and_then(|d| d.saved.clone()) else {
            return;
        };
        let hosts: Vec<HostId> = self
            .runnable_hosts(&saved, cx)
            .into_iter()
            .map(|h| h.0)
            .collect();
        let hosts: Vec<HostId> = hosts
            .into_iter()
            .filter(|h| self.run_hosts.contains(h))
            .collect();
        let (ws, id, data) = (saved.workspace, saved.id, self.data.clone());
        let view = cx.new(|cx| crate::run_dialog::RunDialog::new(data, ws, Some(id), hosts, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// The hosts `script` can run on, by name: (id, name, folder).
    fn runnable_hosts(
        &self,
        script: &Script,
        cx: &gpui::App,
    ) -> Vec<(HostId, String, Option<FolderId>)> {
        let Some(snap) = self.data.read(cx).snapshot(script.workspace) else {
            return Vec::new();
        };
        let mut out: Vec<(HostId, String, Option<FolderId>)> = snap
            .hosts
            .iter()
            .filter(|h| crate::run_dialog::runs_on(script.kind, h))
            .map(|h| (h.id, h.name.clone(), h.folder))
            .collect();
        out.sort_by_key(|(_, n, _)| n.to_lowercase());
        out
    }

    /// Ticks every host of folder `folder` (and the folders in it) that
    /// the script runs on.
    fn pick_folder(&mut self, script: &Script, folder: FolderId, cx: &mut Context<Self>) {
        let Some(snap) = self.data.read(cx).snapshot(script.workspace) else {
            return;
        };
        let mut inside: HashSet<FolderId> = HashSet::from([folder]);
        loop {
            let before = inside.len();
            for f in &snap.folders {
                if f.parent.is_some_and(|p| inside.contains(&p)) {
                    inside.insert(f.id);
                }
            }
            if inside.len() == before {
                break;
            }
        }
        let ids: Vec<HostId> = self
            .runnable_hosts(script, cx)
            .into_iter()
            .filter(|(_, _, f)| f.is_some_and(|f| inside.contains(&f)))
            .map(|(h, _, _)| h)
            .collect();
        self.run_hosts = ids.into_iter().collect();
        self.folder_menu = false;
        cx.notify();
    }

    /// The "Run on" block under the editor: the hosts to tick, "Or pick a
    /// folder:", "Run on N hosts", and each host's "Last run".
    fn run_panel(&self, saved: &Script, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        const SHOWN: usize = 24;
        let hosts = self.runnable_hosts(saved, cx);
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(4.0));
        for (i, (id, name, _)) in hosts.iter().take(SHOWN).enumerate() {
            let on = self.run_hosts.contains(id);
            let id = *id;
            chips = chips.child(
                div()
                    .id(("script-run-host", i))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(if on { theme.accent } else { theme.border })
                    .when(on, |d| d.bg(theme.accent_soft))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .child(name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.run_hosts.remove(&id) {
                            this.run_hosts.insert(id);
                        }
                        cx.notify();
                    })),
            );
        }
        if hosts.len() > SHOWN {
            chips = chips.child(caption(
                format!("and {} more: use Run on\u{2026}", hosts.len() - SHOWN),
                theme,
            ));
        }
        if hosts.is_empty() {
            chips = chips.child(caption("No saved host runs this kind of script.", theme));
        }

        // Folders, with how many of the script's hosts each holds.
        let folders: Vec<(FolderId, String)> = self
            .data
            .read(cx)
            .snapshot(saved.workspace)
            .map(opnterm_state::folder_choices)
            .unwrap_or_default();
        let this = cx.entity().downgrade();
        let script_c = saved.clone();
        let items: Vec<DropdownItem> = folders
            .into_iter()
            .map(|(f, path)| {
                let (t, s) = (this.clone(), script_c.clone());
                DropdownItem::new(path, false, move |_, _, cx| {
                    let _ = t.update(cx, |v, cx| v.pick_folder(&s, f, cx));
                })
            })
            .collect();
        let (t, d) = (this.clone(), this.clone());
        let picker = div().w(px(220.0)).child(dropdown(
            "script-run-folder",
            "Folder",
            self.folder_menu,
            !items.is_empty(),
            items,
            move |_, _, cx| {
                let _ = t.update(cx, |v, cx| {
                    v.folder_menu = !v.folder_menu;
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = d.update(cx, |v, cx| {
                    if v.folder_menu {
                        v.folder_menu = false;
                        cx.notify();
                    }
                });
            },
            theme,
        ));
        let n = hosts
            .iter()
            .filter(|(h, _, _)| self.run_hosts.contains(h))
            .count();
        let go = button(
            "script-run-ticked",
            match n {
                1 => "Run on 1 host".to_string(),
                n => format!("Run on {n} hosts"),
            },
            ButtonKind::Primary,
            theme,
        )
        .h(px(28.0));
        let go = if n > 0 {
            go.on_click(cx.listener(|this, _, _, cx| this.run_on_ticked(cx)))
        } else {
            disabled(go)
        };

        // The newest run on each host.
        let mut runs: Vec<opnterm_core::run_history::RunEntry> = cx
            .try_global::<crate::runs::ScriptRuns>()
            .map(|r| r.runs().to_vec())
            .unwrap_or_default();
        runs.extend(crate::run_books::all_runs(&self.data, cx));
        let last = last_runs(&runs, saved.id);
        let mut lasts = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_x(px(14.0))
            .gap_y(px(2.0));
        for l in last.iter().take(12) {
            lasts = lasts.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .text_size(px(12.0))
                    .child(l.name.clone())
                    .child(div().text_color(theme.text_muted).child("\u{b7}"))
                    .child(
                        div()
                            .text_color(if l.ok {
                                theme.success
                            } else if l.live {
                                theme.text_muted
                            } else {
                                theme.danger
                            })
                            .child(l.text.clone()),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(6.0))
            .child(field("Run on", chips, theme))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(caption("Or pick a folder:", theme))
                    .child(picker)
                    .child(div().flex_1())
                    .child(go),
            )
            .when(!last.is_empty(), |d| {
                d.child(field("Last run", lasts, theme))
            })
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.edited(cx) else { return };
        let bytes = encode(&s);
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some(&export_name(&s)));
        cx.spawn(async move |this, cx| {
            let note = match rx.await {
                Ok(Ok(Some(path))) => Some(match std::fs::write(&path, &bytes) {
                    Ok(()) => (format!("Exported to {}.", path.display()), false),
                    Err(e) => (format!("Could not write {}: {e}", path.display()), true),
                }),
                Ok(Err(e)) => Some((format!("No save panel is available: {e}"), true)),
                _ => None,
            };
            let _ = this.update(cx, |v, cx| {
                if note.is_some() {
                    v.note = note;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn choose_files(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |v, cx| match chosen {
                Ok(Ok(Some(paths))) => v.import_paths(&paths, cx),
                Ok(Err(e)) => {
                    v.note = Some((format!("No file picker is available: {e}"), true));
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
    }

    /// Imports files into the workspace; shows the last one imported.
    fn import_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let Some(ws) = self.workspace(cx) else { return };
        let mut done: Vec<Script> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        for p in paths {
            let file = p
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            let r = read_capped(p)
                .and_then(|b| import(ws, &file, &b).map_err(|e| e.to_string()))
                .and_then(|s| {
                    self.data
                        .update(cx, |d, _| d.save_script(&s))
                        .map(|()| s)
                        .map_err(|e| e.to_string())
                });
            match r {
                Ok(s) => done.push(s),
                Err(e) => failed.push(format!("{file}: {e}")),
            }
        }
        let mut lines = Vec::new();
        if !done.is_empty() {
            let names: Vec<&str> = done.iter().map(|s| s.name.as_str()).collect();
            lines.push(format!("Imported {}.", names.join(", ")));
        }
        lines.extend(failed.iter().cloned());
        self.note = Some((lines.join(" "), !failed.is_empty()));
        if let Some(s) = done.pop()
            && !self.dirty(cx)
        {
            self.load(Some(s.clone()), s, cx);
        }
        cx.notify();
    }

    fn dropped(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let list: Vec<PathBuf> = paths.paths().to_vec();
        self.import_paths(&list, cx);
    }

    // ----- rendering -----

    fn list(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let q = self.search.read(cx).text().to_lowercase();
        let all = self.scripts(cx);
        let shown: Vec<&Script> = sorted(&all)
            .into_iter()
            .filter(|s| {
                q.is_empty()
                    || s.name.to_lowercase().contains(&q)
                    || s.description.to_lowercase().contains(&q)
            })
            .collect();
        let picked = self.draft.as_ref().map(|d| d.script.id);
        let mut list = div()
            .id("scripts-list")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .px(px(8.0))
            .overflow_y_scroll();
        if shown.is_empty() {
            list = list.child(div().p(px(6.0)).child(caption(
                if all.is_empty() {
                    "No scripts yet. Import your .sh, .ps1, .py or .rhai files, or make a new one."
                } else {
                    "No script matches."
                },
                theme,
            )));
        }
        for (i, s) in shown.into_iter().enumerate() {
            let on = picked == Some(s.id);
            let id = s.id;
            let line = if s.description.is_empty() {
                s.kind.label().to_string()
            } else {
                format!("{} \u{b7} {}", s.kind.label(), s.description)
            };
            list = list.child(
                div()
                    .id(("script-row", i))
                    .flex()
                    .flex_col()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme.accent_soft))
                    .when(!on, |d| d.hover(|h| h.bg(theme.bg_input)))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(s.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(line),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(id, cx))),
            );
        }
        list
    }

    fn editor(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(d) = self.draft.as_ref() else {
            return div()
                .flex_1()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(self.note_line(theme))
                .child(caption(
                    "Pick a script, or drop script files here to import them.",
                    theme,
                ))
                .into_any_element();
        };
        let edited = self.edited(cx).unwrap_or_else(|| d.script.clone());
        let dirty = self.dirty(cx);
        let mut kinds = segments(theme);
        for (i, k) in ScriptKind::ALL.into_iter().enumerate() {
            kinds = kinds.child(
                segment(
                    ("script-kind", i),
                    k.label(),
                    d.script.kind == k,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_kind(k, cx))),
            );
        }
        let lib = Profiles::lib(cx);
        let choices: Vec<(Option<String>, String)> =
            std::iter::once((None, "Any device".to_string()))
                .chain(
                    lib.all()
                        .into_iter()
                        .map(|p| (Some(p.id.clone()), p.name.clone())),
                )
                .collect();
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(4.0));
        for (i, (id, label)) in choices.into_iter().enumerate() {
            let on = id == d.script.profile;
            chips = chips.child(
                div()
                    .id(("script-profile", i))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(if on { theme.accent } else { theme.border })
                    .when(on, |d| d.bg(theme.accent_soft))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_profile(id.clone(), cx))),
            );
        }
        let params = parameters(&edited);
        let asks = params
            .iter()
            .map(|p| {
                if p.description.is_empty() {
                    p.name.clone()
                } else {
                    format!("{} = {}", p.name, p.description)
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let shows = match d.script.profile.as_ref() {
            Some(id) => format!(
                "Shows for {} devices",
                lib.all()
                    .into_iter()
                    .find(|p| &p.id == id)
                    .map_or(id.clone(), |p| p.name.clone())
            ),
            None => "Shows for any device".to_string(),
        };
        let prompts_line = if asks.is_empty() {
            shows
        } else {
            format!("Asks for {asks} \u{b7} {shows}")
        };
        let run = button("script-run", "Run on\u{2026}", ButtonKind::Primary, theme).h(px(28.0));
        let save = button("script-save", "Save", ButtonKind::Primary, theme).h(px(28.0));
        let revert = button("script-revert", "Revert", ButtonKind::Secondary, theme).h(px(28.0));
        let saved = d.saved.is_some();
        let dup = button(
            "script-duplicate",
            "Duplicate",
            ButtonKind::Secondary,
            theme,
        )
        .h(px(28.0));
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(14.0))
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
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(SharedString::from(format!(
                                "{}{}",
                                if edited.name.is_empty() {
                                    "Untitled"
                                } else {
                                    &edited.name
                                },
                                if dirty { " \u{2022}" } else { "" }
                            ))),
                    )
                    .child(if saved && !dirty {
                        run.on_click(cx.listener(|this, _, _, cx| this.run_on(cx)))
                    } else {
                        disabled(run)
                    })
                    .child(if dirty {
                        save.on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                    } else {
                        disabled(save)
                    })
                    .child(if dirty {
                        revert.on_click(cx.listener(|this, _, _, cx| this.revert(cx)))
                    } else {
                        disabled(revert)
                    })
                    .child(if saved {
                        dup.on_click(cx.listener(|this, _, _, cx| this.duplicate(cx)))
                    } else {
                        disabled(dup)
                    })
                    .child(
                        button(
                            "script-export",
                            "Export\u{2026}",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .h(px(28.0))
                        .on_click(cx.listener(|this, _, _, cx| this.export(cx))),
                    )
                    .child(
                        button("script-delete", "Delete", ButtonKind::Danger, theme)
                            .h(px(28.0))
                            .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                    ),
            )
            .children(self.note_line(theme))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .child(field("Name", self.name.clone(), theme)),
                    )
                    .child(div().flex_1().child(field(
                        "Description",
                        self.description.clone(),
                        theme,
                    ))),
            )
            .child(field("Kind", kinds, theme))
            .child(field("Show for", chips, theme))
            .child(caption(prompts_line, theme))
            .child(caption(
                format!(
                    "{} \u{b7} {}{}",
                    export_name(&edited),
                    size_text(&edited),
                    if edited.kind.on_host() {
                        format!(" \u{b7} {HOST_SCRIPT_WARNING}")
                    } else {
                        String::new()
                    }
                ),
                theme,
            ))
            .child(
                div()
                    .id("script-body")
                    .flex_1()
                    .min_h(px(160.0))
                    .p(px(8.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_input)
                    .overflow_y_scroll()
                    .child(self.body.clone()),
            )
            .children(
                d.saved
                    .as_ref()
                    .map(|saved| self.run_panel(saved, theme, cx)),
            )
            .into_any_element()
    }

    fn note_line(&self, theme: &Theme) -> Option<gpui::Div> {
        self.note.clone().map(|(t, err)| {
            if err {
                error_text(t, theme)
            } else {
                caption(t, theme)
            }
        })
    }
}

/// A file's bytes, refusing one much larger than a script may be before
/// reading it all.
fn read_capped(p: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(p).map_err(|e| e.to_string())?;
    if meta.len() > (opnterm_core::scripts::MAX_SCRIPT_BYTES as u64) * 4 {
        return Err(opnterm_core::scripts::ScriptError::TooLarge {
            bytes: meta.len() as usize,
        }
        .to_string());
    }
    std::fs::read(p).map_err(|e| e.to_string())
}

impl Render for ScriptsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let current = self.workspace(cx);
        let workspaces: Vec<(WorkspaceId, String)> = self
            .data
            .read(cx)
            .workspaces()
            .iter()
            .map(|w| (w.id, w.name.clone()))
            .collect();
        let mut left = div()
            .w(px(300.0))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.0))
            .pt(px(12.0))
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.bg_sidebar)
            .child(
                div()
                    .px(px(14.0))
                    .child(crate::chrome::section_header("Scripts", &theme)),
            );
        if workspaces.len() > 1 {
            let mut ws = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(4.0))
                .px(px(12.0));
            for (i, (id, name)) in workspaces.into_iter().enumerate() {
                let on = Some(id) == current;
                ws = ws.child(
                    div()
                        .id(("script-ws", i))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(if on { theme.accent } else { theme.border })
                        .when(on, |d| d.bg(theme.accent_soft))
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .child(name)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_workspace(id, cx))),
                );
            }
            left = left.child(ws);
        }
        left = left
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .px(px(12.0))
                    .child(
                        button(
                            "scripts-import",
                            "Import\u{2026}",
                            ButtonKind::Primary,
                            &theme,
                        )
                        .h(px(28.0))
                        .on_click(cx.listener(|this, _, _, cx| this.choose_files(cx))),
                    )
                    .child(
                        button("scripts-new", "+ New", ButtonKind::Secondary, &theme)
                            .h(px(28.0))
                            .on_click(cx.listener(|this, _, _, cx| this.new_script(cx))),
                    ),
            )
            .child(div().px(px(12.0)).child(self.search.clone()))
            .child(self.list(&theme, cx).flex_1().min_h_0());
        let right = if current.is_none() {
            div()
                .flex_1()
                .p(px(16.0))
                .child(caption("Unlock a workspace to see its scripts.", &theme))
                .into_any_element()
        } else {
            self.editor(&theme, cx)
        };
        div()
            .id("scripts-tab")
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.dropped(paths, cx)))
            .child(left)
            .child(right)
    }
}
