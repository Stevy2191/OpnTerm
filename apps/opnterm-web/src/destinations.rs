// SPDX-License-Identifier: GPL-3.0-or-later
//! Backup destinations (#21) on the page: Settings' list of the
//! workspace's destinations and their editor, and saving files to one.
//!
//! The page edits SFTP and SMB destinations (they are in the vault and
//! sync), and saves only to SFTP ones, through the relay like a terminal.
//! A browser cannot reach an SMB share, nor a folder on this computer: for
//! those the page keeps its downloads. Folder destinations stay on each
//! computer or phone, so they are not listed here.

use std::rc::Rc;

use leptos::prelude::*;
use opnterm_web_core::connect::plan;
use opnterm_web_core::core::destinations::{
    DEFAULT_PATTERN, Destination, Keep, Place, Saved, check, new_destination, parse_smb_url,
    sample_vars,
};
use opnterm_web_core::core::ids::{CredentialId, DestinationId, HostId};
use opnterm_web_core::core::model::Protocol;
use opnterm_web_core::core::output_name::expand;
use opnterm_web_core::dest::{DestFile, save_files};
use opnterm_web_core::edit::Change;
use opnterm_web_core::session::Net;
use opnterm_web_core::view::WorkspaceView;
use uuid::Uuid;

use crate::app::Ctx;
use crate::modal::{Ask, Dialog, Parts, ask_then, modal, segments};
use crate::terminal::page_ask;

/// Where `d` saves, for a list: "SFTP · backup-1:/srv/backups".
pub(crate) fn summary(d: &Destination, w: &WorkspaceView) -> String {
    let where_ = match &d.place {
        Place::Folder { path } => path.clone(),
        Place::Sftp { host, path } => {
            let name = w
                .host(*host)
                .map_or_else(|| "a deleted host".to_string(), |h| h.name.clone());
            match path.trim() {
                "" => format!("{name}, home folder"),
                p => format!("{name}:{p}"),
            }
        }
        Place::Smb {
            server,
            share,
            path,
            ..
        } => {
            let mut s = format!("{server}/{share}");
            if !path.trim().is_empty() {
                s.push('/');
                s.push_str(path.trim().trim_matches('/'));
            }
            s
        }
    };
    format!("{} \u{b7} {where_}", d.place.kind_label())
}

/// The page saves to `d` (an SFTP destination).
pub(crate) fn page_saves(d: &Destination) -> bool {
    matches!(d.place, Place::Sftp { .. })
}

/// The shown workspace's destinations, for a "Save to" choice: (id, label),
/// the ones the page cannot save to marked.
pub(crate) fn choices(w: &WorkspaceView) -> Vec<(String, String, bool)> {
    w.destinations
        .iter()
        .map(|d| {
            let ok = page_saves(d);
            let label = if ok {
                d.name.clone()
            } else {
                format!("{} (apps only)", d.name)
            };
            (d.id.0.to_string(), label, ok)
        })
        .collect()
}

/// The destination `id` names in the shown workspace.
pub(crate) fn find(ctx: Ctx, id: &str) -> Option<Destination> {
    let id = Uuid::parse_str(id).ok()?;
    ctx.with_ws(|w| w.destinations.iter().find(|d| d.id.0 == id).cloned())
        .flatten()
}

/// Saves `files` to `d`: each file's result, or why the host could not be
/// reached.
pub(crate) async fn save_to(
    ctx: Ctx,
    d: &Destination,
    files: &[DestFile],
) -> Result<Vec<Result<Saved, String>>, String> {
    let Place::Sftp { host, .. } = &d.place else {
        return Err(format!(
            "{} is saved to by the apps; the page cannot reach it.",
            d.name
        ));
    };
    let p = ctx
        .with_workspace(d.workspace, |w| {
            plan(w, *host, &[]).map_err(|e| match e {
                opnterm_web_core::connect::PlanError::NoHost => {
                    "The destination's host was deleted.".to_string()
                }
                e => e.to_string(),
            })
        })
        .ok_or("The vault is locked.")??;
    let shared = ctx
        .account
        .with_value(|a| a.as_ref().map(|a| a.shared()))
        .ok_or("Signed out.")?;
    let net = Net {
        client: Rc::new(crate::app::client()),
        shared,
    };
    let ask = page_ask(ctx, ctx.terms, d.workspace, 0);
    save_files(&net, &p, ask, d, files).await
}

/// Settings' Backup destinations: the shown workspace's destinations.
#[component]
pub(crate) fn DestinationsSection() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let rows = move || {
        ctx.with_ws_tracked(|w| {
            w.destinations
                .iter()
                .map(|d| (d.id, d.name.clone(), summary(d, w), d.keep.label()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    view! {
        <p class="caption">
            "Where Save output and Runs put files: an SFTP folder on a host, or an SMB share. \
             They are saved with the workspace and sync to its other devices. Folders on a \
             computer or phone are set up in the apps."
        </p>
        <p class="caption">
            "The page saves to SFTP destinations. A browser cannot reach an SMB share: for \
             those it offers downloads, and the apps save there."
        </p>
        <Show
            when=move || !rows().is_empty()
            fallback=|| view! { <p class="muted empty">"No backup destinations in this workspace."</p> }
        >
            <div class="table-frame dest-frame">
                <table class="cred-table dest-table">
                    <thead>
                        <tr>
                            <th>"Name"</th>
                            <th>"Where"</th>
                            <th>"Keeps"</th>
                        </tr>
                    </thead>
                    <tbody>
                        {move || {
                            rows()
                                .into_iter()
                                .map(|(id, name, place, keep)| {
                                    let open = move || ctx.open(Dialog::Destination(Some(id)));
                                    view! {
                                        <tr
                                            class="cred-row"
                                            tabindex="0"
                                            on:click=move |_| open()
                                            on:keydown=move |ev: web_sys::KeyboardEvent| {
                                                if ev.key() == "Enter" {
                                                    ev.prevent_default();
                                                    open();
                                                }
                                            }
                                        >
                                            <td class="strong">{name}</td>
                                            <td class="mono">{place}</td>
                                            <td class="muted">{keep}</td>
                                        </tr>
                                    }
                                })
                                .collect_view()
                        }}
                    </tbody>
                </table>
            </div>
        </Show>
        <div class="actions">
            <button
                type="button"
                class="primary"
                prop:disabled=move || ctx.workspace_id().is_none()
                on:click=move |_| ctx.open(Dialog::Destination(None))
            >
                "New destination\u{2026}"
            </button>
        </div>
    }
}

/// The destination editor: a destination, or a new one.
#[component]
pub(crate) fn DestinationEditor(id: Option<DestinationId>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Destination(id);
    let Some((ws, base, hosts, creds)) = ctx.with_ws(|w| {
        let mut hosts: Vec<(HostId, String)> = w
            .hosts
            .iter()
            .filter(|h| h.protocol == Protocol::Ssh)
            .map(|h| (h.id, h.name.clone()))
            .collect();
        hosts.sort_by_key(|h| h.1.to_lowercase());
        let mut creds: Vec<(CredentialId, String)> = w
            .credentials
            .iter()
            .map(|c| (c.id, c.name.clone()))
            .collect();
        creds.sort_by_key(|c| c.1.to_lowercase());
        (
            w.id(),
            id.and_then(|i| w.destinations.iter().find(|d| d.id == i).cloned()),
            hosts,
            creds,
        )
    }) else {
        return crate::editors::locked(me);
    };
    if id.is_some() && base.is_none() {
        return crate::editors::notice(me, "Not found", "This destination was deleted.");
    }
    let start = base.clone().unwrap_or_else(|| {
        new_destination(
            ws,
            "",
            Place::Smb {
                server: String::new(),
                share: String::new(),
                path: String::new(),
                credential: None,
            },
        )
    });
    let (kind0, host0, sftp0, server0, share0, smb0, cred0) = match &start.place {
        Place::Sftp { host, path } => (
            "sftp",
            host.0.to_string(),
            path.clone(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ),
        Place::Smb {
            server,
            share,
            path,
            credential,
        } => (
            "smb",
            String::new(),
            String::new(),
            server.clone(),
            share.clone(),
            path.clone(),
            credential.map(|c| c.0.to_string()).unwrap_or_default(),
        ),
        Place::Folder { .. } => (
            "smb",
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ),
    };
    let (keep0, n0) = match start.keep {
        Keep::All => ("all", String::new()),
        Keep::Last(n) => ("last", n.to_string()),
        Keep::Days(n) => ("days", n.to_string()),
    };
    let name = RwSignal::new(start.name.clone());
    let kind = RwSignal::new(kind0.to_string());
    let host = RwSignal::new(if host0.is_empty() {
        hosts.first().map(|h| h.0.0.to_string()).unwrap_or_default()
    } else {
        host0
    });
    let sftp_path = RwSignal::new(sftp0);
    let server = RwSignal::new(server0);
    let share = RwSignal::new(share0);
    let smb_path = RwSignal::new(smb0);
    let cred = RwSignal::new(cred0);
    let pattern = RwSignal::new(start.pattern.clone());
    let keep = RwSignal::new(keep0.to_string());
    let keep_n = RwSignal::new(n0);
    let only_changed = RwSignal::new(start.only_changed);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let test = RwSignal::new(None::<String>);
    let testing = RwSignal::new(false);
    let did = start.id;
    let built = move || -> Result<Destination, String> {
        let t = |s: RwSignal<String>| s.get_untracked().trim().to_string();
        let place = if kind.get_untracked() == "sftp" {
            let h = Uuid::parse_str(&host.get_untracked()).map_err(|_| "Pick the host.")?;
            Place::Sftp {
                host: HostId(h),
                path: t(sftp_path),
            }
        } else {
            Place::Smb {
                server: t(server),
                share: t(share),
                path: t(smb_path),
                credential: Uuid::parse_str(&cred.get_untracked())
                    .ok()
                    .map(CredentialId),
            }
        };
        let n = t(keep_n).parse::<u32>();
        let mut d = new_destination(ws, &t(name), place);
        d.id = did;
        d.pattern = match t(pattern) {
            p if p.is_empty() => DEFAULT_PATTERN.into(),
            p => p,
        };
        d.keep = match (keep.get_untracked().as_str(), n) {
            ("last", Ok(n)) => Keep::Last(n),
            ("days", Ok(n)) => Keep::Days(n),
            ("all", _) => Keep::All,
            _ => return Err("Keep needs a number.".into()),
        };
        d.only_changed = only_changed.get_untracked();
        check(&d)?;
        Ok(d)
    };
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        let d = match built() {
            Ok(d) => d,
            Err(e) => return error.set(Some(e)),
        };
        error.set(None);
        saving.set(true);
        ctx.change(Change::Destination(Box::new(d)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => ctx.close(me),
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
            }
        });
    };
    let run_test = move |_| {
        let d = match built() {
            Ok(d) => d,
            Err(e) => return test.set(Some(e)),
        };
        if !page_saves(&d) {
            return test.set(Some(
                "A browser cannot reach an SMB share. Test it in the apps.".into(),
            ));
        }
        testing.set(true);
        test.set(None);
        leptos::task::spawn_local(async move {
            let r = save_to(ctx, &d, &[]).await;
            let _ = testing.try_set(false);
            let _ = test.try_set(Some(match r {
                Ok(_) => "Connected.".into(),
                Err(e) => e,
            }));
        });
    };
    let paste_url = move |ev: leptos::ev::Event| {
        let v = event_target_value(&ev);
        match parse_smb_url(&v) {
            Some((sv, sh, p)) => {
                server.set(sv);
                share.set(sh);
                if !p.is_empty() {
                    smb_path.set(p);
                }
            }
            None => server.set(v),
        }
    };
    let preview = move || match expand(&pattern.get(), &sample_vars()) {
        Ok(p) => format!("For example: {}", p.join("/")),
        Err(e) => e,
    };
    let host_options = hosts.clone();
    let cred_options = creds.clone();
    let no_hosts = hosts.is_empty();
    let body = view! {
        <label>
            "Name"
            <input
                type="text"
                id="dest-name"
                required
                autocomplete="off"
                prop:value=move || name.get()
                on:input=move |ev| name.set(event_target_value(&ev))
            />
        </label>
        {segments(
            "Saves to",
            kind,
            || vec![
                ("smb".to_string(), "SMB share".to_string()),
                ("sftp".to_string(), "SFTP on a host".to_string()),
            ],
            &[],
            None,
            None,
        )}
        <Show when=move || kind.get() == "sftp">
            <label>
                "Host"
                <select
                    id="dest-host"
                    prop:value=move || host.get()
                    on:change=move |ev| host.set(event_target_value(&ev))
                >
                    {host_options
                        .iter()
                        .map(|(id, n)| {
                            let v = id.0.to_string();
                            let selected = v == host.get_untracked();
                            view! { <option value=v selected=selected>{n.clone()}</option> }
                        })
                        .collect_view()}
                </select>
            </label>
            {no_hosts.then(|| view! { <p class="caption">"This workspace has no SSH hosts."</p> })}
            <label>
                "Folder"
                <input
                    type="text"
                    id="dest-sftp-path"
                    class="mono-input"
                    autocomplete="off"
                    spellcheck="false"
                    placeholder="/srv/backups, or backups in the home folder"
                    prop:value=move || sftp_path.get()
                    on:input=move |ev| sftp_path.set(event_target_value(&ev))
                />
            </label>
            <p class="caption">"Signs in as the host does, with its saved credential."</p>
        </Show>
        <Show when=move || kind.get() == "smb">
            <div class="row2">
                <label>
                    "Server"
                    <input
                        type="text"
                        id="dest-server"
                        class="mono-input"
                        autocomplete="off"
                        spellcheck="false"
                        placeholder="nas.example.com, or paste smb://\u{2026}"
                        prop:value=move || server.get()
                        on:input=move |ev| server.set(event_target_value(&ev))
                        on:change=paste_url
                    />
                </label>
                <label>
                    "Share"
                    <input
                        type="text"
                        id="dest-share"
                        class="mono-input"
                        autocomplete="off"
                        spellcheck="false"
                        prop:value=move || share.get()
                        on:input=move |ev| share.set(event_target_value(&ev))
                    />
                </label>
            </div>
            <label>
                "Folder in the share"
                <input
                    type="text"
                    id="dest-smb-path"
                    class="mono-input"
                    autocomplete="off"
                    spellcheck="false"
                    placeholder="Optional"
                    prop:value=move || smb_path.get()
                    on:input=move |ev| smb_path.set(event_target_value(&ev))
                />
            </label>
            <label>
                "Credential"
                <select
                    id="dest-credential"
                    prop:value=move || cred.get()
                    on:change=move |ev| cred.set(event_target_value(&ev))
                >
                    <option value="" selected=cred.get_untracked().is_empty()>"None (guest)"</option>
                    {cred_options
                        .iter()
                        .map(|(id, n)| {
                            let v = id.0.to_string();
                            let selected = v == cred.get_untracked();
                            view! { <option value=v selected=selected>{n.clone()}</option> }
                        })
                        .collect_view()}
                </select>
            </label>
        </Show>
        <label>
            "File name"
            <input
                type="text"
                id="dest-pattern"
                class="mono-input"
                autocomplete="off"
                spellcheck="false"
                prop:value=move || pattern.get()
                on:input=move |ev| pattern.set(event_target_value(&ev))
            />
        </label>
        <p class="caption">
            {preview}
            ". Use {job} (the snippet or script), {host}, {folder}, {file}, {date} and {time}; / makes folders."
        </p>
        {segments(
            "Keeps",
            keep,
            || vec![
                ("all".to_string(), "Every copy".to_string()),
                ("last".to_string(), "The last N".to_string()),
                ("days".to_string(), "N days".to_string()),
            ],
            &[],
            None,
            None,
        )}
        <Show when=move || keep.get() != "all">
            <label>
                "N"
                <input
                    type="number"
                    id="dest-keep-n"
                    min="1"
                    prop:value=move || keep_n.get()
                    on:input=move |ev| keep_n.set(event_target_value(&ev))
                />
            </label>
        </Show>
        <label class="check">
            <input
                type="checkbox"
                id="dest-only-changed"
                prop:checked=move || only_changed.get()
                on:change=move |ev| only_changed.set(event_target_checked(&ev))
            />
            "Only save when it changed (skip a copy the same as the newest)"
        </label>
        <div class="dest-test">
            <button
                type="button"
                class="secondary"
                id="dest-test"
                prop:disabled=move || testing.get()
                on:click=run_test
            >
                {move || if testing.get() { "Testing\u{2026}" } else { "Test" }}
            </button>
            <span class="caption" role="status">{move || test.get()}</span>
        </div>
    };
    let left = base.as_ref().map(|b| {
        let n = b.name.clone();
        let bid = b.id;
        view! {
            <button
                type="button"
                class="ghost danger-text"
                on:click=move |_| {
                    let n = n.clone();
                    ask_then(
                        Ask::new(
                            "Delete destination?",
                            &format!(
                                "{n} is removed from this workspace on every device. Files \
                                 already saved there stay."
                            ),
                            "Delete",
                            true,
                        ),
                        move || {
                            ctx.change(Change::Delete(ws, bid.0), move |r| match r {
                                Ok(()) => ctx.close(me),
                                Err(e) => {
                                    let _ = error.try_set(Some(format!("Not deleted: {e}.")));
                                }
                            })
                        },
                    )
                }
            >
                "Delete\u{2026}"
            </button>
        }
        .into_any()
    });
    let existing = base.is_some();
    modal(Parts {
        title: Signal::derive(move || {
            if existing {
                "Edit destination".to_string()
            } else {
                "New destination".to_string()
            }
        }),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 560,
        class: "destination-editor",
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
