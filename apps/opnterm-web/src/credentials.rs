// SPDX-License-Identifier: GPL-3.0-or-later
//! The Credentials page (page 4): the shown workspace's credentials as a
//! list (filter chips, search, a row per credential) beside the picked
//! one: its username, what it signs in with, the public key to copy or to
//! install on a host, where it is the default, the hosts that use it and
//! its notes. On a narrow screen it is the list, then the detail with a
//! back arrow. New and Edit open the credential editor (`editors.rs`);
//! Install on a host… opens [`InstallKeyDialog`], which signs in to the
//! host with the credential the host uses now and runs
//! `install_command`. The logic is `opnterm_core::credentials`, through
//! `opnterm_web_core::credentials_page`.

use std::cell::Cell;
use std::rc::Rc;

use futures::future::{Either, select};
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::connect::plan;
use opnterm_web_core::core::credentials::winning_credential;
use opnterm_web_core::core::ids::{CredentialId, HostId, WorkspaceId};
use opnterm_web_core::core::model::{CredentialChoice, CredentialKind, Protocol};
use opnterm_web_core::credentials_page::{
    self as cp, CredentialFilter, DefaultFor, InstallOutcome, install_command, install_result,
};
use opnterm_web_core::edit::Change;
use opnterm_web_core::editing::credential_rows;
use opnterm_web_core::session::{self, Net};

use crate::app::{Ctx, Pane};
use crate::editors::{gone, locked};
use crate::modal::{Ask, Dialog, Parts, ask_then, modal};
use crate::terminal::page_ask;
use crate::text::delete_credential_text;

/// Shows the Credentials page.
pub(crate) fn open(ctx: Ctx) {
    crate::frame::show_page(ctx, Pane::Credentials);
}

/// What the header says under the name.
fn kind_line(k: &CredentialKind) -> &'static str {
    match k {
        CredentialKind::VaultPassword { .. } => "Password sign-in",
        CredentialKind::VaultKey { .. } => "Key sign-in",
        CredentialKind::Agent { .. } => "SSH agent sign-in",
        CredentialKind::AskEveryTime => "Asks when you connect",
    }
}

/// One credential as the right-hand pane shows it.
struct Shown {
    id: CredentialId,
    name: String,
    kind: &'static str,
    domain: String,
    detail: cp::CredentialDetail,
    /// "Folder \u{201c}Servers\u{201d} \u{2192} 3 hosts", for the delete question.
    used_by: String,
    hosts: usize,
}

#[component]
pub(crate) fn CredentialsPage() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = ctx.terms;
    let filter = RwSignal::new(CredentialFilter::All);
    let search = RwSignal::new(String::new());
    let selected = RwSignal::new(None::<CredentialId>);
    // On a narrow screen: the detail is shown instead of the list.
    let detail_open = RwSignal::new(false);

    let rows = move || {
        ctx.with_ws_tracked(|w| cp::rows(w, filter.get(), &search.get()))
            .unwrap_or_default()
    };
    // The picked row stays valid: when it is gone (deleted, filtered out)
    // the first row is picked, or none.
    Effect::new(move |_| {
        let list = rows();
        let now = selected.get_untracked();
        if !list.iter().any(|r| Some(r.id) == now) {
            selected.set(list.first().map(|r| r.id));
            detail_open.set(false);
        }
    });
    let shown = move || {
        let id = selected.get()?;
        ctx.with_ws_tracked(|w| {
            let c = w.credentials.iter().find(|c| c.id == id)?;
            let detail = cp::detail(w, id)?;
            let usage = credential_rows(w).into_iter().find(|r| r.id == id);
            Some(Shown {
                id,
                name: c.name.clone(),
                kind: kind_line(&c.kind),
                domain: c.domain.clone().unwrap_or_default(),
                detail,
                used_by: usage
                    .as_ref()
                    .map(|u| u.used_by.clone())
                    .unwrap_or_default(),
                hosts: usage.map_or(0, |u| u.hosts),
            })
        })
        .flatten()
    };
    let new = move |_| ctx.open(Dialog::Credential(None));

    let list = move || {
        rows()
            .into_iter()
            .map(|r| {
                let id = r.id;
                view! {
                    <li>
                        <button
                            type="button"
                            class="cred-item"
                            class:current=move || selected.get() == Some(id)
                            on:click=move |_| {
                                selected.set(Some(id));
                                detail_open.set(true);
                            }
                        >
                            <span class="cred-item-text">
                                <span class="cred-name">{r.name}</span>
                                <span class="cred-sub caption">{r.subtitle}</span>
                            </span>
                            <span class="cred-go" aria-hidden="true">"\u{203a}"</span>
                        </button>
                    </li>
                }
            })
            .collect_view()
    };
    let empty = move || rows().is_empty();
    let none_at_all = move || {
        ctx.with_ws_tracked(|w| w.credentials.is_empty())
            .unwrap_or(true)
    };

    let detail = move || {
        let Some(s) = shown() else {
            return view! {
                <div class="cred-empty">
                    <p class="muted">
                        {move || if none_at_all() { "No credentials yet" } else { "Pick a credential" }}
                    </p>
                    <Show when=none_at_all>
                        <button type="button" on:click=new>"+ New"</button>
                    </Show>
                </div>
            }
            .into_any();
        };
        let id = s.id;
        let duplicate = {
            let name = s.name.clone();
            move |_| {
                let Some(copy) = ctx.with_ws(|w| {
                    let c = w.credentials.iter().find(|c| c.id == id)?;
                    let mut c = c.clone();
                    c.id = CredentialId::new();
                    c.name = cp::copy_name(w, &name);
                    Some(c)
                }) else {
                    return;
                };
                let Some(copy) = copy else { return };
                let new_id = copy.id;
                ctx.change(Change::Credential(Box::new(copy)), move |r| match r {
                    Ok(()) => selected.set(Some(new_id)),
                    Err(e) => ctx.error.set(Some(format!("Not duplicated: {e}."))),
                });
            }
        };
        let delete = {
            let (name, used_by, hosts) = (s.name.clone(), s.used_by.clone(), s.hosts);
            move |_| {
                let Some(ws) = ctx.workspace_id() else { return };
                // The row to move to afterwards: the next, else the one before.
                let all = ctx
                    .with_ws(|w| cp::rows(w, CredentialFilter::All, ""))
                    .unwrap_or_default();
                let at = all.iter().position(|r| r.id == id).unwrap_or(0);
                let next = all
                    .get(at + 1)
                    .or_else(|| at.checked_sub(1).and_then(|i| all.get(i)))
                    .map(|r| r.id);
                ask_then(
                    Ask::new(
                        "Delete credential?",
                        &delete_credential_text(&name, &used_by, hosts),
                        "Delete",
                        true,
                    ),
                    move || {
                        ctx.change(Change::Delete(ws, id.0), move |r| match r {
                            Ok(()) => {
                                selected.set(next);
                                detail_open.set(false);
                            }
                            Err(e) => ctx.error.set(Some(format!("Not deleted: {e}."))),
                        })
                    },
                );
            }
        };
        let d = s.detail;
        let key = d.public_key.clone();
        let copy_key = {
            let key = d.public_key.clone();
            move |_| {
                let Some(k) = key.clone() else { return };
                leptos::task::spawn_local(async move {
                    match browser::copy(&k).await {
                        Ok(()) => crate::toast::show("Public key copied", None),
                        Err(e) => crate::toast::show(e, None),
                    }
                });
            }
        };
        let is_key = key.is_some();
        let username = if s.domain.is_empty() {
            d.username.clone()
        } else {
            format!("{}\\{}", s.domain, d.username)
        };
        let defaults = d.default_for.clone();
        let used = d.used_by.clone();
        let more = d.used_by_more;
        let notes = d.notes.clone();
        view! {
            <header class="cred-head">
                <button
                    type="button"
                    class="icon-btn cred-back"
                    aria-label="Back to the list"
                    on:click=move |_| detail_open.set(false)
                >
                    "\u{2039}"
                </button>
                <div class="cred-title">
                    <h2 id="cred-title">{s.name}</h2>
                    <span class="caption">{s.kind}</span>
                </div>
                <div class="cred-actions">
                    <button type="button" class="secondary" on:click=move |_| ctx.open(Dialog::Credential(Some(id)))>
                        "Edit"
                    </button>
                    <button type="button" class="secondary" on:click=duplicate>"Duplicate"</button>
                    <button type="button" class="danger" on:click=delete>"Delete"</button>
                </div>
            </header>
            <dl class="cred-rows">
                <dt>"Username"</dt>
                <dd class="mono">{username}</dd>
                <dt>"Signs in with"</dt>
                <dd>
                    {d.signs_in_with}
                    {is_key.then(|| view! {
                        <p class="caption">
                            "The private key is never shown, exported plain, or sent to the server unencrypted."
                        </p>
                    })}
                </dd>
                {key.map(|k| view! {
                    <dt>"Public key"</dt>
                    <dd>
                        <div class="cred-key mono" id="cred-public-key">{k}</div>
                        <div class="cred-key-actions">
                            <button type="button" class="secondary" id="cred-copy" on:click=copy_key>"Copy"</button>
                            <button
                                type="button"
                                class="secondary"
                                id="cred-install"
                                on:click=move |_| ctx.open(Dialog::InstallKey(id))
                            >
                                "Install on a host\u{2026}"
                            </button>
                        </div>
                        <p class="caption">
                            "Install adds it to the host's authorized_keys, signing in once with what the host uses now."
                        </p>
                    </dd>
                })}
                {(!defaults.is_empty()).then(|| view! {
                    <dt>"Default for"</dt>
                    <dd>
                        <div class="cred-chips">
                            {defaults
                                .into_iter()
                                .map(|(what, n)| match what {
                                    DefaultFor::Folder(f) => view! {
                                        <button
                                            type="button"
                                            class="chip-btn"
                                            on:click=move |_| ctx.open(Dialog::Folder { id: Some(f), parent: None })
                                        >
                                            {format!("{n} folder")}
                                        </button>
                                    }
                                    .into_any(),
                                    DefaultFor::Kind => {
                                        view! { <span class="chip-btn static">{format!("{n} device type")}</span> }
                                            .into_any()
                                    }
                                    DefaultFor::Workspace => {
                                        view! { <span class="chip-btn static">{format!("{n} workspace")}</span> }
                                            .into_any()
                                    }
                                })
                                .collect_view()}
                        </div>
                        <p class="caption">"Hosts in this folder use it unless they pick another."</p>
                    </dd>
                })}
                {(!used.is_empty()).then(|| view! {
                    <dt>"Used by"</dt>
                    <dd>
                        <div class="cred-chips">
                            {used
                                .into_iter()
                                .map(|(h, n)| view! {
                                    <button
                                        type="button"
                                        class="chip-btn cred-host"
                                        on:click=move |_| ctx.open(Dialog::Host { id: Some(h), folder: None })
                                    >
                                        {n}
                                    </button>
                                })
                                .collect_view()}
                            {(more > 0).then(|| view! { <span class="muted">{format!("+{more} more")}</span> })}
                        </div>
                        <p class="caption">"Click a host to open it."</p>
                    </dd>
                })}
                {(!notes.is_empty()).then(|| view! {
                    <dt>"Notes"</dt>
                    <dd class="cred-notes">{notes}</dd>
                })}
            </dl>
        }
        .into_any()
    };

    view! {
        <div
            class="page-body cred-page"
            class:phone=move || terms.phone.get()
            class:detail-open=move || detail_open.get()
        >
            <aside class="cred-side">
                <div class="cred-side-head">
                    <h1>"Credentials"</h1>
                    <span class="spacer"></span>
                    <button type="button" id="cred-new" on:click=new>"+ New"</button>
                </div>
                <div class="segs">
                    {CredentialFilter::ALL
                        .into_iter()
                        .map(|f| view! {
                            <button
                                type="button"
                                class="seg"
                                class:on=move || filter.get() == f
                                on:click=move |_| filter.set(f)
                            >
                                {f.label()}
                            </button>
                        })
                        .collect_view()}
                </div>
                <input
                    type="search"
                    class="cred-search"
                    placeholder="Search credentials"
                    aria-label="Search credentials"
                    autocomplete="off"
                    prop:value=move || search.get()
                    on:input=move |ev| search.set(event_target_value(&ev))
                />
                <ul class="cred-list">{list}</ul>
                <Show when=move || empty() && !none_at_all()>
                    <p class="muted">"No credentials match."</p>
                </Show>
                <p class="caption cred-foot">"Synced to all your devices, encrypted. Your server can read them to connect for you."</p>
            </aside>
            <section class="cred-main">{detail}</section>
        </div>
    }
}

/// `fut`, or `None` once `stop` is set.
async fn or_stop<T>(fut: impl std::future::Future<Output = T>, stop: &Rc<Cell<bool>>) -> Option<T> {
    let wait = async {
        while !stop.get() {
            browser::sleep_ms(100).await;
        }
    };
    match select(Box::pin(fut), Box::pin(wait)).await {
        Either::Left((r, _)) => Some(r),
        Either::Right(_) => None,
    }
}

/// Signs in to `host` with the credential it uses now (an "Ask each time"
/// one asks once, here) and runs `install_command` for `public_key`.
async fn install_on(
    ctx: Ctx,
    ws: WorkspaceId,
    host: HostId,
    public_key: String,
    stop: Rc<Cell<bool>>,
) -> Result<InstallOutcome, String> {
    let planned = ctx
        .with_workspace(ws, |w| plan(w, host, &[]))
        .ok_or("The vault is busy. Try again in a moment.")?;
    let p = planned.map_err(|e| e.to_string())?;
    let shared = ctx
        .account
        .with_value(|a| a.as_ref().map(|a| a.shared()))
        .ok_or("The vault is busy. Try again in a moment.")?;
    let net = Net {
        client: Rc::new(crate::app::client()),
        shared,
    };
    // Questions (host key, password) are the page's, as a terminal's; the
    // tab number is one no tab has.
    let ask = page_ask(ctx, ctx.terms, ws, u32::MAX);
    let conn = or_stop(session::open_commands(&net, &p, ask), &stop)
        .await
        .ok_or("Cancelled.")??;
    let ran = or_stop(conn.run(&install_command(&public_key)), &stop).await;
    conn.close().await;
    let (out, status) = ran.ok_or("Cancelled.")??;
    // The command's output is stdout then stderr; one reading serves both.
    install_result(status, out.as_bytes(), out.as_bytes())
}

/// Install on a host…: the workspace's SSH hosts to pick from, those
/// already using the credential last. One at a time, with Cancel while it
/// runs; the result is a toast.
#[component]
pub(crate) fn InstallKeyDialog(id: CredentialId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::InstallKey(id);
    let Some((ws, public_key, hosts)) = ctx.with_ws(|w| {
        let key = cp::detail(w, id).and_then(|d| d.public_key);
        let snap = w.snapshot();
        let mut hosts: Vec<(HostId, String, String, bool)> = w
            .hosts
            .iter()
            .filter(|h| h.protocol == Protocol::Ssh)
            .map(|h| {
                let uses = matches!(
                    winning_credential(h, &snap, w.workspace_ref()),
                    Some((_, CredentialChoice::Saved(x))) if *x == id
                );
                (h.id, h.name.clone(), h.address.clone(), uses)
            })
            .collect();
        hosts.sort_by_key(|(_, n, _, uses)| (*uses, n.to_lowercase()));
        (w.id(), key, hosts)
    }) else {
        return locked(me);
    };
    let Some(public_key) = public_key else {
        return gone(me, "credential");
    };
    let busy = RwSignal::new(None::<String>);
    let failed = RwSignal::new(None::<String>);
    let stop: StoredValue<Rc<Cell<bool>>, LocalStorage> =
        StoredValue::new_local(Rc::new(Cell::new(false)));
    let run = Rc::new(move |host: HostId, name: String| {
        if busy.get_untracked().is_some() {
            return;
        }
        failed.set(None);
        busy.set(Some(name.clone()));
        let flag = Rc::new(Cell::new(false));
        stop.set_value(flag.clone());
        let key = public_key.clone();
        leptos::task::spawn_local(async move {
            let r = install_on(ctx, ws, host, key, flag.clone()).await;
            let _ = busy.try_set(None);
            match r {
                Ok(InstallOutcome::Added) => {
                    crate::toast::show(format!("Key added to {name}"), None)
                }
                Ok(InstallOutcome::AlreadyThere) => {
                    crate::toast::show(format!("Key was already on {name}"), None)
                }
                Err(_) if flag.get() => {
                    crate::toast::show(format!("Install on {name} cancelled"), None);
                }
                Err(e) => {
                    let text = format!("Could not install the key on {name}: {e}");
                    crate::toast::show(text.clone(), None);
                    let _ = failed.try_set(Some(text));
                }
            }
        });
    });
    let rows = hosts
        .into_iter()
        .map(|(h, name, address, uses)| {
            let n = name.clone();
            let run = run.clone();
            view! {
                <li>
                    <button
                        type="button"
                        class="cred-item install-host"
                        prop:disabled=move || busy.get().is_some()
                        on:click=move |_| run(h, n.clone())
                    >
                        <span class="cred-item-text">
                            <span class="cred-name">{name}</span>
                            <span class="cred-sub caption">
                                {if uses { format!("{address} \u{b7} uses this credential") } else { address }}
                            </span>
                        </span>
                    </button>
                </li>
            }
        })
        .collect_view();
    let none = ctx.with_ws(|w| !w.hosts.iter().any(|h| h.protocol == Protocol::Ssh)) == Some(true);
    let body = view! {
        <p class="caption">
            "Install adds it to the host's authorized_keys, signing in once with what the host uses now."
        </p>
        {none.then(|| view! { <p class="muted empty">"No SSH hosts in this workspace."</p> })}
        <ul class="cred-list install-list">{rows}</ul>
        <Show when=move || busy.get().is_some()>
            <div class="install-busy">
                <span class="muted">
                    {move || format!("Installing on {}\u{2026}", busy.get().unwrap_or_default())}
                </span>
                <button type="button" class="secondary" id="install-cancel" on:click=move |_| stop.get_value().set(true)>
                    "Cancel"
                </button>
            </div>
        </Show>
        <Show when=move || failed.get().is_some()>
            <p class="err">{move || failed.get()}</p>
        </Show>
    };
    let close: Rc<dyn Fn()> = Rc::new(move || {
        stop.get_value().set(true);
        ctx.close(me)
    });
    modal(Parts {
        title: Signal::derive(|| "Install on a host".to_string()),
        subtitle: None,
        tabs: None,
        actions: None,
        width: 460,
        class: "install-key",
        body: body.into_any(),
        error: None,
        left: None,
        save: None,
        on_save: close.clone(),
        on_close: close,
        fixed: false,
    })
    .into_any()
}
