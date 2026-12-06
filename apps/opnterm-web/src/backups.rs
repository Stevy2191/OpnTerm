// SPDX-License-Identifier: GPL-3.0-or-later
//! Back up… and Restore…, in Settings > General (Back up and restore), as
//! in the app. The `.opnbackup` file is made and read in this tab
//! (`opnterm_web_core::backup`, with the app's code): a restore adds the
//! backup's workspaces to this account as new ones, encrypted like every
//! other change.

use crate::app::Ctx;
use crate::modal::{Dialog, Parts, modal};
use leptos::prelude::*;
use opnterm_web_core::backup::{
    back_up, restore_changes, restore_notes, restore_plan, restored_text,
};
use opnterm_web_core::browser;
use opnterm_web_core::core::backup::{AppBackup, backup_version, read_backup};
use opnterm_web_core::core::backup_flow::{
    PlannedWorkspace, backup_error_text, backup_file_name_on,
};
use opnterm_web_core::import::MAX_IMPORT_FILE;
use opnterm_web_core::transfer::save_bytes;
use std::rc::Rc;
use wasm_bindgen::JsCast;

/// A backup is larger than an export: every workspace, with skins.
const MAX_BACKUP_FILE: f64 = 4.0 * MAX_IMPORT_FILE;

fn picked(ev: &leptos::ev::Event) -> Option<web_sys::File> {
    let input = ev
        .target()
        .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())?;
    let file = input.files().and_then(|f| f.get(0));
    input.set_value("");
    file
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Back up OpnTerm…: every workspace of this account, with their passwords
/// and keys, in one file sealed with a passphrase.
#[component]
pub(crate) fn BackupDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Backup;
    let names = ctx
        .with_vault(|v| {
            v.workspaces
                .iter()
                .map(|w| w.name().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let pass = RwSignal::new(String::new());
    let again = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let done = RwSignal::new(None::<String>);
    let save = move || {
        if done.get_untracked().is_some() {
            return ctx.close(me);
        }
        if busy.get_untracked() {
            return;
        }
        error.set(None);
        busy.set(true);
        leptos::task::spawn_local(async move {
            browser::sleep_ms(30).await;
            let (Some(p), Some(a)) = (pass.try_get_untracked(), again.try_get_untracked()) else {
                return;
            };
            let file = backup_file_name_on(&browser::local_date());
            let made = ctx
                .with_vault(|v| back_up(v, &p, &a, browser::unix_ms() / 1000))
                .unwrap_or_else(|| Err("The vault is locked.".into()));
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
    let what = if names.is_empty() {
        "No workspace".to_string()
    } else {
        match names.len() {
            1 => format!("1 workspace with its passwords and keys: {}", names[0]),
            n => format!(
                "{n} workspaces with their passwords and keys: {}",
                names.join(", ")
            ),
        }
    };
    let body = view! {
        <p class="muted">
            "One encrypted file with this account\u{2019}s workspaces, to keep a copy off the \
             server. Restore it here, in another account, or in the OpnTerm app:"
        </p>
        <ul class="backup-list">
            <li>{what}</li>
        </ul>
        <p class="caption">
            "Never included: your master password, recovery key, sign-in, Dashboard history \
             and session logs."
        </p>
        <Show
            when=move || done.get().is_none()
            fallback=move || view! { <p class="ok" role="status">{move || done.get()}</p> }
        >
            <label>
                "Passphrase"
                <input
                    type="password"
                    id="backup-passphrase"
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
                    id="backup-passphrase-again"
                    autocomplete="new-password"
                    placeholder="Repeat passphrase"
                    prop:value=move || again.get()
                    on:input=move |ev| again.set(event_target_value(&ev))
                />
            </label>
            <p class="caption">
                "You need this passphrase to restore the backup. OpnTerm cannot recover it."
            </p>
        </Show>
    };
    let label = Signal::derive(move || {
        if done.get().is_some() {
            "Close".to_string()
        } else if busy.get() {
            "Backing up\u{2026}".to_string()
        } else {
            "Back up".to_string()
        }
    });
    modal(Parts {
        title: Signal::derive(|| "Back up OpnTerm".to_string()),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 500,
        class: "backup",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((label, busy.into())),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Pick,
    Passphrase,
    Preview,
    Done(String),
}

/// Restore from backup…: one screen with the backup's workspaces, all
/// ticked; a name already here gets " (restored)". Nothing is overwritten
/// and nothing more is asked.
#[component]
pub(crate) fn RestoreDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Restore;
    let step = RwSignal::new(Step::Pick);
    let bytes = StoredValue::new(Vec::<u8>::new());
    let backup = StoredValue::new_local(None::<AppBackup>);
    let planned = RwSignal::new(Vec::<PlannedWorkspace>::new());
    let ticked = RwSignal::new(Vec::<bool>::new());
    let notes = RwSignal::new(Vec::<String>::new());
    let pass = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let restored = RwSignal::new(Vec::<String>::new());
    let pick = move |ev: leptos::ev::Event| {
        let Some(file) = picked(&ev) else { return };
        error.set(None);
        leptos::task::spawn_local(async move {
            match browser::read_file(&file, MAX_BACKUP_FILE).await {
                // The header says at once whether it is a backup.
                Ok(b) => match backup_version(&b) {
                    Ok(_) => {
                        bytes.set_value(b);
                        let _ = step.try_set(Step::Passphrase);
                    }
                    Err(e) => {
                        let _ = error.try_set(Some(backup_error_text(&e)));
                    }
                },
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
            Step::Pick => error.set(Some("Choose an .opnbackup file first.".into())),
            Step::Passphrase => {
                let p = pass.get_untracked();
                if p.is_empty() {
                    return error.set(Some(
                        "Enter the passphrase the backup was made with.".into(),
                    ));
                }
                error.set(None);
                busy.set(true);
                leptos::task::spawn_local(async move {
                    browser::sleep_ms(30).await;
                    let r = bytes.with_value(|b| read_backup(b, &p));
                    let _ = busy.try_set(false);
                    if step.try_get_untracked().is_none() {
                        return;
                    }
                    match r {
                        Ok(b) => {
                            let plan = ctx.with_vault(|v| restore_plan(&b, v)).unwrap_or_default();
                            notes.set(restore_notes(&b, &plan));
                            ticked.set(vec![true; plan.len()]);
                            planned.set(plan);
                            backup.set_value(Some(b));
                            bytes.set_value(Vec::new());
                            pass.set(String::new());
                            step.set(Step::Preview);
                        }
                        Err(e) => error.set(Some(backup_error_text(&e))),
                    }
                });
            }
            Step::Preview => {
                let t = ticked.get_untracked();
                let chosen: Vec<PlannedWorkspace> = planned
                    .get_untracked()
                    .into_iter()
                    .zip(t)
                    .filter_map(|(p, on)| on.then_some(p))
                    .collect();
                if chosen.is_empty() {
                    return error.set(Some("Tick at least one workspace.".into()));
                }
                let made = backup.with_value(|b| b.as_ref().map(|b| restore_changes(b, &chosen)));
                let (changes, made) = match made {
                    Some(Ok(x)) => x,
                    Some(Err(e)) => return error.set(Some(e)),
                    None => return,
                };
                error.set(None);
                busy.set(true);
                ctx.change_all(changes, move |r| {
                    let _ = busy.try_set(false);
                    match r {
                        Ok(()) => {
                            backup.set_value(None);
                            if let Some((first, _)) = made.first() {
                                ctx.workspace.set(Some(*first));
                            }
                            let _ = restored.try_set(made.iter().map(|m| m.1.clone()).collect());
                            let _ = step.try_set(Step::Done(restored_text(&made)));
                        }
                        Err(e) => {
                            let _ = error.try_set(Some(format!("Could not restore: {e}.")));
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
        Step::Preview if busy.get() => "Restoring\u{2026}".to_string(),
        Step::Preview => "Restore".to_string(),
        Step::Done(_) => "Close".to_string(),
    });
    let busy_now = Signal::derive(move || {
        busy.get()
            || step.get() == Step::Pick
            || (step.get() == Step::Preview && !ticked.get().contains(&true))
    });
    let row = move |i: usize, p: PlannedWorkspace| {
        let counts = format!(
            "{}, {}, {}",
            plural(p.hosts, "host", "hosts"),
            plural(p.credentials, "credential", "credentials"),
            plural(p.snippets, "snippet", "snippets")
        );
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
                        <strong>{p.name.clone()}</strong>
                        <span class="caption">{counts}</span>
                    </span>
                </label>
            </li>
        }
    };
    let body = view! {
        {move || match step.get() {
            Step::Pick => view! {
                <p class="muted">
                    "Choose an .opnbackup file made with Back up OpnTerm, here or in the app. \
                     Its workspaces are added to this account as new workspaces; nothing here \
                     is overwritten."
                </p>
                <label class="file">
                    "File"
                    <input type="file" id="restore-file" accept=".opnbackup" on:change=pick />
                </label>
            }.into_any(),
            Step::Passphrase => view! {
                <p class="muted">"Enter the passphrase the backup was made with."</p>
                <label>
                    "Passphrase"
                    <input
                        type="password"
                        id="restore-passphrase"
                        autocomplete="off"
                        prop:value=move || pass.get()
                        on:input=move |ev| pass.set(event_target_value(&ev))
                    />
                </label>
            }.into_any(),
            Step::Preview => view! {
                <p class="muted">"The workspaces in this backup. Untick any you do not want."</p>
                <ul class="config-rows" id="restore-rows">
                    {planned.get().into_iter().enumerate().map(|(i, p)| row(i, p)).collect_view()}
                </ul>
                {notes.get().into_iter().map(|n| view! { <p class="caption restore-note">{n}</p> }).collect_view()}
            }.into_any(),
            Step::Done(s) => view! {
                <p class="ok" role="status">{s}</p>
                <p class="muted">{format!("Workspaces: {}", restored.get().join(", "))}</p>
            }.into_any(),
        }}
    };
    modal(Parts {
        title: Signal::derive(|| "Restore from a backup".to_string()),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 520,
        class: "restore",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((label, busy_now)),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
}
