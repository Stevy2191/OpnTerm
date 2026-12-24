// SPDX-License-Identifier: GPL-3.0-or-later
//! Run again from the run history (#108). What a run can do again, and
//! why not, comes from `opnterm_core::run_book::again_plan`; this does it
//! on the page: a Docker or Services action runs on its host over a
//! connection of its own (after the question), the server's tunnels are
//! set again, a scheduled snippet runs now, and a snippet is typed into a
//! terminal on each of its hosts. A script opens the Runs form filled in
//! (in `crate::runs`). Each is recorded as when it was first done.

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::connect::plan;
use opnterm_web_core::core::docker::{
    Access, Project, action_command, denied, error_text, project_command, prune_command,
};
use opnterm_web_core::core::ids::{HostId, ScriptId, SnippetId, WorkspaceId};
use opnterm_web_core::core::run_book::{AgainLookup, AgainPlan, again_plan};
use opnterm_web_core::core::run_history::{Again, RunEntry, RunKind};
use opnterm_web_core::core::snippets::{placeholders, render, to_wire};
use opnterm_web_core::proto::approvals::ActionKind;
use opnterm_web_core::session::{self, Net};
use opnterm_web_core::view::VaultView;

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};
use crate::terminal::{Place, open_host, page_ask};

/// What the page can't do again.
const TUNNEL_ELSEWHERE: &str = "Port forwards run from the desktop or phone app.";
/// How long a snippet waits for its terminals to connect.
const CONNECT_WAIT_MS: i64 = 60_000;

struct Lookup(Option<std::sync::Arc<VaultView>>);

impl AgainLookup for Lookup {
    fn has_host(&self, ws: WorkspaceId, host: HostId) -> bool {
        self.ws(ws, |w| w.host(host).is_some())
    }
    fn has_script(&self, ws: WorkspaceId, script: ScriptId) -> bool {
        self.ws(ws, |w| w.scripts.iter().any(|s| s.id == script))
    }
    fn has_snippet(&self, ws: WorkspaceId, snippet: SnippetId) -> bool {
        self.ws(ws, |w| w.snippets.iter().any(|s| s.id == snippet))
    }
}

impl Lookup {
    fn ws(
        &self,
        ws: WorkspaceId,
        f: impl FnOnce(&opnterm_web_core::view::WorkspaceView) -> bool,
    ) -> bool {
        self.0
            .as_ref()
            .and_then(|v| v.workspace(ws).map(f))
            .unwrap_or(false)
    }
}

/// What Run again does with `run` on this page, or why it can't; `None`:
/// no Run again.
pub(crate) fn plan_for(ctx: Ctx, run: &RunEntry) -> Option<Result<AgainPlan, String>> {
    ctx.rev.track();
    let p = again_plan(run, &Lookup(ctx.current_view()))?;
    Some(match p {
        Ok(AgainPlan::Confirm {
            again: Again::Tunnel,
            ..
        }) => Err(TUNNEL_ELSEWHERE.into()),
        other => other,
    })
}

fn net(ctx: Ctx) -> Option<Net> {
    crate::server_page::net(ctx)
}

/// Asks `question`, then does `again` on `host` and records it (titled
/// `title`, as the first time).
pub(crate) fn confirm(
    ctx: Ctx,
    question: String,
    title: String,
    workspace: WorkspaceId,
    host: HostId,
    again: Again,
) {
    let q = Ask::new(&question, "", "Run again", false);
    ask_then(q, move || act(ctx, title, workspace, host, again));
}

fn act(ctx: Ctx, title: String, ws: WorkspaceId, host: HostId, again: Again) {
    if let Again::ServerTunnels { forwards } = again {
        let parsed: Result<Vec<_>, String> = forwards
            .iter()
            .map(|f| opnterm_web_core::proto::level2::TunnelForward::parse(f))
            .collect();
        let (Ok(list), Some(n)) = (parsed, net(ctx)) else {
            ctx.note
                .set(Some("Couldn\u{2019}t set the tunnels again.".into()));
            return;
        };
        leptos::task::spawn_local(async move {
            let r = crate::run_book::set_server_tunnels(ctx, &n, host.0, list).await;
            ctx.note.set(Some(match r {
                Ok(()) => "Tunnels on the server set again.".into(),
                Err(e) => e,
            }));
        });
        return;
    }
    if !ctx.server.get_untracked().is_ready() {
        ctx.error.set(Some(crate::text::NOT_READY.into()));
        return;
    }
    let kind = match again {
        Again::Service { .. } => RunKind::Service,
        _ => RunKind::Docker,
    };
    let password = ctx
        .with_workspace(ws, |w| {
            w.host(host).and_then(|h| {
                opnterm_web_core::connect::sudo_password_of(w, h).map(|p| p.expose().to_string())
            })
        })
        .flatten();
    let entry = crate::run_book::action(ctx, kind, &title, ws, host, Some(again.clone()));
    // Docker as the user first; Services with the saved sudo password.
    let first = command(&again, &Access::user(), password.as_deref());
    let Some(first) = first else {
        return finish(ctx, entry, Err("It can\u{2019}t be run again.".into()));
    };
    let planned = ctx.with_workspace(ws, |w| plan(w, host, &[]));
    let (p, n) = match (planned, net(ctx)) {
        (Some(Ok(p)), Some(n)) => (p, n),
        (Some(Err(e)), _) => return finish(ctx, entry, Err(e.to_string())),
        _ => return finish(ctx, entry, Err("The vault is locked.".into())),
    };
    ctx.note.set(Some(format!("{title}\u{2026}")));
    let ask = page_ask(ctx, ctx.terms, ws, 0);
    // A rule may hold it until someone approves (#110).
    let item = crate::approvals::Item::new(
        ws,
        host,
        match kind {
            RunKind::Service => ActionKind::Service,
            _ => ActionKind::Docker,
        },
        &title,
    )
    .again(again.clone());
    leptos::task::spawn_local(async move {
        let approved = match crate::approvals::gate(ctx, vec![item]).await {
            Ok(ids) => ids,
            Err(why) => {
                ctx.note.set(Some(why));
                return;
            }
        };
        crate::approvals::ran(ctx, approved);
        let c = match session::open_commands(&n, &p, ask).await {
            Ok(c) => c,
            Err(e) => return finish(ctx, entry, Err(e)),
        };
        let mut r = c.run(&first).await;
        // Docker refused the user: through sudo, with the saved password.
        if kind == RunKind::Docker
            && matches!(&r, Ok((out, s)) if *s != Some(0) && denied(out))
            && let Some(pw) = &password
            && let Some(cmd) = command(&again, &Access::sudo(pw), None)
        {
            r = c.run(&cmd).await;
        }
        c.close().await;
        finish(ctx, entry, r);
    });
}

/// The command that does `again` (Docker with `access`, Services with the
/// sudo `password`).
fn command(again: &Again, access: &Access, password: Option<&str>) -> Option<String> {
    match again {
        Again::Container { name, action } => action_command(*action, name, access),
        Again::Project { name, action } => project_command(
            *action,
            &Project {
                name: name.clone(),
                dir: None,
                files: Vec::new(),
            },
            access,
        ),
        Again::Prune { kind } => Some(prune_command(*kind, access)),
        Again::Service { unit, action } => {
            opnterm_web_core::core::services::action_command(*action, unit, password)
        }
        _ => None,
    }
}

/// Records how an action went and says so.
fn finish(ctx: Ctx, mut entry: RunEntry, r: Result<(String, Option<u32>), String>) {
    entry.action_result(&r, browser::unix_ms());
    let note = match &r {
        Ok((_, Some(0) | None)) => format!("{}: done.", entry.title),
        Ok((out, status)) if entry.kind == RunKind::Service => {
            opnterm_web_core::core::services::action_error(out, *status)
        }
        Ok((out, status)) => error_text(out, *status),
        Err(e) => e.clone(),
    };
    crate::run_book::log(ctx, entry);
    ctx.note.set(Some(note));
}

/// Run now on a scheduled snippet.
pub(crate) fn run_schedule(ctx: Ctx, schedule: uuid::Uuid) {
    leptos::task::spawn_local(async move {
        let r = match crate::server_page::net_when_free(ctx).await {
            Some(n) => opnterm_web_core::server::run_schedule(&n, schedule).await,
            None => Err(crate::server_page::BUSY.to_string()),
        };
        ctx.note.set(Some(match r {
            Ok(()) => "The scheduled snippet is running on the server.".into(),
            Err(e) => e,
        }));
        crate::run_book::fetch_scheduled(ctx);
    });
}

/// Sends snippet `id` again to `hosts`: asks first, then types it into a
/// terminal on each host (an open one, else a new tab, once connected).
/// A snippet with `{values}` opens the terminals; it is then sent from
/// the snippets panel, which asks for them.
pub(crate) fn snippet(ctx: Ctx, ws: WorkspaceId, id: SnippetId, hosts: Vec<HostId>) {
    let Some(sn) = ctx
        .with_workspace(ws, |w| w.snippets.iter().find(|s| s.id == id).cloned())
        .flatten()
    else {
        return;
    };
    let names: Vec<String> = hosts
        .iter()
        .filter_map(|h| {
            ctx.with_workspace(ws, |w| w.host(*h).map(|h| h.name.clone()))
                .flatten()
        })
        .collect();
    let asks = !placeholders(&sn.body).is_empty();
    let (body, label) = if asks {
        (
            format!(
                "It has values to fill in: this opens a terminal on {}; then send it from \
                 the snippets panel, which asks for them.",
                names.join(", ")
            ),
            "Open terminals",
        )
    } else {
        (
            format!(
                "Each of {} gets the commands as if you typed them, in an open terminal or \
                 a new one.",
                names.join(", ")
            ),
            "Send",
        )
    };
    let q = Ask::new(
        &format!("Send \u{201c}{}\u{201d} again?", sn.name),
        &body,
        label,
        false,
    );
    ask_then(q, move || {
        // A rule may hold it until someone approves (#110).
        let items: Vec<crate::approvals::Item> = hosts
            .iter()
            .map(|h| {
                crate::approvals::Item::new(
                    ws,
                    *h,
                    ActionKind::Snippet,
                    &format!("Run snippet {}", sn.name),
                )
                .text(&sn.body)
                .again(Again::Snippet { snippet: id })
            })
            .collect();
        leptos::task::spawn_local(async move {
            match crate::approvals::gate(ctx, items).await {
                Ok(ids) => {
                    crate::approvals::ran(ctx, ids);
                    send_snippet(ctx, ws, id, sn, hosts, asks);
                }
                Err(why) => ctx.note.set(Some(why)),
            }
        });
    });
}

/// Types snippet `sn` into a terminal on each of `hosts` (opened when
/// none is), once approved.
fn send_snippet(
    ctx: Ctx,
    ws: WorkspaceId,
    id: SnippetId,
    sn: opnterm_web_core::core::model::Snippet,
    hosts: Vec<HostId>,
    asks: bool,
) {
    {
        let text = (!asks)
            .then(|| render(&sn.body, &std::collections::BTreeMap::new()).ok())
            .flatten();
        let terms = ctx.terms;
        let newest = terms
            .tabs
            .with_untracked(|t| t.iter().map(|t| t.id).max().unwrap_or(0));
        let mut tabs = Vec::new();
        for h in &hosts {
            let open = terms.tabs.with_untracked(|t| {
                t.iter()
                    .find(|t| t.host == *h && t.is_terminal() && terms.has_session(t.id))
                    .map(|t| t.id)
            });
            if open.is_none() {
                open_host(ctx, terms, ws, *h, Place::Here);
            }
            tabs.push((*h, open));
        }
        let Some(text) = text else {
            return;
        };
        let bytes = to_wire(&text);
        let name = sn.name.clone();
        leptos::task::spawn_local(async move {
            let until = browser::unix_ms() + CONNECT_WAIT_MS;
            loop {
                for (h, tab) in tabs.iter_mut() {
                    if tab.is_none() {
                        *tab = terms.tabs.with_untracked(|t| {
                            t.iter()
                                .find(|t| t.id > newest && t.host == *h && terms.has_session(t.id))
                                .map(|t| t.id)
                        });
                    }
                }
                if tabs.iter().all(|(_, t)| t.is_some()) || browser::unix_ms() > until {
                    break;
                }
                browser::sleep_ms(250).await;
            }
            let ids: Vec<u32> = tabs.iter().filter_map(|(_, t)| *t).collect();
            crate::snippets::typed_again(ctx, &ids, &name, id, &bytes, hosts.len());
        });
    }
}
