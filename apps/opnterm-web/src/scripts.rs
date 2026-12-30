// SPDX-License-Identifier: GPL-3.0-or-later
//! The Scripts page (#18): the shown workspace's script library. Import
//! (a file picker, or files dropped on the page), New, and for the picked
//! script an editor with syntax colouring, its name, description, kind and
//! "Show for", the parameters it asks for, Save, Revert, Duplicate, Export
//! (the file's own bytes) and Delete. Scripts are checked by
//! `opnterm_core::scripts` and saved like the other vault records, so the
//! apps get them at their next sync.

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::ScriptId;
use opnterm_web_core::core::scripts::{
    self, HOST_SCRIPT_WARNING, MAX_SCRIPT_BYTES, Script, ScriptKind, editor_text, from_editor,
};
use opnterm_web_core::edit::Change;
use opnterm_web_core::transfer::save_bytes;
use wasm_bindgen::JsCast;

use crate::app::{Ctx, Pane};
use crate::modal::{Ask, ask_then};
use opnterm_web_core::look;

/// The library's three tabs: Scripts, Snippets and Run history. Scripts
/// and Run history are pages; Snippets is the panel beside the terminals.
#[component]
pub(crate) fn LibraryTabs() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let on = move |p: Pane| ctx.pane.get() == p;
    view! {
        <div class="seg-bar library-tabs" role="tablist" aria-label="Library">
            <button type="button" class="seg" id="lib-scripts" role="tab" class:on=move || on(Pane::Scripts)
                on:click=move |_| crate::frame::show_page(ctx, Pane::Scripts)>
                "Scripts"
            </button>
            <button type="button" class="seg" id="lib-snippets" role="tab"
                on:click=move |_| {
                    ctx.terms.commands.tab.set(Default::default());
                    ctx.terms.show_commands(true);
                    if let Some(id) = ctx.terms.active.get_untracked() {
                        ctx.terms.show(Some(id));
                    }
                }>
                "Snippets"
            </button>
            <button type="button" class="seg" id="lib-runs" role="tab" class:on=move || on(Pane::Runs)
                on:click=move |_| crate::frame::show_page(ctx, Pane::Runs)>
                "Run history"
            </button>
        </div>
    }
}

/// Shows the Scripts page.
pub(crate) fn open(ctx: Ctx) {
    crate::frame::show_page(ctx, Pane::Scripts);
}

/// The text as coloured spans, over the editor (a trailing newline keeps
/// the last empty line's height).
fn coloured(kind: ScriptKind, text: &str) -> impl IntoView + use<> {
    let mut parts: Vec<AnyView> = Vec::new();
    let mut at = 0;
    for (r, tok) in scripts::highlight(kind, text) {
        if r.start > at {
            parts.push(text[at..r.start].to_string().into_any());
        }
        let class = format!("tok-{}", tok.class());
        parts.push(view! { <span class=class>{text[r.clone()].to_string()}</span> }.into_any());
        at = r.end;
    }
    parts.push(format!("{}\n", &text[at..]).into_any());
    parts
}

/// The draft being edited: the script as saved (`None`: new) and the
/// fields.
#[derive(Clone)]
struct Draft {
    saved: Option<Script>,
    base: Script,
}

#[component]
pub(crate) fn ScriptsPage() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let draft = RwSignal::new(None::<Draft>);
    let name = RwSignal::new(String::new());
    let description = RwSignal::new(String::new());
    let body = RwSignal::new(String::new());
    let kind = RwSignal::new(ScriptKind::Bash);
    let show_for = RwSignal::new(String::new());
    let search = RwSignal::new(String::new());
    let note = RwSignal::new(None::<(String, bool)>);
    let dragging = RwSignal::new(false);

    let list = move || {
        ctx.with_ws_tracked(|w| w.scripts.clone())
            .unwrap_or_default()
    };
    let load = move |saved: Option<Script>, s: Script| {
        name.set(s.name.clone());
        description.set(s.description.clone());
        body.set(editor_text(&s.body));
        kind.set(s.kind);
        show_for.set(s.profile.clone().unwrap_or_default());
        draft.set(Some(Draft { saved, base: s }));
    };
    let edited = move || -> Option<Script> {
        let d = draft.get()?;
        let mut s = d.base.clone();
        s.name = name.get().trim().to_string();
        s.description = description.get().trim().to_string();
        let original = d.saved.as_ref().map_or(d.base.body.as_str(), |o| &o.body);
        s.body = from_editor(original, &body.get());
        s.kind = kind.get();
        s.profile = Some(show_for.get()).filter(|p| !p.is_empty());
        Some(s)
    };
    let dirty = Memo::new(move |_| match (draft.get(), edited()) {
        (Some(d), Some(e)) => d.saved.as_ref() != Some(&e),
        _ => false,
    });
    // Runs `go`, after asking when there are unsaved changes.
    let leave_then = move |go: Box<dyn FnOnce()>| {
        if !dirty.get_untracked() {
            return go();
        }
        let n = name.get_untracked();
        ask_then(
            Ask::new(
                &format!("Drop your changes to {n}?"),
                "They were not saved.",
                "Drop changes",
                true,
            ),
            go,
        );
    };
    let pick = move |id: ScriptId| {
        if draft.with_untracked(|d| d.as_ref().is_some_and(|d| d.base.id == id)) {
            return;
        }
        leave_then(Box::new(move || {
            if let Some(s) = list().into_iter().find(|s| s.id == id) {
                note.set(None);
                load(Some(s.clone()), s);
            }
        }));
    };
    let new = move |_| {
        let Some(ws) = ctx.workspace_id() else { return };
        leave_then(Box::new(move || {
            note.set(None);
            load(
                None,
                scripts::new_script(ws, "New script", ScriptKind::Bash),
            );
        }));
    };
    let save_one = move |s: Script, then: Box<dyn FnOnce(Result<(), String>)>| {
        if let Err(e) = scripts::check(&s) {
            return then(Err(e.to_string()));
        }
        ctx.change(Change::Script(Box::new(s)), then);
    };
    let save = move |_| {
        let Some(s) = edited() else { return };
        let keep = s.clone();
        save_one(
            s,
            Box::new(move |r| match r {
                Ok(()) => {
                    let _ = note.try_set(Some((format!("Saved {}.", keep.name), false)));
                    load(Some(keep.clone()), keep);
                }
                Err(e) => {
                    let _ = note.try_set(Some((format!("Not saved: {e}"), true)));
                }
            }),
        );
    };
    let revert = move |_| {
        let Some(d) = draft.get_untracked() else {
            return;
        };
        note.set(None);
        let back = d.saved.clone().unwrap_or_else(|| d.base.clone());
        load(d.saved, back);
    };
    let duplicate = move |_| {
        let Some(s) = edited() else { return };
        leave_then(Box::new(move || {
            let copy = scripts::duplicate(&s);
            let keep = copy.clone();
            save_one(
                copy,
                Box::new(move |r| match r {
                    Ok(()) => {
                        let _ = note.try_set(Some((format!("Made {}.", keep.name), false)));
                        load(Some(keep.clone()), keep);
                    }
                    Err(e) => {
                        let _ = note.try_set(Some((format!("Not copied: {e}"), true)));
                    }
                }),
            );
        }));
    };
    let export = move |_| {
        let Some(s) = edited() else { return };
        match save_bytes(&scripts::export_name(&s), &scripts::encode(&s)) {
            Ok(()) => note.set(None),
            Err(e) => note.set(Some((e, true))),
        }
    };
    let delete = move |_| {
        let Some(d) = draft.get_untracked() else {
            return;
        };
        let Some(saved) = d.saved else {
            draft.set(None);
            return;
        };
        ask_then(
            Ask::new(
                &format!("Delete {}?", saved.name),
                "The script is deleted from this workspace, here and on the devices it syncs to.",
                "Delete",
                true,
            ),
            move || {
                let n = saved.name.clone();
                ctx.change(
                    Change::Delete(saved.workspace, saved.id.0),
                    move |r| match r {
                        Ok(()) => {
                            let _ = draft.try_set(None);
                            let _ = note.try_set(Some((format!("Deleted {n}."), false)));
                        }
                        Err(e) => {
                            let _ = note.try_set(Some((format!("Not deleted: {e}"), true)));
                        }
                    },
                );
            },
        );
    };
    // Reads and saves the files one after the other; shows the last one.
    let import_files = move |files: Vec<web_sys::File>| {
        let Some(ws) = ctx.workspace_id() else { return };
        leptos::task::spawn_local(async move {
            let mut made: Vec<Script> = Vec::new();
            let mut failed: Vec<String> = Vec::new();
            for f in files {
                let file = f.name();
                let r = match browser::read_file(&f, (MAX_SCRIPT_BYTES * 4) as f64).await {
                    Ok(b) => scripts::import(ws, &file, &b).map_err(|e| e.to_string()),
                    Err(e) => Err(e),
                };
                let s = match r {
                    Ok(s) => s,
                    Err(e) => {
                        failed.push(format!("{file}: {e}"));
                        continue;
                    }
                };
                let (tx, rx) = futures::channel::oneshot::channel();
                ctx.change(Change::Script(Box::new(s.clone())), move |r| {
                    let _ = tx.send(r);
                });
                match rx.await {
                    Ok(Ok(())) => made.push(s),
                    Ok(Err(e)) => failed.push(format!("{file}: {e}")),
                    Err(_) => failed.push(format!("{file}: not saved")),
                }
            }
            let mut lines = Vec::new();
            if !made.is_empty() {
                let names: Vec<&str> = made.iter().map(|s| s.name.as_str()).collect();
                lines.push(format!("Imported {}.", names.join(", ")));
            }
            lines.extend(failed.iter().cloned());
            let _ = note.try_set(Some((lines.join(" "), !failed.is_empty())));
            if let Some(s) = made.pop()
                && !dirty.get_untracked()
            {
                load(Some(s.clone()), s);
            }
        });
    };
    let pick_files = move |ev: leptos::ev::Event| {
        let Some(input) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        let files = file_list(input.files());
        input.set_value("");
        import_files(files);
    };
    let drop = move |ev: leptos::ev::DragEvent| {
        ev.prevent_default();
        dragging.set(false);
        let files = file_list(ev.data_transfer().and_then(|d| d.files()));
        if !files.is_empty() {
            import_files(files);
        }
    };

    let rows = move || {
        let q = search.get().to_lowercase();
        let picked = draft.with(|d| d.as_ref().map(|d| d.base.id));
        let all = list();
        if all.is_empty() {
            return view! {
                <p class="caption">
                    "No scripts yet. Import your .sh, .ps1, .py or .rhai files, or make a new one."
                </p>
            }
            .into_any();
        }
        all.into_iter()
            .filter(|s| {
                q.is_empty()
                    || s.name.to_lowercase().contains(&q)
                    || s.description.to_lowercase().contains(&q)
            })
            .map(|s| {
                let id = s.id;
                let line = if s.description.is_empty() {
                    s.kind.label().to_string()
                } else {
                    format!("{} \u{b7} {}", s.kind.label(), s.description)
                };
                view! {
                    <li>
                        <button
                            type="button"
                            class="script-row"
                            class:current=picked == Some(id)
                            on:click=move |_| pick(id)
                        >
                            <span class="script-name">{s.name.clone()}</span>
                            <span class="caption">{line}</span>
                        </button>
                    </li>
                }
            })
            .collect_view()
            .into_any()
    };
    let profiles = move || {
        let mut v = vec![(String::new(), "Any device".to_string())];
        v.extend(look::profile_choices());
        let cur = show_for.get();
        if !cur.is_empty() && !v.iter().any(|(id, _)| *id == cur) {
            v.push((cur.clone(), format!("{cur} (made in the apps)")));
        }
        v
    };
    let params = move || {
        let Some(s) = edited() else {
            return String::new();
        };
        let p = scripts::parameters(&s);
        if p.is_empty() {
            return "None.".into();
        }
        p.iter()
            .map(|p| {
                if p.description.is_empty() {
                    format!("{{{}}}", p.name)
                } else {
                    format!("{{{}}} ({})", p.name, p.description)
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let facts = move || {
        let Some(s) = edited() else {
            return String::new();
        };
        let mut t = format!(
            "{} \u{b7} {}",
            scripts::export_name(&s),
            scripts::size_text(&s)
        );
        if s.kind.on_host() {
            t.push_str(" \u{b7} ");
            t.push_str(HOST_SCRIPT_WARNING);
        }
        t
    };
    let title = move || {
        let n = name.get();
        let n = if n.trim().is_empty() {
            "Untitled".to_string()
        } else {
            n
        };
        if dirty.get() {
            format!("{n} \u{2022}")
        } else {
            n
        }
    };
    let editor = move || {
        let saved = draft.with(|d| d.as_ref().is_some_and(|d| d.saved.is_some()));
        view! {
            <div class="script-head">
                <h2 id="script-title">{title}</h2>
                <button type="button" id="script-save" prop:disabled=move || !dirty.get() on:click=save>
                    "Save"
                </button>
                <button
                    type="button"
                    class="secondary"
                    prop:disabled=move || !dirty.get()
                    on:click=revert
                >
                    "Revert"
                </button>
                <button
                    type="button"
                    id="script-run"
                    prop:disabled=move || !saved || dirty.get()
                    on:click=move |_| {
                        if let Some(d) = draft.get_untracked() {
                            crate::runs::open(ctx, Some(d.base.id));
                        }
                    }
                >
                    "Run on\u{2026}"
                </button>
                <button type="button" class="secondary" prop:disabled=!saved on:click=duplicate>
                    "Duplicate"
                </button>
                <button type="button" class="secondary" id="script-export" on:click=export>
                    "Export"
                </button>
                <button type="button" class="danger" id="script-delete" on:click=delete>
                    "Delete"
                </button>
            </div>
            <div class="script-fields">
                <label>
                    "Name"
                    <input
                        type="text"
                        id="script-name"
                        autocomplete="off"
                        prop:value=move || name.get()
                        on:input=move |ev| name.set(event_target_value(&ev))
                    />
                </label>
                <label>
                    "Description"
                    <input
                        type="text"
                        id="script-description"
                        autocomplete="off"
                        placeholder="What it does"
                        prop:value=move || description.get()
                        on:input=move |ev| description.set(event_target_value(&ev))
                    />
                </label>
                <label>
                    "Kind"
                    <select
                        id="script-kind"
                        on:change=move |ev| {
                            let v = event_target_value(&ev);
                            if let Some(k) = ScriptKind::ALL.into_iter().find(|k| k.label() == v) {
                                kind.set(k);
                            }
                        }
                    >
                        {ScriptKind::ALL
                            .into_iter()
                            .map(|k| {
                                view! {
                                    <option value=k.label() selected=move || kind.get() == k>
                                        {k.label()}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                </label>
                <label>
                    "Show for"
                    <select
                        id="script-show-for"
                        prop:value=move || show_for.get()
                        on:change=move |ev| show_for.set(event_target_value(&ev))
                    >
                        {move || {
                            let cur = show_for.get();
                            profiles()
                                .into_iter()
                                .map(|(v, t)| {
                                    let sel = v == cur;
                                    view! { <option value=v selected=sel>{t}</option> }
                                })
                                .collect_view()
                        }}
                    </select>
                </label>
            </div>
            <p class="caption" id="script-params">"Parameters: " {params}</p>
            <p class="caption" id="script-facts">{facts}</p>
            <div class="code-edit">
                <pre class="code-colours" aria-hidden="true">
                    {move || coloured(kind.get(), &body.get())}
                </pre>
                <textarea
                    id="script-body"
                    class="mono"
                    spellcheck="false"
                    autocomplete="off"
                    aria-label="Script"
                    prop:value=move || body.get()
                    on:input=move |ev| body.set(event_target_value(&ev))
                    on:keydown=move |ev: leptos::ev::KeyboardEvent| {
                        // Tab types a tab (Esc then Tab leaves the editor).
                        if ev.key() == "Tab" && !ev.shift_key() && !ev.ctrl_key() && !ev.alt_key()
                            && !ev.meta_key()
                        {
                            ev.prevent_default();
                            insert_tab(&ev, body);
                        }
                    }
                ></textarea>
            </div>
        }
    };
    view! {
        <div
            class="page-body scripts-page"
            class:dragging=move || dragging.get()
            on:dragover=move |ev: leptos::ev::DragEvent| {
                ev.prevent_default();
                dragging.set(true);
            }
            on:dragleave=move |_| dragging.set(false)
            on:drop=drop
        >
            <aside class="scripts-side">
                <LibraryTabs />
                <h1>"Scripts"</h1>
                <div class="actions">
                    <label class="button file-button">
                        "Import\u{2026}"
                        <input
                            type="file"
                            id="script-import"
                            multiple
                            accept=".sh,.bash,.ps1,.psm1,.py,.rhai,text/*"
                            on:change=pick_files
                        />
                    </label>
                    <button type="button" class="secondary" id="script-new" on:click=new>
                        "New"
                    </button>
                </div>
                <input
                    type="search"
                    placeholder="Search scripts"
                    aria-label="Search scripts"
                    prop:value=move || search.get()
                    on:input=move |ev| search.set(event_target_value(&ev))
                />
                <ul class="script-list">{rows}</ul>
            </aside>
            <section class="scripts-main">
                {move || {
                    note.get()
                        .map(|(t, err)| {
                            view! {
                                <p class=if err { "error" } else { "ok" } role="status" id="script-note">
                                    {t}
                                </p>
                            }
                        })
                }}
                <Show
                    when=move || draft.with(Option::is_some)
                    fallback=|| {
                        view! {
                            <p class="muted">
                                "Pick a script, or drop script files here to import them."
                            </p>
                        }
                    }
                >
                    {editor}
                </Show>
            </section>
        </div>
    }
}

fn file_list(list: Option<web_sys::FileList>) -> Vec<web_sys::File> {
    let Some(l) = list else { return Vec::new() };
    (0..l.length()).filter_map(|i| l.get(i)).collect()
}

/// Types a tab at the textarea's cursor (into `body` too).
fn insert_tab(ev: &leptos::ev::KeyboardEvent, body: RwSignal<String>) {
    let Some(t) = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlTextAreaElement>().ok())
    else {
        return;
    };
    let (Ok(Some(a)), Ok(Some(b))) = (t.selection_start(), t.selection_end()) else {
        return;
    };
    // Offsets count UTF-16 units.
    let v = t.value();
    let units: Vec<u16> = v.encode_utf16().collect();
    let (a, b) = (a as usize, (b as usize).min(units.len()));
    if a > b {
        return;
    }
    let mut out = String::from_utf16_lossy(&units[..a]);
    out.push('\t');
    out.push_str(&String::from_utf16_lossy(&units[b..]));
    t.set_value(&out);
    let at = (a + 1) as u32;
    let _ = t.set_selection_range(at, at);
    body.set(out);
}
