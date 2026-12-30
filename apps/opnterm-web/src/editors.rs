// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing the vault, in the apps' dialogs: folder and workspace settings
//! (with the conflict notices sync leaves; the host editor is in
//! `host_editor`, and the folder's Host settings and the workspace's Host
//! defaults use its rows), the saved credentials and their editor,
//! the snippet editor, and Rename….
//!
//! Each editor reads what it edits once, when it opens, and saves through
//! `Ctx::change`, which shows the change at once and syncs it (as the apps
//! do: merged with other devices' changes, field by field). Secrets are
//! never put back into a form: a password or key field starts empty, and
//! left empty it keeps what is saved.

use crate::app::Ctx;
use crate::host_editor::controls::Env;
use crate::host_editor::{Form, Kind, Props, editor_body, inheritance};
use crate::modal::{Ask, Dialog, Parts, Renaming, ask_then, modal, segments};
use crate::text::{
    conflict_reason_text, delete_credential_text, delete_folder_text, delete_text, restore_label,
};
use leptos::html;
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::bulk_edit::BulkEdit;
use opnterm_web_core::core::credentials::{CredentialDraft, SignInKind, private_key_label};
use opnterm_web_core::core::hub_target::server_only;
use opnterm_web_core::core::ids::{CredentialId, FolderId, HostId, SnippetId, WorkspaceId};
use opnterm_web_core::core::inherit::defaults_for;
use opnterm_web_core::core::model::{
    Credential, Folder, HostSettings, Protocol, Snippet, SortMode,
};
use opnterm_web_core::core::order::OrderKey;
use opnterm_web_core::credentials_page::{GeneratedKey, KeyType, generate_key};
use opnterm_web_core::edit::Change;
use opnterm_web_core::editing::{
    Layer, credential_choices, credential_rows, folder_contents, folder_paths, next_order_key,
    next_snippet_key,
};
use opnterm_web_core::editing::{check_folder_jump, hosts_inside};
use opnterm_web_core::host_editor::{
    DEFAULTS_FOR, EVERY_HOST, Section, defaults_for_text, kind_choices,
};
use opnterm_web_core::look;
use opnterm_web_core::sync::members::NOT_SHARED;
use std::rc::Rc;
use uuid::Uuid;
use wasm_bindgen::JsCast;

/// What the native editor calls a host's own login.
fn kind_value(k: SignInKind) -> &'static str {
    match k {
        SignInKind::Password => "password",
        SignInKind::Key => "key",
        SignInKind::AskEveryTime => "ask",
        SignInKind::Agent => "agent",
    }
}

fn kind_of(s: &str) -> SignInKind {
    match s {
        "key" => SignInKind::Key,
        "ask" => SignInKind::AskEveryTime,
        "agent" => SignInKind::Agent,
        _ => SignInKind::Password,
    }
}

pub(crate) fn parse_id(s: &str) -> Option<Uuid> {
    Uuid::parse_str(s).ok()
}

/// The dialog for `d`.
pub(crate) fn dialog_view(d: Dialog) -> AnyView {
    match d {
        Dialog::Host { id, folder } => {
            view! { <crate::host_editor::HostEditor id=id folder=folder /> }.into_any()
        }
        Dialog::Chosen => view! { <crate::host_editor::ManyEditor /> }.into_any(),
        Dialog::Folder { id, parent } => view! { <FolderEditor id=id parent=parent /> }.into_any(),
        Dialog::InstallKey(id) => {
            view! { <crate::credentials::InstallKeyDialog id=id /> }.into_any()
        }
        Dialog::Credential(id) => view! { <CredentialEditor id=id /> }.into_any(),
        Dialog::Snippet(id) => view! { <SnippetEditor id=id /> }.into_any(),
        Dialog::Destination(id) => {
            view! { <crate::destinations::DestinationEditor id=id /> }.into_any()
        }
        Dialog::Members(ws) => view! { <crate::members::MembersDialog ws=ws /> }.into_any(),
        Dialog::ShareHost(ws, host) => {
            view! { <crate::host_shares::HostSharesDialog ws=ws host=host /> }.into_any()
        }
        Dialog::Rename(r) => view! { <Rename what=r /> }.into_any(),
        Dialog::Duplicate(of) => {
            view! { <crate::host_editor::HostEditor id=None folder=None copy=of /> }.into_any()
        }
        Dialog::SaveQuick(of) => {
            view! { <crate::host_editor::HostEditor id=None folder=None quick=of /> }.into_any()
        }
        Dialog::ImportSsh(folder) => {
            view! { <crate::importing::SshConfigDialog folder=folder /> }.into_any()
        }
        Dialog::Import(folder) => {
            view! { <crate::importing::ImportDialog folder=folder /> }.into_any()
        }
        Dialog::Export => view! { <crate::importing::ExportDialog /> }.into_any(),
        Dialog::Palette => view! { <crate::palette::PaletteDialog /> }.into_any(),
        Dialog::AddDevice => view! { <crate::discovery::AddDeviceDialog /> }.into_any(),
        Dialog::Switch => view! { <crate::topology::SwitchDialog /> }.into_any(),
        Dialog::Backup => view! { <crate::backups::BackupDialog /> }.into_any(),
        Dialog::Restore => view! { <crate::backups::RestoreDialog /> }.into_any(),
    }
}

/// A dialog that only says something (the item was deleted meanwhile).
pub(crate) fn notice(me: Dialog, title: &'static str, text: &'static str) -> AnyView {
    let ctx = expect_context::<Ctx>();
    let close: Rc<dyn Fn()> = Rc::new(move || ctx.close(me));
    modal(Parts {
        title: Signal::derive(move || title.to_string()),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 420,
        class: "notice",
        body: view! { <p class="muted">{text}</p> }.into_any(),
        error: None,
        left: None,
        save: None,
        on_save: close.clone(),
        on_close: close,
        fixed: false,
    })
    .into_any()
}

pub(crate) fn gone(me: Dialog, what: &'static str) -> AnyView {
    let text = match what {
        "host" => "This host was deleted.",
        "folder" => "This folder was deleted.",
        "workspace" => "This workspace was deleted.",
        "credential" => "This credential was deleted.",
        _ => "This snippet was deleted.",
    };
    notice(me, "Not found", text)
}

pub(crate) fn locked(me: Dialog) -> AnyView {
    notice(me, "Locked", "The vault is locked.")
}

/// "Home › Network": the workspace and the folder path.
pub(crate) fn place(ctx: Ctx, folder: Option<FolderId>) -> String {
    let ws = ctx.with_ws(|w| w.name().to_string()).unwrap_or_default();
    match folder.and_then(|f| {
        ctx.with_ws(|w| {
            folder_paths(w, None)
                .into_iter()
                .find(|(id, _)| *id == f)
                .map(|(_, p)| p)
        })
        .flatten()
    }) {
        Some(p) => format!("{ws} \u{203a} {}", p.replace(" / ", " \u{203a} ")),
        None => ws,
    }
}

/// A `<select>` bound to `value`, with its caption.
pub(crate) fn choice(
    label: &'static str,
    value: RwSignal<String>,
    options: impl Fn() -> Vec<(String, String)> + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <label>
            {label}
            <select
                prop:value=move || value.get()
                on:change=move |ev| value.set(event_target_value(&ev))
            >
                {move || {
                    let current = value.get();
                    options()
                        .into_iter()
                        .map(|(v, text)| {
                            let selected = v == current;
                            view! { <option value=v selected=selected>{text}</option> }
                        })
                        .collect_view()
                }}
            </select>
        </label>
    }
}

pub(crate) fn protocol_value(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "ssh",
        Protocol::Telnet => "telnet",
        Protocol::Serial => "serial",
        Protocol::Rdp => "rdp",
        Protocol::Vnc => "vnc",
    }
}

pub(crate) fn protocol_of(s: &str) -> Protocol {
    match s {
        "telnet" => Protocol::Telnet,
        "serial" => Protocol::Serial,
        "rdp" => Protocol::Rdp,
        "vnc" => Protocol::Vnc,
        _ => Protocol::Ssh,
    }
}

pub(crate) fn folder_options(ctx: Ctx, except: Option<FolderId>) -> Vec<(String, String)> {
    let ws = ctx.with_ws(|w| w.name().to_string()).unwrap_or_default();
    let mut v = vec![(String::new(), ws.clone())];
    v.extend(
        ctx.with_ws(|w| folder_paths(w, except))
            .unwrap_or_default()
            .into_iter()
            .map(|(id, p)| {
                (
                    id.0.to_string(),
                    format!("{ws} \u{203a} {}", p.replace(" / ", " \u{203a} ")),
                )
            }),
    );
    v
}

pub(crate) fn errors_text<E: Copy>(errs: &[E], message: impl Fn(E) -> &'static str) -> String {
    errs.iter()
        .map(|e| message(*e))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The footer's Delete… (on the left, as the apps' secondary action).
pub(crate) fn delete_button(f: impl Fn() + 'static) -> AnyView {
    view! { <button type="button" class="ghost danger-text" on:click=move |_| f()>"Delete\u{2026}"</button> }
        .into_any()
}

/// "New folder…" under a folder picker: makes a folder inside the one
/// chosen (or at the top level) and chooses it, without leaving the form
/// it is in.
#[component]
pub(crate) fn NewFolderInline(chosen: RwSignal<String>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let open = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let create = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let n = name.get_untracked().trim().to_string();
        if n.is_empty() {
            return error.set(Some("Enter a name for the folder.".into()));
        }
        let Some(ws) = ctx.with_ws(|w| w.id()) else {
            return;
        };
        let parent = parse_id(&chosen.get_untracked()).map(FolderId);
        let id = FolderId::new();
        let f = Folder {
            id,
            workspace: ws,
            parent,
            name: n,
            sort_mode: SortMode::Custom,
            order_key: ctx
                .with_ws(|w| next_order_key(w, parent, true))
                .unwrap_or_else(OrderKey::first),
            defaults: HostSettings::default(),
        };
        saving.set(true);
        ctx.change(Change::Folder(Box::new(f)), move |r| {
            // The form may be gone by now (closed meanwhile).
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    ctx.expanded.update(|e| {
                        e.insert(id);
                    });
                    let _ = chosen.try_set(id.0.to_string());
                    let _ = name.try_set(String::new());
                    let _ = open.try_set(false);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not created: {e}.")));
                }
            }
        });
    };
    let inside = move || {
        let current = chosen.get();
        folder_options(ctx, None)
            .into_iter()
            .find(|(v, _)| *v == current)
            .map_or_else(String::new, |(_, path)| {
                format!("Inside \u{201c}{path}\u{201d}.")
            })
    };
    view! {
        <Show
            when=move || open.get()
            fallback=move || view! {
                <div class="actions">
                    <button type="button" class="ghost small" on:click=move |_| open.set(true)>
                        "+ New folder\u{2026}"
                    </button>
                </div>
            }
        >
            <div class="inline-new">
                <label>
                    "New folder"
                    <input
                        type="text"
                        autocomplete="off"
                        prop:value=move || name.get()
                        on:input=move |ev| name.set(event_target_value(&ev))
                        // Enter makes the folder, not the host.
                        on:keydown=move |ev: leptos::ev::KeyboardEvent| {
                            if ev.key() == "Enter" {
                                ev.prevent_default();
                                create();
                            }
                        }
                    />
                </label>
                <p class="caption">{inside}</p>
                <Show when=move || error.get().is_some()>
                    <p class="err" role="alert">{move || error.get()}</p>
                </Show>
                <div class="actions">
                    <button type="button" class="primary" disabled=move || saving.get() on:click=move |_| create()>
                        {move || if saving.get() { "Creating\u{2026}" } else { "Create folder" }}
                    </button>
                    <button
                        type="button"
                        class="secondary"
                        on:click=move |_| {
                            error.set(None);
                            open.set(false);
                        }
                    >
                        "Cancel"
                    </button>
                </div>
            </div>
        </Show>
    }
}

/// "New credential…" under the saved-credential picker: a password (or
/// ask every time) credential, saved and chosen without leaving the form.
/// Keys are added under Credentials (a key file needs the full editor).
#[component]
pub(crate) fn NewCredentialInline(chosen: RwSignal<String>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let open = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let username = RwSignal::new(String::new());
    let kind = RwSignal::new("password".to_string());
    let pw: NodeRef<html::Input> = NodeRef::new();
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let none_yet = move || {
        ctx.with_ws_tracked(credential_choices)
            .is_none_or(|c| c.is_empty())
    };
    let close = move || {
        error.set(None);
        name.set(String::new());
        username.set(String::new());
        if let Some(i) = pw.get_untracked() {
            i.set_value("");
        }
        open.set(false);
    };
    let create = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let Some(ws) = ctx.with_ws(|w| w.id()) else {
            return;
        };
        let draft = CredentialDraft {
            name: name.get_untracked(),
            username: username.get_untracked(),
            sign_in: kind_of(&kind.get_untracked()),
            password: pw.get_untracked().map(|i| i.value()).unwrap_or_default(),
            ..CredentialDraft::default()
        };
        let c: Credential = match draft.to_credential(None, ws) {
            Ok(c) => c,
            Err(errs) => return error.set(Some(errors_text(&errs, |e| e.message()))),
        };
        let id = c.id;
        saving.set(true);
        ctx.change(Change::Credential(Box::new(c)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    let _ = chosen.try_set(id.0.to_string());
                    if let Some(i) = pw.try_get_untracked().flatten() {
                        i.set_value("");
                    }
                    let _ = name.try_set(String::new());
                    let _ = username.try_set(String::new());
                    let _ = open.try_set(false);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not created: {e}.")));
                }
            }
        });
    };
    // Enter makes the credential, not the host or folder.
    let enter = move |ev: leptos::ev::KeyboardEvent| {
        if ev.key() == "Enter" {
            ev.prevent_default();
            create();
        }
    };
    view! {
        <Show
            when=move || open.get()
            fallback=move || view! {
                <Show when=none_yet>
                    <p class="caption">"No saved credentials yet."</p>
                </Show>
                <div class="actions">
                    <button type="button" class="ghost small" on:click=move |_| open.set(true)>
                        "+ New credential\u{2026}"
                    </button>
                </div>
            }
        >
            <div class="inline-new">
                <label>
                    "Credential name"
                    <input
                        type="text"
                        autocomplete="off"
                        prop:value=move || name.get()
                        on:input=move |ev| name.set(event_target_value(&ev))
                        on:keydown=enter
                    />
                </label>
                {segments(
                    "Signs in with",
                    kind,
                    || vec![
                        ("password".to_string(), "Password".to_string()),
                        ("ask".to_string(), "Ask each time".to_string()),
                    ],
                    &[],
                    None,
                    None,
                )}
                <div class="row2">
                    <label>
                        "Username"
                        <input
                            type="text"
                            autocomplete="off"
                            prop:value=move || username.get()
                            on:input=move |ev| username.set(event_target_value(&ev))
                            on:keydown=enter
                        />
                    </label>
                    <Show when=move || kind.get() == "password">
                        <label>
                            "Password"
                            <input type="password" autocomplete="new-password" node_ref=pw on:keydown=enter />
                        </label>
                    </Show>
                </div>
                <p class="caption">"For a private key, add the credential under Credentials."</p>
                <Show when=move || error.get().is_some()>
                    <p class="err" role="alert">{move || error.get()}</p>
                </Show>
                <div class="actions">
                    <button type="button" class="primary" disabled=move || saving.get() on:click=move |_| create()>
                        {move || if saving.get() { "Creating\u{2026}" } else { "Create credential" }}
                    </button>
                    <button type="button" class="secondary" on:click=move |_| close()>"Cancel"</button>
                </div>
            </div>
        </Show>
    }
}

#[component]
fn FolderEditor(id: Option<FolderId>, parent: Option<FolderId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Folder { id, parent };
    let Some((ws, base)) = ctx.with_ws(|w| (w.id(), id.and_then(|i| w.folder(i).cloned()))) else {
        return locked(me);
    };
    if id.is_some() && base.is_none() {
        return gone(me, "folder");
    }
    let folder_id = base.as_ref().map_or_else(FolderId::new, |b| b.id);
    let name = RwSignal::new(base.as_ref().map(|b| b.name.clone()).unwrap_or_default());
    let start_parent = base.as_ref().map_or(parent, |b| b.parent);
    let in_parent = RwSignal::new(start_parent.map(|f| f.0.to_string()).unwrap_or_default());
    let sort = RwSignal::new(
        match base.as_ref().map(|b| b.sort_mode) {
            Some(SortMode::Alphabetical) => "alpha",
            _ => "custom",
        }
        .to_string(),
    );
    let defaults = base
        .as_ref()
        .map(|b| b.defaults.clone())
        .unwrap_or_default();
    let settings = Form::new(&defaults);
    let about = crate::about::AboutForm::new(&defaults.about);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let section = RwSignal::new(crate::host_editor::first_section());
    let parent_now = Signal::derive(move || parse_id(&in_parent.get()).map(FolderId));
    let layer = Signal::derive(move || Layer::Folder {
        parent: parent_now.get(),
    });
    let inh = inheritance(ctx, layer, settings);
    let kind = Kind::Folder { parent: parent_now };
    let env = Env::new(ctx, kind, layer, settings);
    let props = Props {
        name,
        place: in_parent,
        sort,
        folder_id: Some(folder_id),
        ..Props::bare(env, settings, about, inh, error)
    };
    let save_base = base.clone();
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let n = name.get_untracked().trim().to_string();
        if n.is_empty() {
            return error.set(Some("Enter a name.".into()));
        }
        let mut d = match settings.build(&defaults, ws) {
            Ok(d) => d,
            Err(e) => return error.set(Some(e)),
        };
        d.about = about.build();
        let parent = parse_id(&in_parent.get_untracked()).map(FolderId);
        let order_key = match &save_base {
            Some(b) if b.parent == parent => b.order_key.clone(),
            _ => ctx
                .with_ws(|w| next_order_key(w, parent, true))
                .unwrap_or_else(OrderKey::first),
        };
        let f = Folder {
            id: folder_id,
            workspace: ws,
            parent,
            name: n,
            sort_mode: if sort.get_untracked() == "alpha" {
                SortMode::Alphabetical
            } else {
                SortMode::Custom
            },
            order_key,
            defaults: d,
        };
        if let Some(Err(e)) = ctx.with_ws(|w| check_folder_jump(w, &f)) {
            return error.set(Some(e));
        }
        // Hosts inside that follow the folder from now on.
        let inside = ctx
            .with_ws(|w| hosts_inside(w, folder_id))
            .unwrap_or_default();
        let followed = match BulkEdit::following(props.back.get_untracked()).apply(&inside) {
            Ok(h) => h,
            Err(e) => return error.set(Some(e)),
        };
        let changes = std::iter::once(Change::Folder(Box::new(f)))
            .chain(followed.into_iter().map(|h| Change::Host(Box::new(h))))
            .collect();
        saving.set(true);
        ctx.change_all(changes, move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    ctx.expanded.update(|e| {
                        e.insert(folder_id);
                    });
                    ctx.close(me);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
            }
        });
    };
    let left = base.as_ref().map(|b| {
        let n = b.name.clone();
        delete_button(move || {
            let (folders, hosts) = ctx
                .with_ws(|w| folder_contents(w, folder_id))
                .unwrap_or_default();
            ask_then(
                Ask::new(
                    "Delete folder?",
                    &delete_folder_text(&n, folders, hosts),
                    "Delete",
                    true,
                ),
                move || {
                    ctx.change(Change::DeleteFolder(ws, folder_id), move |r| match r {
                        Ok(()) => ctx.close(me),
                        Err(e) => {
                            let _ = error.try_set(Some(format!("Not deleted: {e}.")));
                        }
                    })
                },
            )
        })
    });
    let existing = base.is_some();
    let title = base
        .as_ref()
        .map_or_else(|| "New folder".to_string(), |b| b.name.clone());
    let subtitle = Signal::derive(move || {
        let at = place(ctx, parent_now.get());
        if existing {
            format!("Folder settings \u{b7} in {at}")
        } else {
            format!("in {at}")
        }
    });
    let body = view! { <div class="he-body">{editor_body(props, section, false)}</div> };
    modal(Parts {
        title: Signal::derive(move || title.clone()),
        subtitle: Some(subtitle),
        tabs: None,
        actions: None,
        width: 900,
        class: "folder-editor host-editor",
        body: body.into_any(),
        error: Some(error),
        left,
        save: Some((
            Signal::derive(move || {
                if saving.get() {
                    "Saving\u{2026}".to_string()
                } else if existing {
                    "Save".to_string()
                } else {
                    "Create folder".to_string()
                }
            }),
            saving.into(),
        )),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}

#[component]
fn CredentialEditor(id: Option<CredentialId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Credential(id);
    let Some((ws, base)) = ctx.with_ws(|w| {
        (
            w.id(),
            id.and_then(|i| w.credentials.iter().find(|c| c.id == i).cloned()),
        )
    }) else {
        return locked(me);
    };
    if id.is_some() && base.is_none() {
        return gone(me, "credential");
    }
    let start = base
        .as_ref()
        .map(CredentialDraft::from_credential)
        .unwrap_or_default();
    let name = RwSignal::new(start.name.clone());
    let username = RwSignal::new(start.username.clone());
    let domain = RwSignal::new(start.domain.clone());
    let kind = RwSignal::new(kind_value(start.sign_in).to_string());
    let pw: NodeRef<html::Input> = NodeRef::new();
    let key: NodeRef<html::Textarea> = NodeRef::new();
    let pass: NodeRef<html::Input> = NodeRef::new();
    let key_note = RwSignal::new(None::<String>);
    let notes = RwSignal::new(start.notes.clone());
    // A key made here, not shown: its type and the pair, until saved.
    let generated = RwSignal::new(None::<(KeyType, GeneratedKey)>);
    let generating = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let keeps = |k: SignInKind| {
        let d = CredentialDraft {
            sign_in: k,
            ..CredentialDraft::default()
        };
        d.keeps_secret(base.as_ref())
    };
    let keeps_pw = keeps(SignInKind::Password);
    let keeps_key = keeps(SignInKind::Key);
    let is_agent = matches!(start.sign_in, SignInKind::Agent);
    let usage = id.and_then(|i| {
        ctx.with_ws(|w| credential_rows(w).into_iter().find(|r| r.id == i))
            .flatten()
    });
    let save_base = base.clone();
    let save_start = start.clone();
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        if generating.get_untracked() {
            return;
        }
        error.set(None);
        let sign_in = kind_of(&kind.get_untracked());
        let made = generated
            .get_untracked()
            .filter(|_| sign_in == SignInKind::Key);
        let draft = CredentialDraft {
            name: name.get_untracked(),
            username: username.get_untracked(),
            domain: domain.get_untracked(),
            sign_in,
            password: pw.get_untracked().map(|i| i.value()).unwrap_or_default(),
            private_key: match made {
                Some((_, g)) => g.private_key,
                None => key.get_untracked().map(|t| t.value()).unwrap_or_default(),
            },
            notes: notes.get_untracked(),
            key_passphrase: pass.get_untracked().map(|i| i.value()).unwrap_or_default(),
            ..save_start.clone()
        };
        let c: Credential = match draft.to_credential(save_base.as_ref(), ws) {
            Ok(c) => c,
            Err(errs) => return error.set(Some(errors_text(&errs, |e| e.message()))),
        };
        saving.set(true);
        ctx.change(Change::Credential(Box::new(c)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    // The editor may be gone by now: its fields with it.
                    for i in [pw.try_get_untracked(), pass.try_get_untracked()]
                        .into_iter()
                        .flatten()
                        .flatten()
                    {
                        i.set_value("");
                    }
                    if let Some(t) = key.try_get_untracked().flatten() {
                        t.set_value("");
                    }
                    let _ = generated.try_set(None);
                    ctx.close(me);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
            }
        });
    };
    let load_key = move |ev: leptos::ev::Event| {
        let Some(input) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        let Some(file) = input.files().and_then(|f| f.get(0)) else {
            return;
        };
        input.set_value("");
        leptos::task::spawn_local(async move {
            match browser::read_text_file(&file).await {
                Ok(text) => {
                    let _ = key_note.try_set(Some(private_key_label(&text)));
                    let _ = generated.try_set(None);
                    // Gone meanwhile with its editor: dropped.
                    if let Some(t) = key.try_get_untracked().flatten() {
                        t.set_value(&text);
                    }
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    let paste_key = move |_| {
        leptos::task::spawn_local(async move {
            match browser::read_clipboard().await {
                Ok(text) => {
                    let _ = key_note.try_set(Some(private_key_label(&text)));
                    let _ = generated.try_set(None);
                    if let Some(t) = key.try_get_untracked().flatten() {
                        t.set_value(&text);
                    }
                }
                Err(e) => {
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    // The web makes Ed25519 keys only (RSA 4096 would freeze the tab for
    // seconds; the desktop and phone apps offer it). The button says
    // "Generating\u{2026}" and a tick passes first so that is painted.
    let generate = move |_| {
        if generating.get_untracked() {
            return;
        }
        let kt = KeyType::Ed25519;
        let pass_text = pass.get_untracked().map(|i| i.value()).unwrap_or_default();
        let who = username.get_untracked();
        let who = if who.trim().is_empty() {
            name.get_untracked()
        } else {
            who
        };
        let who = who.trim().replace(char::is_whitespace, "_");
        let comment = format!("{}@opnterm", if who.is_empty() { "key" } else { &who });
        error.set(None);
        generating.set(true);
        leptos::task::spawn_local(async move {
            browser::sleep_ms(60).await;
            let made = generate_key(kt, &comment, Some(pass_text.as_str()));
            let _ = generating.try_set(false);
            match made {
                Ok(g) => {
                    if let Some(t) = key.try_get_untracked().flatten() {
                        t.set_value("");
                    }
                    let _ = key_note.try_set(None);
                    let _ = generated.try_set(Some((kt, g)));
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Could not generate a key: {e}.")));
                }
            }
        });
    };
    let left = base.as_ref().map(|b| {
        let n = b.name.clone();
        let (used_by, hosts) = usage
            .as_ref()
            .map_or((String::new(), 0), |u| (u.used_by.clone(), u.hosts));
        let cid = b.id;
        delete_button(move || {
            ask_then(
                Ask::new(
                    "Delete credential?",
                    &delete_credential_text(&n, &used_by, hosts),
                    "Delete",
                    true,
                ),
                move || {
                    ctx.change(Change::Delete(ws, cid.0), move |r| match r {
                        Ok(()) => ctx.close(me),
                        Err(e) => {
                            let _ = error.try_set(Some(format!("Not deleted: {e}.")));
                        }
                    })
                },
            )
        })
    });
    let existing = base.is_some();
    let kinds = move || {
        let mut v = vec![
            ("password".to_string(), "Password".to_string()),
            ("key".to_string(), "Key".to_string()),
            ("ask".to_string(), "Ask each time".to_string()),
        ];
        if is_agent {
            v.push(("agent".to_string(), "SSH agent".to_string()));
        }
        v
    };
    let body = view! {
        <label>
            "Name"
            <input
                type="text"
                required
                autocomplete="off"
                prop:value=move || name.get()
                on:input=move |ev| name.set(event_target_value(&ev))
            />
        </label>
        <div class="row2">
            <label>
                "Username"
                <input
                    type="text"
                    class="mono-input"
                    autocomplete="off"
                    spellcheck="false"
                    prop:value=move || username.get()
                    on:input=move |ev| username.set(event_target_value(&ev))
                />
            </label>
            <label>
                "Domain"
                <input
                    type="text"
                    class="mono-input"
                    autocomplete="off"
                    placeholder="Optional"
                    prop:value=move || domain.get()
                    on:input=move |ev| domain.set(event_target_value(&ev))
                />
            </label>
        </div>
        {segments("Signs in with", kind, kinds, &[], None, None)}
        <Show when=move || kind.get() == "password">
            <label>
                "Password"
                <input
                    type="password"
                    autocomplete="new-password"
                    node_ref=pw
                    placeholder=if keeps_pw { "Leave empty to keep the saved one" } else { "Password" }
                />
            </label>
        </Show>
        <Show when=move || kind.get() == "key">
            <label>
                "Private key"
                <textarea
                    class="mono"
                    rows="5"
                    spellcheck="false"
                    autocomplete="off"
                    node_ref=key
                    placeholder=if keeps_key {
                        "A key is saved. Paste or load another to replace it."
                    } else {
                        "-----BEGIN OPENSSH PRIVATE KEY-----"
                    }
                    on:input=move |ev| {
                        let t = event_target_value(&ev);
                        key_note.set((!t.trim().is_empty()).then(|| private_key_label(&t)));
                        generated.set(None);
                    }
                ></textarea>
            </label>
            <div class="key-tools">
                <button type="button" class="secondary" id="paste-key" on:click=paste_key>
                    "Paste from clipboard"
                </button>
                <label class="file">
                    "Or load it from a file"
                    <input type="file" on:change=load_key />
                </label>
            </div>
            <Show when=move || key_note.get().is_some()>
                <p class="caption key-note">{move || key_note.get()}</p>
            </Show>
            <div class="gen-key">
                <button
                    type="button"
                    class="secondary"
                    id="generate-key"
                    prop:disabled=move || generating.get()
                    on:click=generate
                >
                    {move || if generating.get() { "Generating\u{2026}" } else { "Generate new key" }}
                </button>
            </div>
            <Show when=move || generated.with(Option::is_some)>
                <p class="caption key-note generated">
                    {move || {
                        generated
                            .with(|g| {
                                g.as_ref()
                                    .map(|(kt, g)| {
                                        let word = if *kt == KeyType::Rsa4096 { "RSA" } else { "ED25519" };
                                        format!("\u{2713} {word} {} created", g.fingerprint)
                                    })
                            })
                    }}
                </p>
                <p class="caption">
                    "Generated on this device. Copy the public key or install it on hosts afterwards."
                </p>
            </Show>
            <label>
                "Passphrase"
                <input
                    type="password"
                    autocomplete="off"
                    node_ref=pass
                    placeholder=if keeps_key { "Leave empty to keep the saved one" } else { "If it has one" }
                    on:input=move |_| {
                        if generated.with_untracked(Option::is_some) {
                            generated.set(None);
                            error.set(Some(
                                "The passphrase changed, so the generated key was dropped. \
                                 Generate it again."
                                    .into(),
                            ));
                        }
                    }
                />
            </label>
            <p class="caption">
                "The private key is never shown, exported plain, or sent to the server unencrypted."
            </p>
        </Show>
        <Show when=move || kind.get() == "agent">
            <p class="caption">"The SSH agent is on the computer running the app; the browser cannot use it."</p>
        </Show>
        <label>
            "Notes"
            <textarea
                rows="3"
                autocomplete="off"
                prop:value=move || notes.get()
                on:input=move |ev| notes.set(event_target_value(&ev))
            ></textarea>
        </label>
        <p class="caption">"Saved passwords and keys are encrypted in this browser before they are sent."</p>
    };
    modal(Parts {
        title: Signal::derive(move || {
            if existing {
                "Edit credential".to_string()
            } else {
                "New credential".to_string()
            }
        }),
        subtitle: usage.map(|u| {
            let t = format!("Used by: {}", u.used_by);
            Signal::derive(move || t.clone())
        }),
        tabs: None,
        actions: None,
        width: 520,
        class: "credential-editor",
        body: body.into_any(),
        error: Some(error),
        left,
        save: Some((
            Signal::derive(move || {
                if saving.get() {
                    "Saving\u{2026}".to_string()
                } else {
                    "Save".to_string()
                }
            }),
            saving.into(),
        )),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}

thread_local! {
    /// What a new snippet starts with: (name, text, hosts), from the
    /// command history's "Add to snippets" (#105).
    static SNIPPET_DRAFT: std::cell::RefCell<Option<(String, String, Vec<HostId>)>> =
        const { std::cell::RefCell::new(None) };
}

/// Opens the snippet editor for a new snippet in `ws`, filled in.
pub(crate) fn new_snippet_with(
    ctx: Ctx,
    ws: WorkspaceId,
    name: String,
    text: String,
    hosts: Vec<HostId>,
) {
    SNIPPET_DRAFT.with(|d| *d.borrow_mut() = Some((name, text, hosts)));
    ctx.workspace.set(Some(ws));
    ctx.open(Dialog::Snippet(None));
}

#[component]
fn SnippetEditor(id: Option<SnippetId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Snippet(id);
    let Some((ws, base)) = ctx.with_ws(|w| {
        (
            w.id(),
            id.and_then(|i| w.snippets.iter().find(|s| s.id == i).cloned()),
        )
    }) else {
        return locked(me);
    };
    if id.is_some() && base.is_none() {
        return gone(me, "snippet");
    }
    let snippet_id = base.as_ref().map_or_else(SnippetId::new, |b| b.id);
    let draft = if id.is_none() {
        SNIPPET_DRAFT.with(|d| d.borrow_mut().take())
    } else {
        None
    };
    let (draft_name, draft_text, draft_hosts) = draft.unwrap_or_default();
    let name = RwSignal::new(base.as_ref().map_or(draft_name, |b| b.name.clone()));
    let body_text = RwSignal::new(base.as_ref().map_or(draft_text, |b| b.body.clone()));
    let show_for = RwSignal::new(
        base.as_ref()
            .and_then(|b| b.profile.clone())
            .unwrap_or_default(),
    );
    let kept = base
        .as_ref()
        .and_then(|b| b.profile.clone())
        .filter(|p| look::profile_name(p).is_none());
    let show_for_options = move || {
        let mut v = vec![(String::new(), "Any device".to_string())];
        v.extend(look::profile_choices());
        if let Some(k) = &kept {
            v.push((k.clone(), format!("{k} (made in the apps)")));
        }
        v
    };
    // Only for these hosts (#103); empty: every host.
    let hosts = RwSignal::new(base.as_ref().map_or(draft_hosts, |b| b.hosts.clone()));
    let save_output = RwSignal::new(base.as_ref().is_some_and(|b| b.save_output));
    // The folder it is listed in (#109); empty: none.
    let folder = RwSignal::new(base.as_ref().map(|b| b.folder.clone()).unwrap_or_default());
    let folder_options = move || {
        ctx.rev.track();
        let names = ctx
            .with_ws(|w| {
                opnterm_web_core::core::snippets::folder_names(
                    w.snippets.iter().map(|s| s.folder.as_str()),
                )
            })
            .unwrap_or_default();
        names
            .into_iter()
            .map(|n| view! { <option value=n></option> })
            .collect_view()
    };
    let ws_hosts = move || {
        ctx.rev.track();
        let mut v: Vec<(HostId, String)> = ctx
            .with_ws(|w| w.hosts.iter().map(|h| (h.id, h.name.clone())).collect())
            .unwrap_or_default();
        v.sort_by_key(|(_, n)| n.to_lowercase());
        v
    };
    let host_chips = move || {
        let names = ws_hosts();
        hosts
            .get()
            .into_iter()
            .map(|id| {
                let name = names
                    .iter()
                    .find(|(h, _)| *h == id)
                    .map_or_else(|| "a deleted host".to_string(), |(_, n)| n.clone());
                view! {
                    <span class="chip">
                        {name.clone()}
                        <button
                            type="button"
                            class="chip-x"
                            aria-label=format!("Remove {name}")
                            on:click=move |_| hosts.update(|v| v.retain(|h| *h != id))
                        >
                            "\u{d7}"
                        </button>
                    </span>
                }
            })
            .collect_view()
    };
    let host_options = move || {
        let chosen = hosts.get();
        ws_hosts()
            .into_iter()
            .filter(|(id, _)| !chosen.contains(id))
            .map(|(id, n)| view! { <option value=id.0.to_string()>{n}</option> })
            .collect_view()
    };
    let asks = move || {
        let vars = opnterm_web_core::core::snippets::placeholders(&body_text.get());
        if vars.is_empty() {
            "Write {name} where a value should be asked for when sending, e.g. int {port}."
                .to_string()
        } else {
            format!("Asks for: {}", vars.join(", "))
        }
    };
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let save_base = base.clone();
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let n = name.get_untracked().trim().to_string();
        let b = body_text.get_untracked();
        if n.is_empty() {
            return error.set(Some("Enter a name.".into()));
        }
        if b.trim().is_empty() {
            return error.set(Some("Enter the commands to send.".into()));
        }
        let s = Snippet {
            save_output: save_output.get_untracked(),
            hosts: hosts.get_untracked(),
            id: snippet_id,
            workspace: ws,
            name: n,
            body: b,
            profile: Some(show_for.get_untracked()).filter(|p| !p.is_empty()),
            order_key: save_base.as_ref().map_or_else(
                || {
                    ctx.with_ws(next_snippet_key)
                        .unwrap_or_else(OrderKey::first)
                },
                |s| s.order_key.clone(),
            ),
            folder: opnterm_web_core::core::snippets::clean_folder(&folder.get_untracked()),
        };
        saving.set(true);
        ctx.change(Change::Snippet(Box::new(s)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => ctx.close(me),
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
            }
        });
    };
    let left = base.as_ref().map(|b| {
        let n = b.name.clone();
        delete_button(move || {
            ask_then(
                Ask::new(
                    "Delete snippet?",
                    &delete_text("snippet", &n),
                    "Delete",
                    true,
                ),
                move || {
                    ctx.change(Change::Delete(ws, snippet_id.0), move |r| match r {
                        Ok(()) => ctx.close(me),
                        Err(e) => {
                            let _ = error.try_set(Some(format!("Not deleted: {e}.")));
                        }
                    })
                },
            )
        })
    });
    let existing = base.is_some();
    let body = view! {
        <label>
            "Name"
            <input
                type="text"
                required
                autocomplete="off"
                placeholder="Interface status"
                prop:value=move || name.get()
                on:input=move |ev| name.set(event_target_value(&ev))
            />
        </label>
        <label>
            "Commands"
            <textarea
                class="mono"
                rows="6"
                spellcheck="false"
                prop:value=move || body_text.get()
                on:input=move |ev| body_text.set(event_target_value(&ev))
            ></textarea>
        </label>
        <p class="caption">{asks}</p>
        <label>
            "Folder"
            <input
                type="text"
                id="snippet-folder"
                autocomplete="off"
                list="snippet-folders"
                placeholder="None"
                prop:value=move || folder.get()
                on:input=move |ev| folder.set(event_target_value(&ev))
            />
            <datalist id="snippet-folders">{folder_options}</datalist>
        </label>
        <p class="caption">"Snippets are listed by folder. Pick one or type a new name; empty: no folder."</p>
        {choice("Show for", show_for, show_for_options)}
        <p class="caption">
            "\u{201c}Show for\u{201d} limits a snippet to terminals highlighted as that device type."
        </p>
        <label>
            "For hosts"
            <div class="chips">
                {move || hosts.with(Vec::is_empty).then_some(view! { <span class="chip">"Every host"</span> })}
                {host_chips}
            </div>
            <select
                aria-label="Add a host"
                prop:value=""
                on:change=move |ev| {
                    let v = event_target_value(&ev);
                    if let Ok(u) = uuid::Uuid::parse_str(&v) {
                        hosts.update(|h| {
                            if !h.contains(&HostId(u)) {
                                h.push(HostId(u));
                            }
                        });
                    }
                }
            >
                <option value="">"Add a host\u{2026}"</option>
                {host_options}
            </select>
        </label>
        <p class="caption">"Offered only in these hosts\u{2019} terminals. None: every host."</p>
        <label class="check">
            <input
                type="checkbox"
                id="snippet-save-output"
                prop:checked=move || save_output.get()
                on:change=move |ev| save_output.set(event_target_checked(&ev))
            />
            "Save output by default (Send saves what it prints to a file)"
        </label>
    };
    modal(Parts {
        title: Signal::derive(move || {
            if existing {
                "Edit snippet".to_string()
            } else {
                "New snippet".to_string()
            }
        }),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 560,
        class: "snippet-editor",
        body: body.into_any(),
        error: Some(error),
        left,
        save: Some((
            Signal::derive(move || {
                if saving.get() {
                    "Saving\u{2026}".to_string()
                } else {
                    "Save".to_string()
                }
            }),
            saving.into(),
        )),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}

/// Rename… from a host's or folder's menu, Rename… in Workspace settings,
/// and Add workspace…: the apps' name dialog.
#[component]
fn Rename(what: Renaming) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Rename(what);
    let (title, current) = match what {
        Renaming::Host(ws, h) => (
            "Rename host",
            ctx.with_workspace(ws, |w| w.host(h).map(|h| h.name.clone()))
                .flatten(),
        ),
        Renaming::Folder(ws, f) => (
            "Rename folder",
            ctx.with_workspace(ws, |w| w.folder(f).map(|f| f.name.clone()))
                .flatten(),
        ),
        Renaming::Workspace(ws) => (
            "Rename workspace",
            ctx.with_workspace(ws, |w| w.name().to_string()),
        ),
        Renaming::Tab(id) => (
            "Rename tab",
            untrack(|| {
                let t = ctx.terms.tabs.get().into_iter().find(|t| t.id == id)?;
                Some(ctx.terms.label(&t))
            }),
        ),
        Renaming::NewWorkspace => ("New workspace", Some(String::new())),
    };
    let Some(current) = current else {
        return gone(
            me,
            match what {
                Renaming::Host(..) => "host",
                Renaming::Folder(..) => "folder",
                Renaming::Tab(_) => "tab",
                _ => "workspace",
            },
        );
    };
    // The new workspace's id, to open it once made.
    let new_id = WorkspaceId::new();
    let name = RwSignal::new(current);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        let n = name.get_untracked().trim().to_string();
        if let Renaming::Tab(id) = what {
            // Its own name again when empty.
            let tab = ctx
                .terms
                .tabs
                .get_untracked()
                .into_iter()
                .find(|t| t.id == id);
            if tab.is_some_and(|t| untrack(|| ctx.terms.label(&t)) != n) {
                ctx.terms.rename(id, &n);
            }
            ctx.close(me);
            ctx.terms.focus_active();
            return;
        }
        if n.is_empty() {
            return error.set(Some("Enter a name.".into()));
        }
        let change = match what {
            Renaming::Host(ws, h) => ctx
                .with_workspace(ws, |w| w.host(h).cloned())
                .flatten()
                .map(|mut h| {
                    h.name = n;
                    Change::Host(Box::new(h))
                }),
            Renaming::Folder(ws, f) => ctx
                .with_workspace(ws, |w| w.folder(f).cloned())
                .flatten()
                .map(|mut f| {
                    f.name = n;
                    Change::Folder(Box::new(f))
                }),
            Renaming::Workspace(ws) => ctx
                .with_workspace(ws, |_| ())
                .map(|()| Change::RenameWorkspace(ws, n)),
            Renaming::Tab(_) => None,
            Renaming::NewWorkspace => Some(Change::NewWorkspace(new_id, n)),
        };
        let Some(change) = change else {
            return error.set(Some("It was deleted meanwhile.".into()));
        };
        saving.set(true);
        ctx.change(change, move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    ctx.close(me);
                    if what == Renaming::NewWorkspace {
                        ctx.workspace.set(Some(new_id));
                    }
                }
                Err(e) => {
                    let verb = if what == Renaming::NewWorkspace {
                        "Not made"
                    } else {
                        "Not renamed"
                    };
                    let _ = error.try_set(Some(format!("{verb}: {e}.")));
                }
            }
        });
    };
    let body = view! {
        <label>
            "Name"
            <input
                type="text"
                required=!matches!(what, Renaming::Tab(_))
                autocomplete="off"
                prop:value=move || name.get()
                on:input=move |ev| name.set(event_target_value(&ev))
            />
        </label>
    };
    modal(Parts {
        title: Signal::derive(move || title.to_string()),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 420,
        class: "rename",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((
            Signal::derive(move || {
                if what == Renaming::NewWorkspace {
                    "Create"
                } else {
                    "Rename"
                }
                .to_string()
            }),
            saving.into(),
        )),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}

/// Settings, Workspaces: the shown workspace's name (rename, delete), the
/// server's sessions key, and the conflict notices.
#[component]
pub(crate) fn WorkspaceSection() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    // Built again for another workspace (not for every change in this one).
    let ws = Memo::new(move |_| ctx.workspace_id());
    move || match ws.get() {
        Some(ws) => view! { <WorkspaceDetails ws=ws /> }.into_any(),
        None => view! { <p class="muted">"No workspace is open."</p> }.into_any(),
    }
}

/// Settings, Host defaults: the shown workspace's defaults, which every
/// folder and host inherits unless it sets its own. The host editor's rows
/// that folders and hosts can inherit, saved to the
/// workspace record with their own button, or on leaving the page.
#[component]
pub(crate) fn HostDefaults() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let ws = Memo::new(move |_| ctx.workspace_id());
    move || match ws.get() {
        Some(ws) => view! { <DefaultsFor ws=ws /> }.into_any(),
        None => view! { <p class="muted">"No workspace is open."</p> }.into_any(),
    }
}

/// Whose defaults: every host's, or those of one device type. Another choice
/// saves the shown ones first, and stays when they can't be saved.
#[component]
fn DefaultsFor(ws: WorkspaceId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let unsaved = use_context::<crate::settings::Unsaved>();
    let kind = RwSignal::new(None::<String>);
    let kinds = Memo::new(move |_| {
        ctx.rev.track();
        ctx.with_workspace(ws, |w| {
            kind_choices(
                opnterm_web_core::look::profile_choices(),
                &w.workspace_ref().defaults,
            )
        })
        .unwrap_or_default()
    });
    let name = move || {
        let k = kind.get()?;
        kinds.with(|l| l.iter().find(|(key, _)| *key == k).map(|(_, n)| n.clone()))
    };
    let options = move || {
        std::iter::once((String::new(), EVERY_HOST.to_string()))
            .chain(kinds.get())
            .map(|(key, name)| {
                let on = kind.get().unwrap_or_default() == key;
                view! { <option value=key selected=on>{name}</option> }
            })
            .collect_view()
    };
    view! {
        <div class="defaults-for">
            <label>
                {DEFAULTS_FOR}
                <select
                    prop:value=move || kind.get().unwrap_or_default()
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        if unsaved.is_none_or(|u| u.save()) {
                            kind.set((!v.is_empty()).then_some(v));
                        } else {
                            kind.notify();
                        }
                    }
                >
                    {options}
                </select>
            </label>
            <p class="caption">{move || defaults_for_text(name().as_deref())}</p>
        </div>
        {move || view! { <WorkspaceDefaults ws=ws kind=kind.get() /> }}
    }
}

#[component]
fn WorkspaceDefaults(ws: WorkspaceId, kind: Option<String>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let Some((name, defaults)) = untrack(|| {
        ctx.with_workspace(ws, |w| {
            (
                w.name().to_string(),
                defaults_for(&w.workspace_ref().defaults, kind.as_deref()),
            )
        })
    }) else {
        return view! { <p class="muted">"The vault is locked."</p> }.into_any();
    };
    let settings = Form::new(&defaults);
    let about = crate::about::AboutForm::new(&defaults.about);
    let defaults = StoredValue::new(defaults);
    let error = RwSignal::new(None::<String>);
    let saved = RwSignal::new(false);
    let saving = RwSignal::new(false);
    let (at, editing) = match kind {
        Some(_) => (Layer::Kind, Kind::DeviceType),
        None => (Layer::Workspace, Kind::Workspace),
    };
    let kind = StoredValue::new(kind);
    let layer = Signal::derive(move || at);
    let inh = inheritance(ctx, layer, settings);
    let env = Env::new(ctx, editing, layer, settings);
    // The first section, or the one holding the row a search hit asked for.
    let section = RwSignal::new(
        untrack(|| ctx.settings_row.get())
            .as_deref()
            .and_then(|k| k.strip_prefix("host-defaults."))
            .and_then(row_section)
            .unwrap_or(Section::Basics),
    );
    // What was sent and not yet answered, so leaving right after a save
    // does not send it twice.
    let pending = StoredValue::new(None::<opnterm_web_core::core::model::HostSettings>);
    // Saves the form; `always`: even when nothing changed (the Save
    // button). False when the form can't be saved (the error shows).
    let commit = move |always: bool| -> bool {
        let d = match defaults.with_value(|old| settings.build(old, ws)) {
            Ok(d) => d,
            Err(e) => {
                error.set(Some(e));
                return false;
            }
        };
        if !always
            && (defaults.with_value(|old| *old == d)
                || pending.with_value(|p| p.as_ref() == Some(&d)))
        {
            return true;
        }
        error.set(None);
        saved.set(false);
        saving.set(true);
        pending.set_value(Some(d.clone()));
        let kept = d.clone();
        let change = Change::DefaultsFor(ws, kind.get_value(), Box::new(d));
        ctx.change(change, move |r| {
            let _ = saving.try_set(false);
            let _ = pending.try_set_value(None);
            match r {
                Ok(()) => {
                    let _ = defaults.try_update_value(|d| *d = kept);
                    let _ = saved.try_set(true);
                }
                Err(e) => {
                    let msg = format!("The workspace settings were not saved: {e}.");
                    // Settings may be closed by now: say it in the window.
                    if let Some(msg) = error.try_set(Some(msg)) {
                        ctx.error.set(msg);
                    }
                }
            }
        });
        true
    };
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if !saving.get_untracked() {
            commit(true);
        }
    };
    // Leaving the page (the menu, a search hit, another tab) saves what was
    // changed here (#80): the page asks first and stays when it can't be
    // saved; and when this form is torn down, whatever way, it saves too.
    if let Some(unsaved) = use_context::<crate::settings::Unsaved>() {
        unsaved.register(move || commit(false));
        on_cleanup(move || {
            // Torn down in some way the guard did not catch: say so when
            // the form was not valid, rather than losing it silently.
            if !commit(false)
                && let Some(Some(e)) = error.try_get_untracked()
            {
                ctx.error.set(Some(format!("Host defaults not saved: {e}")));
            }
            unsaved.clear();
        });
    }
    let props = Props::bare(env, settings, about, inh, error);
    view! {
        <form class="ws-defaults" on:submit=save>
            <p class="caption">{format!("For the workspace {name}.")}</p>
            {editor_body(props, section, true)}
            <Show when=move || error.get().is_some()>
                <p class="err" role="alert">{move || error.get()}</p>
            </Show>
            <div class="actions">
                <button type="submit" class="primary" disabled=move || saving.get()>
                    {move || if saving.get() { "Saving\u{2026}" } else { "Save" }}
                </button>
                <Show when=move || saved.get()>
                    <span class="ok" role="status">"Saved."</span>
                </Show>
            </div>
        </form>
    }
    .into_any()
}

/// The section of the Host defaults page that holds the row `rest` (a row id,
/// lowercased, from a search key).
fn row_section(rest: &str) -> Option<Section> {
    opnterm_web_core::settings_page::host_defaults_sections()
        .into_iter()
        .find(|(_, rows)| rows.iter().any(|r| format!("{r:?}").to_lowercase() == rest))
        .and_then(|(name, _)| Section::ALL.into_iter().find(|s| s.label() == name))
}

/// The shown workspace's name (Rename, Delete), the server's sessions key
/// and the conflicts, on the Workspaces page.
#[component]
fn WorkspaceDetails(ws: WorkspaceId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let error = RwSignal::new(None::<String>);
    let notices = move || {
        ctx.with_vault(|v| {
            v.notices
                .iter()
                .filter(|n| n.workspace == ws)
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    let act = move |c: Change| {
        ctx.change(c, move |r| {
            if let Err(e) = r {
                let _ = error.try_set(Some(e));
            }
        })
    };
    view! {
        <Show when=move || error.get().is_some()>
            <p class="err" role="alert">{move || error.get()}</p>
        </Show>
        <div class="field-group workspace-name-group">
            <span class="caption-head">"Workspace"</span>
            <p>
                <strong class="ws-settings-name">
                    {move || ctx.with_workspace(ws, |w| w.name().to_string()).unwrap_or_default()}
                </strong>
            </p>
            <p class="caption">
                {move || ctx.with_vault(|v| match v.shared_mark(ws) {
                    Some(m) => format!("Shared; you are {}.", m.role.label()),
                    None => NOT_SHARED.to_string(),
                })}
            </p>
            <div class="actions">
                <Show when=move || !server_only(ws)>
                    <button
                        type="button"
                        class="secondary"
                        id="workspace-members"
                        on:click=move |_| ctx.open(Dialog::Members(ws))
                    >
                        "Members\u{2026}"
                    </button>
                </Show>
                <Show when=move || ctx.with_vault(|v| v.can_edit(ws)) == Some(true)>
                <button
                    type="button"
                    class="secondary"
                    id="rename-workspace"
                    on:click=move |_| ctx.open(Dialog::Rename(Renaming::Workspace(ws)))
                >
                    "Rename\u{2026}"
                </button>
                </Show>
                // A shared one is deleted in Members, for everyone.
                <Show when=move || ctx.with_vault(|v| v.shared_mark(ws).is_none()) == Some(true)>
                    <button
                        type="button"
                        class="secondary danger"
                        id="delete-workspace"
                        on:click=move |_| crate::frame::delete_workspace(ctx, ws)
                    >
                        "Delete workspace\u{2026}"
                    </button>
                </Show>
            </div>
        </div>
        <SessionsKey />
        <div class="field-group conflicts-group">
            <span class="caption-head">{move || format!("Conflicts ({})", notices().len())}</span>
            <Show
                when=move || !notices().is_empty()
                fallback=|| view! { <p class="muted">"No conflicts."</p> }
            >
                <p class="caption">
                    "Both devices changed the same thing; the later change was kept. Restore puts \
                     this version back."
                </p>
                <ul class="notices">
                    {move || {
                        notices()
                            .into_iter()
                            .map(|n| {
                                let id = n.id;
                                let reason = n.notice.reason;
                                view! {
                                    <li>
                                        <div>
                                            <strong>{n.notice.label.clone()}</strong>
                                            <span class="caption">
                                                {format!(
                                                    " {} \u{b7} {}",
                                                    conflict_reason_text(reason),
                                                    browser::local_time(n.notice.at),
                                                )}
                                            </span>
                                        </div>
                                        <div class="actions">
                                            <button type="button" class="secondary" on:click=move |_| act(Change::Restore(id))>
                                                {restore_label(reason)}
                                            </button>
                                            <button type="button" class="secondary" on:click=move |_| act(Change::Dismiss(id))>
                                                "Dismiss"
                                            </button>
                                        </div>
                                    </li>
                                }
                            })
                            .collect_view()
                    }}
                </ul>
            </Show>
        </div>
    }
    .into_any()
}

/// The server's sessions key: its fingerprint, pinned in this browser the
/// first time, and a warning (with "Trust the new key") when it changed.
#[component]
fn SessionsKey() -> impl IntoView {
    use opnterm_web_core::account::{check_sessions_key, trust_sessions_key};
    use opnterm_web_core::sync::pin::SessionsKeyView;
    let ctx = expect_context::<Ctx>();
    let state = RwSignal::new(None::<Result<Option<SessionsKeyView>, String>>);
    let load = move || {
        let Some(shared) = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared())) else {
            return;
        };
        leptos::task::spawn_local(async move {
            let r = check_sessions_key(&crate::app::client(), &shared).await;
            let _ = state.try_set(Some(r));
        });
    };
    load();
    let trust = move |key: [u8; 32]| {
        let fp = opnterm_web_core::sync::pin::fingerprint(&key);
        let Some(user) = ctx.account.with_value(|a| a.as_ref().map(|a| a.user().id)) else {
            return;
        };
        ask_then(
            Ask::new(
                "Trust the new server key?",
                &format!(
                    "The server now shows {fp}. Trust it if the server was installed anew or its \
                     key was replaced. If not, someone else may be answering in its place: they \
                     could open your server workspaces."
                ),
                "Trust",
                true,
            ),
            move || {
                leptos::task::spawn_local(async move {
                    trust_sessions_key(user, &key).await;
                    load();
                })
            },
        );
    };
    move || match state.get() {
        None | Some(Ok(None)) => ().into_any(),
        Some(Err(e)) => view! {
            <div class="field-group">
                <span class="caption-head">"Server key"</span>
                <p class="err small">{e}</p>
            </div>
        }
        .into_any(),
        Some(Ok(Some(v))) => {
            let changed = v.trust;
            view! {
                <div class="field-group">
                    <span class="caption-head">{v.label}</span>
                    {v.fingerprint.map(|fp| view! { <p class="mono small">{fp}</p> })}
                    <p class=if changed.is_some() { "err small" } else { "caption" }>{v.note}</p>
                    {changed.map(|key| view! {
                        <div class="actions">
                            <button type="button" class="secondary" on:click=move |_| trust(key)>
                                "Trust the new key\u{2026}"
                            </button>
                        </div>
                    })}
                </div>
            }
            .into_any()
        }
    }
}
