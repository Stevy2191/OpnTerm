// SPDX-License-Identifier: GPL-3.0-or-later
//! The Runs tab (#19, #108): the run history, newest first. One list of
//! this computer's runs, the runs of each server account (from any of its
//! devices, end-to-end encrypted on the server) and each account's
//! scheduled snippet runs (read live from the server). Filters by host,
//! device, kind and failed only, and a search over what is loaded; "Load
//! more" reads older runs from the servers.
//!
//! For the picked run: each host's state and how long it took, the picked
//! host's output (live while it runs), Cancel, "Show files", Run again
//! (greyed with why when what it used is gone) and Delete.

use std::collections::HashMap;

use gpui::{
    AppContext, Context, Entity, EventEmitter, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::*, px,
};
use opnterm_core::ids::{AccountId, HostId, ScriptId, SnippetId, WorkspaceId};
use opnterm_core::run_book::{
    AgainLookup, AgainPlan, RunFilter, again_label, again_plan, again_tip, choices, deletable,
    merged, searching_text,
};
use opnterm_core::run_history::{Again, RunEntry, RunKind, duration_text};
use opnterm_state::{AppData, ServerStatus};
use uuid::Uuid;

use crate::dialogs::ConfirmDialog;
use crate::modal::ModalLayer;
use crate::run_dialog::RunDialog;
use crate::runs::{self, ScriptRuns};
use crate::server_sessions::{ServerSessions, account_call};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, button, caption, checkbox, disabled, dropdown, error_text, tooltip,
};

/// What the app does for Run again (the rest the tab does itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunsEvent {
    /// A snippet to send again, or a Docker or Services action or a tunnel
    /// to do again (already confirmed).
    Again(AgainPlan),
}

/// Which filter list is open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Host,
    Device,
    Kind,
}

pub struct RunsView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    picked: Option<Uuid>,
    /// The host shown, by run.
    host: HashMap<Uuid, usize>,
    filter: RunFilter,
    search: Entity<TextField>,
    open: Option<Open>,
    /// The books' runs, as of `books_rev`.
    book_runs: Vec<RunEntry>,
    books_rev: Option<u64>,
    /// Each account's scheduled runs, read when the tab opens and on
    /// Refresh.
    scheduled: HashMap<AccountId, Vec<RunEntry>>,
    /// A note under the header (Run now, a failed Run again).
    note: Option<(String, bool)>,
    _subs: Vec<gpui::Subscription>,
}

impl EventEmitter<RunsEvent> for RunsView {}

fn tone(t: &str, theme: &Theme) -> Hsla {
    match t {
        "ok" => theme.success,
        "bad" => theme.danger,
        "busy" => theme.accent,
        _ => theme.text_muted,
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// "14:05" today, else "8 Dec 14:05".
fn when(ms: i64) -> String {
    let Some(t) = chrono::DateTime::from_timestamp_millis(ms) else {
        return String::new();
    };
    let t = t.with_timezone(&chrono::Local);
    if t.date_naive() == chrono::Local::now().date_naive() {
        t.format("%H:%M").to_string()
    } else {
        t.format("%-d %b %H:%M").to_string()
    }
}

/// How a run's device shows: this computer's own runs say so.
fn device_label(device: &str, here: &str) -> String {
    if device == here {
        "This computer".into()
    } else if device.is_empty() {
        "Unknown device".into()
    } else {
        device.to_string()
    }
}

/// What still exists, for Run again.
struct Lookup<'a>(&'a AppData);

impl AgainLookup for Lookup<'_> {
    fn has_host(&self, ws: WorkspaceId, host: HostId) -> bool {
        self.0
            .snapshot(ws)
            .is_some_and(|s| s.hosts.iter().any(|h| h.id == host))
    }
    fn has_script(&self, ws: WorkspaceId, script: ScriptId) -> bool {
        self.0.scripts(ws).iter().any(|s| s.id == script)
    }
    fn has_snippet(&self, ws: WorkspaceId, snippet: SnippetId) -> bool {
        self.0.snippets(ws).iter().any(|s| s.id == snippet)
    }
}

impl RunsView {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new("", cx).placeholder("Search runs"));
        let subs = vec![
            cx.observe_global::<ScriptRuns>(|_, cx| cx.notify()),
            cx.observe_global::<crate::approvals::Approvals>(|_, cx| cx.notify()),
            cx.subscribe(&search, |this: &mut Self, f, e: &TextFieldEvent, cx| {
                if matches!(e, TextFieldEvent::Changed) {
                    this.filter.search = f.read(cx).text().to_string();
                    cx.notify();
                }
            }),
        ];
        let mut v = RunsView {
            data,
            modals,
            picked: None,
            host: HashMap::new(),
            filter: RunFilter::default(),
            search,
            open: None,
            book_runs: Vec::new(),
            books_rev: None,
            scheduled: HashMap::new(),
            note: None,
            _subs: subs,
        };
        v.load_scheduled(cx);
        v
    }

    /// Reads each signed-in account's scheduled runs; a server without them
    /// (or any error) shows none.
    fn load_scheduled(&mut self, cx: &mut Context<Self>) {
        let ready: Vec<AccountId> = {
            let d = self.data.read(cx);
            d.accounts()
                .iter()
                .map(|r| r.id)
                .filter(|a| {
                    d.is_account_unlocked(*a)
                        && d.account_status(*a) == Some(ServerStatus::SignedIn)
                        && ServerSessions::live(*a, cx).is_some()
                })
                .collect()
        };
        self.scheduled.retain(|a, _| ready.contains(a));
        for a in ready {
            let Some(rx) = account_call(&self.data, a, cx, |client, shared| async move {
                opnterm_sync::history::scheduled_runs(&client, &shared).await
            }) else {
                continue;
            };
            cx.spawn(async move |this, cx| {
                let Ok(r) = rx.recv().await else { return };
                let _ = this.update(cx, |v, cx| {
                    let list = match r {
                        Ok(list) => {
                            let names = v.host_names(a, cx);
                            list.runs
                                .iter()
                                .map(|s| {
                                    let name = names.get(&s.host).map(String::as_str);
                                    opnterm_sync::history::scheduled_entry(s, name)
                                })
                                .collect()
                        }
                        Err(_) => Vec::new(),
                    };
                    v.scheduled.insert(a, list);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The names of account `a`'s hosts, by id.
    fn host_names(&self, a: AccountId, cx: &gpui::App) -> HashMap<Uuid, String> {
        let d = self.data.read(cx);
        let mut out = HashMap::new();
        for ws in d.workspaces_of(a) {
            if let Some(s) = d.snapshot(ws) {
                for h in &s.hosts {
                    out.insert(h.id.0, h.name.clone());
                }
            }
        }
        out
    }

    /// Every run shown before filters: this computer's (live ones first
    /// in line, as they change most), the accounts', the scheduled ones.
    fn all_runs(&mut self, cx: &mut Context<Self>) -> Vec<RunEntry> {
        let rev = crate::run_books::rev(cx);
        if self.books_rev != Some(rev) {
            self.book_runs = crate::run_books::all_runs(&self.data, cx);
            self.books_rev = Some(rev);
        }
        let local: Vec<RunEntry> = cx
            .try_global::<ScriptRuns>()
            .map(|r| r.runs().to_vec())
            .unwrap_or_default();
        let scheduled: Vec<RunEntry> = self.scheduled.values().flatten().cloned().collect();
        // Approval requests (#110), as the server lists them.
        let requests = crate::approvals::entries(cx);
        merged(&[&local, &self.book_runs, &scheduled, &requests])
            .into_iter()
            .cloned()
            .collect()
    }

    /// The account that listed scheduled run `id`.
    fn schedule_account(&self, id: Uuid) -> Option<AccountId> {
        self.scheduled
            .iter()
            .find(|(_, l)| l.iter().any(|r| r.id == id))
            .map(|(a, _)| *a)
    }

    fn delete(&mut self, id: Uuid, cx: &mut Context<Self>) {
        runs::delete(id, cx);
        crate::run_books::delete(id, cx);
        self.picked = None;
        cx.notify();
    }

    fn ask_clear(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let servers = !data.read(cx).accounts().is_empty();
        let body = if servers {
            "Deletes the runs kept on this computer, and the run history of your server \
             accounts: on their servers and on their other devices. Scheduled runs stay on the \
             server. Runs still going are kept."
        } else {
            "Deletes the runs kept on this computer. Runs still going are kept."
        };
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                "Clear run history?",
                body,
                "Clear",
                move |cx| {
                    runs::clear(cx);
                    crate::run_books::clear_all(&data, cx);
                    cx.refresh_windows();
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Run again, as `plan` says.
    fn again(&mut self, run: &RunEntry, plan: AgainPlan, cx: &mut Context<Self>) {
        match plan {
            AgainPlan::Script {
                workspace,
                script,
                hosts,
            } => {
                let data = self.data.clone();
                let view = cx.new(|cx| RunDialog::new(data, workspace, Some(script), hosts, cx));
                self.modals.update(cx, |m, cx| m.show(view, cx));
            }
            AgainPlan::SaveConfigs { workspace, hosts } => {
                crate::save_config::ask(&self.data, &self.modals, workspace, hosts, cx)
            }
            AgainPlan::Snippet { .. } => cx.emit(RunsEvent::Again(plan)),
            AgainPlan::Confirm {
                ref question,
                workspace,
                host,
                ref again,
            } => {
                let this = cx.weak_entity();
                let (plan2, again, name) =
                    (plan.clone(), again.clone(), run.targets[0].name.clone());
                let view = cx.new(|cx| {
                    ConfirmDialog::new(
                        question.clone(),
                        "It runs on the host as it did before.",
                        "Run again",
                        move |cx| {
                            let (plan, again, name) = (plan2.clone(), again.clone(), name.clone());
                            this.update(cx, |v, cx| {
                                v.confirmed(plan, workspace, host, again, &name, cx)
                            })
                            .map_err(|_| "The tab is closed.".to_string())
                        },
                        cx,
                    )
                    .safe()
                });
                self.modals.update(cx, |m, cx| m.show(view, cx));
            }
            AgainPlan::Schedule { schedule } => {
                let Some(a) = self.schedule_account(run.id) else {
                    return;
                };
                let this = cx.weak_entity();
                let data = self.data.clone();
                let title = format!("Run \u{201c}{}\u{201d} on the server now?", run.title);
                let view = cx.new(|cx| {
                    ConfirmDialog::new(
                        title,
                        "The server runs the scheduled snippet once now; its next run stays as \
                         planned.",
                        "Run now",
                        move |cx| {
                            let this = this.clone();
                            let Some(rx) =
                                account_call(&data, a, cx, move |client, shared| async move {
                                    opnterm_sync::hub_work::run_schedule_now(
                                        &client, &shared, schedule,
                                    )
                                    .await
                                })
                            else {
                                return Err("Not signed in to the server.".into());
                            };
                            cx.spawn(async move |cx| {
                                let r = rx.recv().await;
                                let _ = this.update(cx, |v, cx| {
                                    v.note = Some(match r {
                                        Ok(Ok(())) => (
                                            "Started on the server. Its run shows here when it \
                                             ends (Refresh)."
                                                .into(),
                                            false,
                                        ),
                                        Ok(Err(e)) => (e.user_message(), true),
                                        Err(_) => ("Interrupted.".into(), true),
                                    });
                                    cx.notify();
                                });
                            })
                            .detach();
                            Ok(())
                        },
                        cx,
                    )
                    .safe()
                });
                self.modals.update(cx, |m, cx| m.show(view, cx));
            }
        }
    }

    /// A confirmed Run again: server tunnels here, the rest in the app.
    fn confirmed(
        &mut self,
        plan: AgainPlan,
        ws: WorkspaceId,
        host: HostId,
        again: Again,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        let Again::ServerTunnels { forwards } = again else {
            cx.emit(RunsEvent::Again(plan));
            return;
        };
        let parsed: Result<Vec<_>, String> = forwards
            .iter()
            .map(|f| opnterm_proto::level2::TunnelForward::parse(f))
            .collect();
        let forwards = match parsed {
            Ok(f) => f,
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
                return;
            }
        };
        let this = cx.weak_entity();
        let started = crate::server_tunnels::set_server_tunnels(
            &self.data,
            ws,
            host.0,
            name,
            forwards,
            cx,
            move |r, cx| {
                let _ = this.update(cx, |v, cx| {
                    v.note = Some(match r {
                        Ok(()) => ("The server's tunnels are set.".into(), false),
                        Err(e) => (e, true),
                    });
                    cx.notify();
                });
            },
        );
        if !started {
            self.note = Some(("Not signed in to the server.".into(), true));
        }
        cx.notify();
    }

    fn filters(&self, all: &[RunEntry], theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let here = crate::run_books::device_name();
        let (hosts, devices, kinds) = choices(all.iter());
        let weak = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut gpui::App| {
            let _ = weak.update(cx, |v, cx| {
                v.open = None;
                cx.notify();
            });
        };
        let toggle = |which: Open| {
            cx.listener(move |this: &mut Self, _, _, cx| {
                this.open = (this.open != Some(which)).then_some(which);
                cx.notify();
            })
        };
        let item = |label: String, selected: bool, set: Box<dyn Fn(&mut RunFilter)>| {
            let weak = cx.weak_entity();
            DropdownItem::new(label, selected, move |_, _, cx| {
                let _ = weak.update(cx, |v, cx| {
                    set(&mut v.filter);
                    v.open = None;
                    cx.notify();
                });
            })
        };
        let mut host_items = vec![item(
            "Every host".into(),
            self.filter.host.is_none(),
            Box::new(|f| f.host = None),
        )];
        for h in hosts {
            let on = self.filter.host.as_ref() == Some(&h);
            let h2 = h.clone();
            host_items.push(item(h, on, Box::new(move |f| f.host = Some(h2.clone()))));
        }
        let mut device_items = vec![item(
            "Every device".into(),
            self.filter.device.is_none(),
            Box::new(|f| f.device = None),
        )];
        for d in devices {
            let on = self.filter.device.as_ref() == Some(&d);
            let d2 = d.clone();
            device_items.push(item(
                device_label(&d, &here),
                on,
                Box::new(move |f| f.device = Some(d2.clone())),
            ));
        }
        let mut kind_items = vec![item(
            "Every kind".into(),
            self.filter.kind.is_none(),
            Box::new(|f| f.kind = None),
        )];
        for k in kinds {
            let on = self.filter.kind == Some(k);
            kind_items.push(item(
                k.label().into(),
                on,
                Box::new(move |f| f.kind = Some(k)),
            ));
        }
        let host_label = self.filter.host.clone().unwrap_or("Every host".into());
        let device_label_now = self
            .filter
            .device
            .as_deref()
            .map_or("Every device".into(), |d| device_label(d, &here));
        let kind_label = self.filter.kind.map_or("Every kind", |k| k.label());
        let failed = self.filter.failed_only;
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(14.0))
            .child(self.search.clone())
            .child(dropdown(
                "runs-host",
                host_label,
                self.open == Some(Open::Host),
                true,
                host_items,
                toggle(Open::Host),
                close.clone(),
                theme,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(div().flex_1().min_w_0().child(dropdown(
                        "runs-device",
                        device_label_now,
                        self.open == Some(Open::Device),
                        true,
                        device_items,
                        toggle(Open::Device),
                        close.clone(),
                        theme,
                    )))
                    .child(div().flex_1().min_w_0().child(dropdown(
                        "runs-kind",
                        kind_label,
                        self.open == Some(Open::Kind),
                        true,
                        kind_items,
                        toggle(Open::Kind),
                        close,
                        theme,
                    ))),
            )
            .child(
                checkbox("runs-failed", failed, true, "Failed only", theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.filter.failed_only = !failed;
                        cx.notify();
                    },
                )),
            )
    }

    fn list(
        &self,
        shown: &[&RunEntry],
        picked: Option<Uuid>,
        more: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let here = crate::run_books::device_name();
        let mut list = div()
            .id("runs-list")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .px(px(8.0))
            .overflow_y_scroll();
        if shown.is_empty() {
            let text = if self.filter.is_empty() {
                "No runs yet. Scripts, snippets, Docker and Services actions and tunnels show \
                 here once run."
            } else {
                "No runs match."
            };
            list = list.child(div().p(px(6.0)).child(caption(text, theme)));
        }
        for (i, r) in shown.iter().enumerate() {
            let id = r.id;
            let on = picked == Some(id);
            let outcome = r.outcome();
            let hosts = match r.targets.as_slice() {
                [one] => one.name.clone(),
                many => format!("{} hosts", many.len()),
            };
            list = list.child(
                div()
                    .id(("run-row", i))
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
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(r.title.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.0))
                                    .text_color(tone(outcome.tone(), theme))
                                    .child(outcome.label()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(format!(
                                "{} \u{b7} {} \u{b7} {} \u{b7} {}",
                                when(r.started_ms),
                                r.kind.label(),
                                hosts,
                                device_label(&r.device, &here)
                            )),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picked = Some(id);
                        cx.notify();
                    })),
            );
        }
        if more {
            let loading = crate::run_books::loading_more(cx);
            let label = if loading {
                "Loading\u{2026}"
            } else {
                "Load more"
            };
            let mut b = button("runs-more", label, ButtonKind::Secondary, theme)
                .h(px(28.0))
                .mx(px(8.0))
                .my(px(6.0));
            b = if loading {
                disabled(b)
            } else {
                b.on_click(cx.listener(|this, _, _, cx| {
                    crate::run_books::load_more(&this.data, cx);
                    cx.notify();
                }))
            };
            list = list.child(b);
        }
        list
    }

    fn detail(&self, run: &RunEntry, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = run.id;
        let now = now_ms();
        let here = crate::run_books::device_name();
        let live = cx.try_global::<ScriptRuns>().is_some_and(|r| r.is_live(id));
        let files_dir = cx
            .try_global::<ScriptRuns>()
            .and_then(|r| r.out_dir(id).map(|p| p.to_path_buf()));
        let shown = self
            .host
            .get(&id)
            .copied()
            .filter(|i| *i < run.targets.len())
            .unwrap_or(0);
        let outcome = run.outcome();
        let took = run
            .ended_ms
            .map(|e| format!(" \u{b7} {}", duration_text(e - run.started_ms)))
            .unwrap_or_default();
        let about = [
            when(run.started_ms),
            run.kind.label().to_string(),
            run.detail.clone(),
            device_label(&run.device, &here),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ");
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(run.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(format!("{about}{took} \u{b7} {}", run.counts_text())),
                    ),
            )
            .child(
                div()
                    .text_color(tone(outcome.tone(), theme))
                    .child(outcome.label()),
            );
        if live {
            bar = bar.child(
                button("run-cancel", "Cancel", ButtonKind::Danger, theme)
                    .h(px(28.0))
                    .on_click(cx.listener(move |_, _, _, cx| runs::cancel(id, cx))),
            );
        }
        if let Some(dir) = files_dir.filter(|d| d.exists()) {
            bar = bar.child(
                button("run-files", "Show files", ButtonKind::Secondary, theme)
                    .h(px(28.0))
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&dir))),
            );
        }
        let plan = again_plan(run, &Lookup(self.data.read(cx)));
        let label = match run.kind {
            RunKind::Scheduled => "Run now\u{2026}",
            RunKind::Script => "Run again\u{2026}",
            _ => again_label(run, "Run again"),
        };
        let tip = again_tip(run);
        let mut why = None;
        match plan {
            Some(Ok(plan)) => {
                let again = run.clone();
                bar = bar.child(
                    button("run-again", label, ButtonKind::Secondary, theme)
                        .h(px(28.0))
                        .when_some(tip, |b, t| b.tooltip(tooltip(t)))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.again(&again, plan.clone(), cx)),
                        ),
                );
            }
            Some(Err(w)) => {
                bar = bar.child(
                    disabled(button("run-again", label, ButtonKind::Secondary, theme))
                        .h(px(28.0))
                        .tooltip(tooltip(w.clone())),
                );
                why = Some(w);
            }
            None => {}
        }
        if deletable(run) && !live {
            bar = bar.child(
                button("run-delete", "Delete", ButtonKind::Secondary, theme)
                    .h(px(28.0))
                    .on_click(cx.listener(move |this, _, _, cx| this.delete(id, cx))),
            );
        }
        let mut hosts = div()
            .id("run-hosts")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .max_h(px(220.0))
            .overflow_y_scroll();
        for (i, t) in run.targets.iter().enumerate() {
            let on = i == shown;
            hosts = hosts.child(
                div()
                    .id(("run-target", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme.accent_soft))
                    .when(!on, |d| d.hover(|h| h.bg(theme.bg_input)))
                    .child(
                        div()
                            .size(px(8.0))
                            .rounded(px(4.0))
                            .flex_shrink_0()
                            .bg(tone(t.state.tone(), theme)),
                    )
                    .child(
                        div()
                            .w(px(200.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(t.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(t.summary(now)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.host.insert(id, i);
                        cx.notify();
                    })),
            );
        }
        let log = run
            .targets
            .get(shown)
            .map(|t| {
                if run.kind == RunKind::Scheduled {
                    "The output of scheduled runs is in the schedule's run list (Server tab)."
                        .to_string()
                } else if t.log.is_empty() {
                    match t.state.over() {
                        true => "No output.".to_string(),
                        false => "Waiting for output\u{2026}".to_string(),
                    }
                } else {
                    t.log.clone()
                }
            })
            .unwrap_or_default();
        let mut col = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(14.0))
            .child(bar);
        if let Some(w) = why {
            col = col.child(caption(format!("Run again is off: {w}"), theme));
        }
        col.child(hosts)
            .child(
                div()
                    .id(SharedString::from(format!("run-log-{id}-{shown}")))
                    .flex_1()
                    .min_h(px(120.0))
                    .p(px(8.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_input)
                    .overflow_y_scroll()
                    .font_family(theme.mono_font.clone())
                    .text_size(px(12.0))
                    .child(log),
            )
            .into_any_element()
    }
}

impl Render for RunsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let all = self.all_runs(cx);
        let shown = self.filter.apply(all.iter());
        let (_, more) = crate::run_books::loaded(&self.data, cx);
        let picked = self
            .picked
            .filter(|p| shown.iter().any(|r| r.id == *p))
            .or_else(|| shown.first().map(|r| r.id));
        let mut head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(14.0))
            .child(
                div()
                    .flex_1()
                    .child(crate::chrome::section_header("Run history", &theme)),
            )
            .child(
                button("runs-refresh", "Refresh", ButtonKind::Secondary, &theme)
                    .h(px(24.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.load_scheduled(cx);
                        cx.notify();
                    })),
            );
        if all.iter().any(deletable) {
            head = head.child(
                button("runs-clear", "Clear\u{2026}", ButtonKind::Secondary, &theme)
                    .h(px(24.0))
                    .on_click(cx.listener(|this, _, _, cx| this.ask_clear(cx))),
            );
        }
        let searching = searching_text(&self.filter, all.len(), more);
        let mut left = div()
            .w(px(320.0))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.0))
            .pt(px(12.0))
            .border_r_1()
            .border_color(theme.border)
            .bg(theme.bg_sidebar)
            .child(head);
        if let Some((text, bad)) = &self.note {
            left = left.child(div().px(px(14.0)).child(if *bad {
                error_text(text.clone(), &theme)
            } else {
                caption(text.clone(), &theme)
            }));
        }
        left = left.child(self.filters(&all, &theme, cx));
        if !searching.is_empty() {
            left = left.child(div().px(px(14.0)).child(caption(searching, &theme)));
        }
        let list = self.list(&shown, picked, more, &theme, cx);
        let left = left.child(list.flex_1().min_h_0());
        let right = match picked.and_then(|p| shown.iter().find(|r| r.id == p)) {
            Some(run) => self.detail(run, &theme, cx),
            None => div()
                .flex_1()
                .p(px(16.0))
                .child(caption(
                    "Each run's hosts and their output show here.",
                    &theme,
                ))
                .into_any_element(),
        };
        div()
            .id("runs-tab")
            .size_full()
            .flex()
            .flex_row()
            .bg(theme.bg)
            .child(left)
            .child(right)
    }
}
