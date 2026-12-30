// SPDX-License-Identifier: GPL-3.0-or-later
//! Getting hosts in, as in the app: Import SSH config…, Import… (an
//! `.opnterm` file from Export workspace, in the app or here) and Export
//! workspace…. The files are read and made in this tab
//! (`opnterm_web_core::import`, the app's code): the server gets only the
//! changes, encrypted, like every other edit.

use crate::app::Ctx;
use crate::editors::locked;
use crate::look::word_now;
use crate::modal::{Dialog, Parts, modal, segments};
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::export::{
    ConflictPolicy, ExportBundle, ExportError, ImportPreview, preview_import, read_export,
};
use opnterm_web_core::core::export_flow::{
    ImportFlow, ImportStep, POLICIES, TRUST_HOST_KEYS_NOTE, export_file_name, import_error_text,
    mismatch_warning, policy_label, preview_counts, preview_notes, trust_host_keys_label,
};
use opnterm_web_core::core::ids::{FolderId, WorkspaceId};
use opnterm_web_core::core::import_apps::{IMPORT_FILES_TEXT, UNKNOWN_FILE_TEXT, read_app_export};
use opnterm_web_core::core::repo::WorkspaceSnapshot;
use opnterm_web_core::core::ssh_config_import::{ConfigRow, config_add_label, config_found_text};
use opnterm_web_core::import::{
    ImportInto, MAX_IMPORT_FILE, SshImport, added_text, export_workspace, import_changes,
    needs_user, ssh_changes, ssh_import,
};
use opnterm_web_core::transfer::save_bytes;
use std::rc::Rc;
use wasm_bindgen::JsCast;

/// The file picked in an `input type=file` (the input is cleared, so the
/// same file can be picked again).
fn picked(ev: &leptos::ev::Event) -> Option<web_sys::File> {
    let input = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())?;
    let file = input.files().and_then(|f| f.get(0));
    input.set_value("");
    file
}

/// The workspace the dialog works on and the name of where things go (the
/// folder's, else the workspace's), as the app's titles show it.
fn target(ctx: Ctx, folder: Option<FolderId>) -> Option<(WorkspaceId, String)> {
    ctx.with_ws(|w| {
        let name = folder
            .and_then(|f| w.folder(f).map(|f| f.name.clone()))
            .unwrap_or_else(|| w.name().to_string());
        (w.id(), name)
    })
}

/// Lets the page paint ("Opening…") before work that holds the tab (a
/// passphrase is stretched on purpose, so it takes a moment).
async fn breathe() {
    browser::sleep_ms(30).await;
}

/// Import SSH config…: the hosts of a config file picked here, with how
/// each signs in and which ones are saved already, as the app lists them.
#[component]
pub(crate) fn SshConfigDialog(folder: Option<FolderId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::ImportSsh(folder);
    let Some((ws, name)) = target(ctx, folder) else {
        return locked(me);
    };
    let text = RwSignal::new(None::<String>);
    let file_name = RwSignal::new(String::new());
    let user = RwSignal::new(String::new());
    let ask_user = RwSignal::new(false);
    let rows = RwSignal::new(Vec::<ConfigRow>::new());
    let ticked = RwSignal::new(Vec::<bool>::new());
    // Per row: the other workspaces that have it already (#89).
    let elsewhere = RwSignal::new(Vec::<Option<String>>::new());
    let notes = RwSignal::new(Vec::<String>::new());
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let done = RwSignal::new(None::<String>);
    // The rows for the file and user name now; ticks stay with their row.
    let list = move || {
        let Some(t) = text.get_untracked() else {
            return;
        };
        let u = user.get_untracked();
        let Some(SshImport { rows: r, notes: n }) =
            ctx.with_workspace(ws, |w| ssh_import(&t, w, u.trim()))
        else {
            return error.set(Some("The workspace is locked.".into()));
        };
        let found: Vec<Option<String>> = ctx
            .with_vault(|v| {
                let spaces: Vec<_> = v
                    .workspaces
                    .iter()
                    .filter_map(opnterm_web_core::view::WorkspaceView::space)
                    .collect();
                r.iter()
                    .map(|row| {
                        let m = opnterm_web_core::core::same_machine::find_target_elsewhere(
                            &spaces,
                            ws,
                            opnterm_web_core::core::model::Protocol::Ssh,
                            &row.host.address,
                            row.host.port,
                            &row.user,
                        );
                        let mut names: Vec<String> = Vec::new();
                        for e in m {
                            if !names.contains(&e.workspace_name) {
                                names.push(e.workspace_name);
                            }
                        }
                        (!names.is_empty()).then(|| format!("also in {}", names.join(", ")))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let old = ticked.get_untracked();
        let same = old.len() == r.len();
        // A host already in another workspace starts unticked.
        ticked.set(
            r.iter()
                .enumerate()
                .map(|(i, row)| {
                    if same {
                        old[i]
                    } else {
                        row.selected && found.get(i).is_none_or(Option::is_none)
                    }
                })
                .collect(),
        );
        elsewhere.set(found);
        rows.set(r);
        notes.set(n);
    };
    let pick = move |ev: leptos::ev::Event| {
        let Some(file) = picked(&ev) else { return };
        error.set(None);
        leptos::task::spawn_local(async move {
            match browser::read_file(&file, MAX_IMPORT_FILE).await {
                Ok(bytes) => {
                    let _ = file_name.try_set(file.name());
                    let t = String::from_utf8_lossy(&bytes).into_owned();
                    let _ = ask_user.try_set(needs_user(&t));
                    let _ = text.try_set(Some(t));
                    let _ = ticked.try_set(Vec::new());
                    list();
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    let chosen = move || {
        let t = ticked.get();
        rows.get()
            .into_iter()
            .zip(t)
            .map(|(mut r, on)| {
                r.selected = on;
                r
            })
            .collect::<Vec<_>>()
    };
    let to = name.clone();
    let save = move || {
        if done.get_untracked().is_some() {
            return ctx.close(me);
        }
        if saving.get_untracked() {
            return;
        }
        if text.get_untracked().is_none() {
            return error.set(Some("Choose your SSH config file first.".into()));
        }
        if ask_user.get_untracked() && user.get_untracked().trim().is_empty() {
            return error.set(Some(
                "Enter the user name for the hosts that have no User line.".into(),
            ));
        }
        let picked = untrack(chosen);
        let changes = match ctx.with_workspace(ws, |w| ssh_changes(&picked, w, folder)) {
            Some(Ok(c)) => c,
            Some(Err(e)) => return error.set(Some(e)),
            None => return error.set(Some("The workspace is locked.".into())),
        };
        let hosts = picked.iter().filter(|r| r.selected).count();
        if hosts == 0 {
            return;
        }
        error.set(None);
        saving.set(true);
        let to = to.clone();
        ctx.change_all(changes, move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    let _ = done.try_set(Some(added_text(hosts, &to)));
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Could not save the hosts: {e}.")));
                }
            }
        });
    };
    let label = Signal::derive(move || {
        if done.get().is_some() {
            "Close".to_string()
        } else if text.get().is_none() {
            "Add hosts".to_string()
        } else {
            config_add_label(&chosen())
        }
    });
    let busy = Signal::derive(move || {
        done.get().is_none()
            && (saving.get() || text.get().is_none() || !ticked.get().contains(&true))
    });
    let row_view = move |i: usize, r: ConfigRow| {
        view! {
            <li class="config-row">
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || ticked.with(|t| t.get(i).copied().unwrap_or(false))
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            ticked.update(|t| if let Some(x) = t.get_mut(i) { *x = on });
                        }
                    />
                    <span class="config-host">
                        <span class="config-line">
                            <strong>{r.host.alias.clone()}</strong>
                            <span class="mono muted">{r.target_text()}</span>
                        </span>
                        <span class="caption">{r.sign_in_text()}</span>
                    </span>
                </label>
                {r.existing.clone().map(|n| view! { <span class="pill">{format!("saved as {n}")}</span> })}
                {move || {
                    elsewhere
                        .with(|e| e.get(i).cloned().flatten())
                        .map(|t| view! { <span class="pill warn" title="Unticked: tick it to add it here too">{t}</span> })
                }}
            </li>
        }
    };
    let body = view! {
        <Show
            when=move || done.get().is_none()
            fallback=move || view! { <p class="ok" role="status">{move || done.get()}</p> }
        >
            <p class="muted">
                "Choose your SSH config file (usually ~/.ssh/config). It is read in this tab \
                 and never uploaded."
            </p>
            <label class="file">
                "SSH config file"
                <input type="file" id="ssh-config-file" on:change=pick />
            </label>
            <Show when=move || ask_user.get()>
                <label>
                    "User name for hosts with no User line"
                    <input
                        type="text"
                        id="ssh-config-user"
                        autocomplete="username"
                        prop:value=move || user.get()
                        on:input=move |ev| user.set(event_target_value(&ev))
                        on:change=move |_| list()
                    />
                </label>
            </Show>
            <Show when=move || text.get().is_some()>
                <p class="caption config-file">{move || format!("Read {}.", file_name.get())}</p>
                <p class="config-found">{move || config_found_text(&rows.get())}</p>
                {move || {
                    notes
                        .get()
                        .into_iter()
                        .map(|n| view! { <p class="caption config-note">{n}</p> })
                        .collect_view()
                }}
                <ul class="config-rows" id="ssh-config-rows">
                    {move || {
                        rows.get().into_iter().enumerate().map(|(i, r)| row_view(i, r)).collect_view()
                    }}
                </ul>
            </Show>
        </Show>
    };
    modal(Parts {
        title: Signal::derive(move || format!("Import SSH config into \u{201c}{name}\u{201d}")),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 640,
        class: "ssh-config",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((label, busy)),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}

/// Export workspace…: the app's `.opnterm` file of the whole workspace,
/// made here and downloaded.
#[component]
pub(crate) fn ExportDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Export;
    let Some((ws, name)) = target(ctx, None) else {
        return locked(me);
    };
    let secrets = RwSignal::new(false);
    let pass = RwSignal::new(String::new());
    let again = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let done = RwSignal::new(None::<String>);
    let file = export_file_name(&name);
    let save = move || {
        if done.get_untracked().is_some() {
            return ctx.close(me);
        }
        if busy.get_untracked() {
            return;
        }
        error.set(None);
        busy.set(true);
        let file = file.clone();
        leptos::task::spawn_local(async move {
            breathe().await;
            let (Some(inc), Some(p), Some(a)) = (
                secrets.try_get_untracked(),
                pass.try_get_untracked(),
                again.try_get_untracked(),
            ) else {
                return;
            };
            let made = ctx
                .with_workspace(ws, |w| export_workspace(w, inc, &p, &a))
                .unwrap_or_else(|| Err("The workspace is locked.".into()));
            let r = made.and_then(|bytes| save_bytes(&file, &bytes));
            let _ = busy.try_set(false);
            match r {
                Ok(()) => {
                    let _ = pass.try_set(String::new());
                    let _ = again.try_set(String::new());
                    let _ = done.try_set(Some(format!("Downloaded {file}.")));
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    let body = view! {
        <p class="muted">
            "Every folder, host, credential, snippet and trusted host key of this workspace \
             goes into one .opnterm file."
        </p>
        <label class="check">
            <input
                type="checkbox"
                id="include-secrets"
                prop:checked=move || secrets.get()
                prop:disabled=move || done.get().is_some()
                on:change=move |ev| secrets.set(event_target_checked(&ev))
            />
            "Include passwords and keys"
        </label>
        <Show
            when=move || secrets.get()
            fallback=|| view! {
                <p class="caption">
                    "Passwords and keys are left out. After an import they show as needing a \
                     secret."
                </p>
            }
        >
            <label>
                "Passphrase"
                <input
                    type="password"
                    id="export-passphrase"
                    autocomplete="new-password"
                    placeholder="At least 12 characters"
                    prop:value=move || pass.get()
                    on:input=move |ev| pass.set(event_target_value(&ev))
                />
            </label>
            <label>
                "Repeat passphrase"
                <input
                    type="password"
                    id="export-passphrase-again"
                    autocomplete="new-password"
                    placeholder="Repeat passphrase"
                    prop:value=move || again.get()
                    on:input=move |ev| again.set(event_target_value(&ev))
                />
            </label>
            <p class="caption">
                "Saved passwords and keys are encrypted with this passphrase. You need it to \
                 import the file."
            </p>
        </Show>
        <Show when=move || done.get().is_some()>
            <p class="ok" role="status">{move || done.get()}</p>
        </Show>
    };
    let label = Signal::derive(move || {
        if done.get().is_some() {
            "Close".to_string()
        } else if busy.get() {
            "Exporting\u{2026}".to_string()
        } else {
            word_now("export").to_string()
        }
    });
    modal(Parts {
        title: Signal::derive(move || format!("Export workspace \u{201c}{name}\u{201d}")),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 460,
        class: "export",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((label, busy.into())),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Pick,
    Passphrase,
    Preview,
    Done(String),
}

fn policy_value(p: ConflictPolicy) -> &'static str {
    match p {
        ConflictPolicy::KeepBoth => "keep",
        ConflictPolicy::Skip => "skip",
        ConflictPolicy::Replace => "replace",
    }
}

fn policy_of(v: &str) -> ConflictPolicy {
    POLICIES
        .into_iter()
        .find(|p| policy_value(*p) == v)
        .unwrap_or(ConflictPolicy::KeepBoth)
}

/// Import…: an `.opnterm` file (from Export workspace, or the app's
/// Export…) or an export of PuTTY, Termix or Remote Desktop Manager, its passphrase if it has one, then the app's preview and
/// choices. From the workspace's menu it can also go into a new
/// workspace.
#[component]
pub(crate) fn ImportDialog(folder: Option<FolderId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Import(folder);
    let Some((ws, name)) = target(ctx, folder) else {
        return locked(me);
    };
    let step = RwSignal::new(Step::Pick);
    let bytes = StoredValue::new(Vec::<u8>::new());
    let bundle = StoredValue::new_local(None::<ExportBundle>);
    let preview = RwSignal::new(None::<ImportPreview>);
    // What to know about another app's file.
    let notes = RwSignal::new(Vec::<String>::new());
    let pass = RwSignal::new(String::new());
    let policy = RwSignal::new(policy_value(ConflictPolicy::KeepBoth).to_string());
    let trust = RwSignal::new(false);
    let new_ws = RwSignal::new("here".to_string());
    let new_name = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let into_new = move || new_ws.get() == "new";
    // The preview against where it goes now (a new workspace has nothing).
    let show = move || {
        let p = bundle.with_value(|b| {
            b.as_ref().map(|b| {
                if new_ws.get_untracked() == "new" {
                    preview_import(b, &WorkspaceSnapshot::default())
                } else {
                    ctx.with_workspace(ws, |w| preview_import(b, &w.snapshot()))
                        .unwrap_or_else(|| preview_import(b, &WorkspaceSnapshot::default()))
                }
            })
        });
        preview.set(p);
    };
    let read = move |r: Result<ExportBundle, ExportError>| match r {
        Ok(b) => {
            bundle.set_value(Some(b));
            bytes.set_value(Vec::new());
            error.set(None);
            show();
            step.set(Step::Preview);
        }
        Err(e) => error.set(Some(import_error_text(&e))),
    };
    let pick = move |ev: leptos::ev::Event| {
        let Some(file) = picked(&ev) else { return };
        error.set(None);
        let file_name = file.name();
        let stem = file_name
            .rsplit_once('.')
            .map_or(file_name.as_str(), |(s, _)| s)
            .to_string();
        leptos::task::spawn_local(async move {
            match browser::read_file(&file, MAX_IMPORT_FILE).await {
                Ok(b) => {
                    if new_name.try_get_untracked().is_some_and(|n| n.is_empty()) {
                        let _ = new_name.try_set(stem);
                    }
                    // Without a passphrase nothing slow runs: a protected
                    // file stops at PassphraseRequired.
                    match read_export(&b, None) {
                        Err(ExportError::PassphraseRequired) => {
                            bytes.set_value(b);
                            let _ = step.try_set(Step::Passphrase);
                        }
                        // Another app's; a page can't read the key files
                        // it names.
                        Err(ExportError::NotAnOpntermFile) => {
                            match read_app_export(&file_name, &b, &|_| None) {
                                Some(Ok(i)) => {
                                    let _ = notes.try_set(i.notes);
                                    read(Ok(i.bundle));
                                }
                                Some(Err(e)) => {
                                    let _ = error.try_set(Some(e));
                                }
                                None => {
                                    let _ = error.try_set(Some(UNKNOWN_FILE_TEXT.into()));
                                }
                            }
                        }
                        r => read(r),
                    }
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    let save = move || {
        if busy.get_untracked() {
            return;
        }
        match step.get_untracked() {
            Step::Pick => error.set(Some("Choose a file first.".into())),
            Step::Passphrase => {
                let p = pass.get_untracked();
                if p.is_empty() {
                    return error.set(Some("Enter the file\u{2019}s passphrase.".into()));
                }
                error.set(None);
                busy.set(true);
                leptos::task::spawn_local(async move {
                    breathe().await;
                    let r = bytes.with_value(|b| read_export(b, Some(&p)));
                    let _ = busy.try_set(false);
                    if step.try_get_untracked().is_some() {
                        let _ = pass.try_set(String::new());
                        read(r);
                    }
                });
            }
            Step::Preview => {
                let into = if new_ws.get_untracked() == "new" {
                    let n = new_name.get_untracked().trim().to_string();
                    if n.is_empty() {
                        return error.set(Some("Enter a name for the new workspace.".into()));
                    }
                    ImportInto::New(WorkspaceId::new(), n)
                } else {
                    ImportInto::Workspace(ws, folder)
                };
                let Some(b) = bundle.with_value(Clone::clone) else {
                    return;
                };
                let p = policy_of(&policy.get_untracked());
                let t = trust.get_untracked();
                let made = match &into {
                    ImportInto::New(..) => Some(import_changes(b, None, &into, p, t)),
                    ImportInto::Workspace(..) => {
                        ctx.with_workspace(ws, |w| import_changes(b, Some(w), &into, p, t))
                    }
                };
                let (pv, changes) = match made {
                    Some(Ok(x)) => x,
                    Some(Err(e)) => return error.set(Some(e)),
                    None => return error.set(Some("The workspace is locked.".into())),
                };
                error.set(None);
                busy.set(true);
                ctx.change_all(changes, move |r| {
                    let _ = busy.try_set(false);
                    // The summary in the app's words.
                    let mut flow = ImportFlow::default();
                    flow.policy = p;
                    flow.trust_host_keys = t;
                    flow.applied(r.map(|()| pv));
                    match flow.step {
                        ImportStep::Done(s) => {
                            bundle.set_value(None);
                            if let ImportInto::New(id, _) = into {
                                ctx.workspace.set(Some(id));
                            }
                            let _ = step.try_set(Step::Done(s));
                        }
                        _ => {
                            let _ = error.try_set(flow.error);
                        }
                    }
                });
            }
            Step::Done(_) => ctx.close(me),
        }
    };
    let label = Signal::derive(move || match step.get() {
        Step::Pick => "Continue".to_string(),
        Step::Passphrase if busy.get() => "Opening\u{2026}".to_string(),
        Step::Passphrase => "Continue".to_string(),
        Step::Preview => word_now("import").to_string(),
        Step::Done(_) => "Close".to_string(),
    });
    let busy_now = Signal::derive(move || busy.get() || step.get() == Step::Pick);
    let preview_view = move || {
        preview.get().map(|p| {
            let conflicts = !p.conflicts.is_empty();
            view! {
                <p class="import-counts"><strong>{preview_counts(&p)}</strong></p>
                {notes.get().into_iter().chain(preview_notes(&p)).map(|n| view! { <p class="muted">{n}</p> }).collect_view()}
                {mismatch_warning(&p).map(|w| view! { <p class="banner warn">{w}</p> })}
                {trust_host_keys_label(&p).map(|l| view! {
                    <label class="check">
                        <input
                            type="checkbox"
                            id="trust-host-keys"
                            prop:checked=move || trust.get()
                            on:change=move |ev| trust.set(event_target_checked(&ev))
                        />
                        {l}
                    </label>
                    <p class="caption">{TRUST_HOST_KEYS_NOTE}</p>
                })}
                {conflicts.then(|| segments(
                    "Hosts that already exist",
                    policy,
                    || POLICIES
                        .into_iter()
                        .map(|p| (policy_value(p).to_string(), policy_label(p).to_string()))
                        .collect(),
                    &[],
                    None,
                    None,
                ))}
            }
        })
    };
    let here = name.clone();
    let body = view! {
        {move || match step.get() {
            Step::Pick => view! {
                <p class="muted">{IMPORT_FILES_TEXT}</p>
                <label class="file">
                    "File"
                    <input type="file" id="import-file" accept=".opnterm,.reg,.json,.rdm,.xml,.csv" on:change=pick />
                </label>
            }.into_any(),
            Step::Passphrase => view! {
                <p class="muted">"This file includes passwords and keys. Enter its passphrase."</p>
                <label>
                    "Passphrase"
                    <input
                        type="password"
                        id="import-passphrase"
                        autocomplete="off"
                        placeholder="The file\u{2019}s passphrase"
                        prop:value=move || pass.get()
                        on:input=move |ev| pass.set(event_target_value(&ev))
                    />
                </label>
            }.into_any(),
            Step::Preview => {
                let here = here.clone();
                view! {
                    {folder.is_none().then(|| view! {
                        {segments(
                            "Import into",
                            new_ws,
                            move || vec![
                                ("here".to_string(), format!("\u{201c}{here}\u{201d}")),
                                ("new".to_string(), "A new workspace".to_string()),
                            ],
                            &[],
                            None,
                            Some(Callback::new(move |v: String| {
                                new_ws.set(v);
                                show();
                            })),
                        )}
                        <Show when=into_new>
                            <label>
                                "Workspace name"
                                <input
                                    type="text"
                                    id="import-workspace-name"
                                    autocomplete="off"
                                    prop:value=move || new_name.get()
                                    on:input=move |ev| new_name.set(event_target_value(&ev))
                                />
                            </label>
                        </Show>
                    })}
                    {preview_view}
                }.into_any()
            }
            Step::Done(s) => view! { <p class="ok" role="status">{s}</p> }.into_any(),
        }}
    };
    modal(Parts {
        title: Signal::derive(move || {
            format!("{} into \u{201c}{name}\u{201d}", word_now("import"))
        }),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 460,
        class: "import",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((label, busy_now)),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}
