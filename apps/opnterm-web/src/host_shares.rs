// SPDX-License-Identifier: GPL-3.0-or-later
//! "Share host…" (#131): who else uses one host of a server workspace, and
//! the end of a host someone else shared. What they say and do is the
//! apps' ([`opnterm_web_core::sync::host_shares`]).

use crate::app::Ctx;
use crate::modal::{Ask, Dialog, Parts, ask_then, modal};
use crate::server_page::{BUSY, net_when_free};
use leptos::prelude::*;
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::proto::sharing::{HostShare, HostShareList};
use opnterm_web_core::sync::host_shares::{self, Act};
use opnterm_web_core::sync::{members, server_text};
use std::rc::Rc;

#[derive(Clone, Copy)]
struct Dlg {
    ctx: Ctx,
    ws: WorkspaceId,
    host: HostId,
    list: RwSignal<Option<HostShareList>>,
    busy: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    note: RwSignal<Option<String>>,
    name: RwSignal<String>,
}

fn host_name(ctx: Ctx, ws: WorkspaceId, host: HostId) -> String {
    ctx.with_workspace(ws, |w| w.host(host).map(|h| h.name.clone()))
        .flatten()
        .unwrap_or_default()
}

impl Dlg {
    fn host_name(self) -> String {
        host_name(self.ctx, self.ws, self.host)
    }

    /// Why the host can't be shared.
    fn why_not(self) -> Option<String> {
        self.ctx
            .with_workspace(self.ws, |w| {
                host_shares::why_not(w.host(self.host)?, &w.snapshot(), w.workspace_ref())
            })
            .flatten()
    }

    /// Reads the list, or does `act` and then reads it.
    fn run(self, act: Option<Act>) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.error.set(None);
        self.note.set(None);
        let host = self.host.0;
        leptos::task::spawn_local(async move {
            let shared = matches!(act, Some(Act::Share(_)));
            // The server shares what it has: a host added just now goes
            // first.
            if shared {
                self.ctx.sync().await;
            }
            let Some(net) = net_when_free(self.ctx).await else {
                let _ = self.busy.try_set(false);
                let _ = self.error.try_set(Some(BUSY.into()));
                return;
            };
            let res = match act {
                None => host_shares::load(&net.client, &net.shared, host).await,
                Some(a) => host_shares::act(&net.client, &net.shared, host, a).await,
            };
            // The dialog may be closed by now.
            let _ = self.busy.try_set(false);
            match res {
                Ok(l) => {
                    let _ = self.list.try_set(Some(l));
                    if shared {
                        let _ = self.name.try_set(String::new());
                        let _ = self.note.try_set(Some(members::INVITED.into()));
                    }
                }
                Err(e) => {
                    let _ = self.error.try_set(Some(e.user_message()));
                }
            }
        });
    }

    fn share(self) {
        let name = self.name.get_untracked().trim().to_string();
        if !name.is_empty() && self.why_not().is_none() {
            self.run(Some(Act::Share(name)));
        }
    }

    fn end(self, s: &HostShare) {
        let act = Some(Act::End(s.id));
        if !s.accepted {
            return self.run(act);
        }
        let (title, body) = host_shares::end_question(&s.name, &self.host_name());
        ask_then(Ask::new(&title, &body, "Stop sharing", true), move || {
            self.run(act)
        });
    }
}

fn row(d: Dlg, s: HostShare) -> impl IntoView {
    view! {
        <li class="member">
            <div>
                <strong>{server_text(&s.name)}</strong>
                <div class="caption">{host_shares::state_text(&s)}</div>
            </div>
            <button
                type="button"
                class="secondary"
                disabled=move || d.busy.get()
                on:click={
                    let s = s.clone();
                    move |_| d.end(&s)
                }
            >
                {if s.accepted { "Stop" } else { "Withdraw" }}
            </button>
        </li>
    }
}

/// Share host… for `host` of the server workspace `ws`.
#[component]
pub(crate) fn HostSharesDialog(ws: WorkspaceId, host: HostId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = Dlg {
        ctx,
        ws,
        host,
        list: RwSignal::new(None),
        busy: RwSignal::new(false),
        error: RwSignal::new(None),
        note: RwSignal::new(None),
        name: RwSignal::new(String::new()),
    };
    d.run(None);
    let people = move || {
        let l = d.list.get()?;
        Some(if l.shares.is_empty() {
            view! { <p class="muted">{host_shares::NOBODY}</p> }.into_any()
        } else {
            let rows = l.shares.into_iter().map(|s| row(d, s)).collect_view();
            view! { <ul class="notices members">{rows}</ul> }.into_any()
        })
    };
    let form = match d.why_not() {
        Some(why) => view! { <p class="caption">{why}</p> }.into_any(),
        None => view! {
            <div class="field-group invite-member">
                <div class="actions">
                    <input
                        type="text"
                        id="share-host-name"
                        autocomplete="off"
                        autocapitalize="none"
                        aria-label=members::INVITE_NAME
                        placeholder=members::INVITE_NAME
                        prop:value=move || d.name.get()
                        on:input=move |ev| d.name.set(event_target_value(&ev))
                    />
                    <button type="submit" class="primary" disabled=move || d.busy.get()>
                        "Share"
                    </button>
                </div>
                <p class="caption">{host_shares::NOTE}</p>
            </div>
        }
        .into_any(),
    };
    let body = view! {
        <Show when=move || d.list.with(Option::is_none) && d.busy.get()>
            <p class="muted">"Loading\u{2026}"</p>
        </Show>
        {people}
        {form}
        <Show when=move || d.note.with(Option::is_some)>
            <p class="members-note" role="status">{move || d.note.get()}</p>
        </Show>
    };
    modal(Parts {
        title: Signal::derive(|| host_shares::TITLE.to_string()),
        subtitle: Some(Signal::derive(move || d.host_name())),
        tabs: None,
        actions: None,
        width: 480,
        class: "members-dialog",
        body: body.into_any(),
        error: Some(d.error),
        left: None,
        save: None,
        on_save: Rc::new(move || d.share()),
        on_close: Rc::new(move || ctx.close(Dialog::ShareHost(ws, host))),
        fixed: false,
    })
}

/// Asks, then removes `host`, which someone else shared, from the person's
/// "Shared with me".
pub(crate) fn ask_leave(ctx: Ctx, ws: WorkspaceId, host: HostId) {
    let (title, body) = host_shares::leave_question(&host_name(ctx, ws, host));
    ask_then(Ask::new(&title, &body, "Remove", true), move || {
        leptos::task::spawn_local(async move {
            let Some(net) = net_when_free(ctx).await else {
                return ctx.error.set(Some(BUSY.into()));
            };
            match host_shares::end(&net.client, &net.shared, host.0).await {
                Ok(()) => ctx.sync().await,
                Err(e) => ctx.error.set(Some(e.user_message())),
            }
        });
    });
}
