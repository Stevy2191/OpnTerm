// SPDX-License-Identifier: GPL-3.0-or-later
//! The Services tab (#107): a host's systemd services, filtered and
//! searched, failed and pinned ones first; Start, Stop, Restart, Reload,
//! Enable and Disable (Stop and Disable ask first; root through the host's
//! sudo password); and a service's status, journal (follow live, search,
//! time range) and unit file. Commands run on the tab's own SSH
//! connection, as the tmux tab's do, built and read by
//! `opnterm_core::services`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::connect::{Login, plan};
use opnterm_web_core::core::ids::{HostId, WorkspaceId};
use opnterm_web_core::core::run_history::{Again, RunKind};
use opnterm_web_core::core::services::{
    DEFAULT_LOG_LINES, LogQuery, NO_SYSTEMD_STATUS, NO_SYSTEMD_TEXT, Service, ServiceAction,
    ServiceDetail, ServiceFilter, ServiceState, action_command, action_error, detail_command,
    detail_rows, journal_command, list_command, logs_command, parse_detail, parse_logs,
    parse_services, search_logs, shown_services, toggle_pin, unit_file_command,
};
use opnterm_web_core::edit::Change;
use opnterm_web_core::session::{self, CommandConn, Net};

use crate::app::Ctx;
use crate::modal::{Ask, ask_then};
use crate::terminal::{Place, Tab, TabState, Terms, page_ask};

/// The scrolled list and where it was left, so a reload that rebuilds the
/// rows does not send it back to the top (#121).
type Scroll = StoredValue<Option<(web_sys::Element, i32)>, LocalStorage>;

fn track_scroll(scroll: Scroll, ev: web_sys::Event) {
    let el = event_target::<web_sys::Element>(&ev);
    let top = el.scroll_top();
    scroll.set_value(Some((el, top)));
}

fn restore_scroll(scroll: Scroll) {
    if let Some((el, top)) = scroll.get_value() {
        request_animation_frame(move || el.set_scroll_top(top));
    }
}

/// Log lines kept while following.
const KEEP_LINES: usize = 5000;

thread_local! {
    /// The connection of each Services tab.
    static CONNS: RefCell<HashMap<u32, Rc<CommandConn>>> = RefCell::new(HashMap::new());
}

fn conn(id: u32) -> Option<Rc<CommandConn>> {
    CONNS.with(|c| c.borrow().get(&id).cloned())
}

/// Ends tab `id`'s connection, if it is a Services tab with one.
pub(crate) fn close(id: u32) {
    if let Some(c) = CONNS.with(|c| c.borrow_mut().remove(&id)) {
        leptos::task::spawn_local(async move { c.close().await });
    }
}

/// Opens the Services tab of `host`, where `place` says.
pub(crate) fn open(ctx: Ctx, terms: Terms, workspace: WorkspaceId, host: HostId, place: Place) {
    if !ctx.server.get_untracked().is_ready() {
        ctx.error.set(Some(crate::text::NOT_READY.into()));
        return;
    }
    let Some(name) = ctx
        .with_workspace(workspace, |w| w.host(host).map(|h| h.name.clone()))
        .flatten()
    else {
        ctx.error
            .set(Some("The vault is busy. Try again in a moment.".into()));
        return;
    };
    ctx.error.set(None);
    terms.add_tab(
        Tab {
            id: 0,
            title: format!("Services: {name}"),
            workspace,
            host,
            state: TabState::Connecting,
            tmux: None,
            files: false,
            tmux_list: None,
            services: true,
            docker: false,
            editor: None,
            unsaved: false,
            run: None,
            server: None,
            parent: None,
        },
        place,
        |_| {},
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Connecting,
    Ready,
    NoSystemd,
    Closed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pane {
    Status,
    Logs,
    UnitFile,
}

/// The tool's sub-tabs (page 6): the services, the host's scheduled jobs,
/// and its whole journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sub {
    Services,
    Jobs,
    Journal,
}

impl Sub {
    const ALL: [Sub; 3] = [Sub::Services, Sub::Jobs, Sub::Journal];

    fn label(self) -> &'static str {
        match self {
            Sub::Services => "Services",
            Sub::Jobs => "Scheduled jobs",
            Sub::Journal => "Journal",
        }
    }
}

/// One Services tab's state; every field is a handle, so this is `Copy`.
#[derive(Clone, Copy)]
pub(crate) struct Sv {
    id: u32,
    pub(crate) workspace: WorkspaceId,
    pub(crate) host: HostId,
    pub(crate) ctx: Ctx,
    terms: Terms,
    sub: RwSignal<Sub>,
    /// The user the connection signed in as (for who runs a job).
    pub(crate) user: RwSignal<Option<String>>,
    phase: RwSignal<Phase>,
    services: RwSignal<Vec<Service>>,
    scroll: Scroll,
    pinned: RwSignal<Vec<String>>,
    filter: RwSignal<ServiceFilter>,
    search: RwSignal<String>,
    selected: RwSignal<Option<String>>,
    pane: RwSignal<Pane>,
    detail: RwSignal<Option<ServiceDetail>>,
    logs: RwSignal<Vec<String>>,
    cursor: RwSignal<Option<String>>,
    partial: RwSignal<bool>,
    follow: RwSignal<bool>,
    lines: RwSignal<u32>,
    log_search: RwSignal<String>,
    since: RwSignal<String>,
    until: RwSignal<String>,
    unit_file: RwSignal<Option<String>>,
    note: RwSignal<Option<(String, bool)>>,
    busy: RwSignal<bool>,
}

impl Sv {
    pub(crate) fn alive(self) -> bool {
        self.phase.try_get_untracked().is_some()
    }

    pub(crate) fn sudo(self) -> Option<String> {
        self.ctx
            .with_workspace(self.workspace, |w| {
                w.host(self.host).and_then(|h| {
                    opnterm_web_core::core::inherit::sudo_password_in(h, &w.folders)
                        .map(|p| p.expose().to_string())
                })
            })
            .flatten()
    }

    fn start(self) {
        let planned = self
            .ctx
            .with_workspace(self.workspace, |w| plan(w, self.host, &[]));
        let p = match planned {
            Some(Ok(p)) => p,
            Some(Err(e)) => return self.failed(e.to_string()),
            None => return self.failed("The vault is busy. Try again in a moment.".into()),
        };
        if let Login::Password { username, .. } | Login::Key { username, .. } = &p.target.login {
            self.user.set(Some(username.clone()));
        }
        let Some(shared) = self
            .ctx
            .account
            .with_value(|a| a.as_ref().map(|a| a.shared()))
        else {
            return self.failed("The vault is busy. Try again in a moment.".into());
        };
        let net = Net {
            client: Rc::new(crate::app::client()),
            shared,
        };
        let ask = page_ask(self.ctx, self.terms, self.workspace, self.id);
        leptos::task::spawn_local(async move {
            let opened = session::open_commands(&net, &p, ask).await;
            if !self.alive() {
                if let Ok(c) = opened {
                    c.close().await;
                }
                return;
            }
            match opened {
                Ok(c) => {
                    CONNS.with(|m| m.borrow_mut().insert(self.id, Rc::new(c)));
                    self.refresh().await;
                }
                Err(e) => self.failed(e),
            }
        });
    }

    fn failed(self, why: String) {
        self.terms.set_state(self.id, TabState::Closed(why.clone()));
        self.phase.set(Phase::Closed(why));
    }

    /// Runs `command`; `None` when the tab has no connection (any more).
    pub(crate) async fn run(
        self,
        command: String,
    ) -> Option<Result<(String, Option<u32>), String>> {
        let c = conn(self.id)?;
        let r = c.run(&command).await;
        if !self.alive() {
            return None;
        }
        if let Err(e) = &r
            && c.closed()
        {
            self.failed(e.clone());
            return None;
        }
        Some(r)
    }

    async fn refresh(self) {
        match self.run(list_command()).await {
            Some(Ok((_, Some(NO_SYSTEMD_STATUS)))) => {
                self.terms.set_state(self.id, TabState::Open);
                self.phase.set(Phase::NoSystemd);
            }
            Some(Ok((text, _))) => {
                self.services.set(parse_services(&text));
                restore_scroll(self.scroll);
                self.terms.set_state(self.id, TabState::Open);
                self.phase.set(Phase::Ready);
                if self.selected.get_untracked().is_none() {
                    let first = self.services.with_untracked(|s| {
                        self.pinned.with_untracked(|p| {
                            shown_services(s, ServiceFilter::All, "", p)
                                .first()
                                .map(|s| s.unit.clone())
                        })
                    });
                    if let Some(u) = first {
                        self.select(u);
                    }
                }
            }
            Some(Err(e)) => self.note.set(Some((e, true))),
            None => {}
        }
    }

    fn reload(self) {
        leptos::task::spawn_local(async move { self.refresh().await });
    }

    fn select(self, unit: String) {
        if self.selected.get_untracked().as_ref() == Some(&unit) {
            return;
        }
        self.selected.set(Some(unit));
        self.detail.set(None);
        self.logs.set(Vec::new());
        self.cursor.set(None);
        self.partial.set(false);
        self.follow.set(false);
        self.unit_file.set(None);
        self.note.set(None);
        self.load_pane();
    }

    fn set_pane(self, pane: Pane) {
        self.pane.set(pane);
        self.load_pane();
    }

    fn load_pane(self) {
        let Some(unit) = self.selected.get_untracked() else {
            return;
        };
        leptos::task::spawn_local(async move {
            match self.pane.get_untracked() {
                Pane::Status => {
                    let Some(cmd) = detail_command(&unit) else {
                        return;
                    };
                    if let Some(Ok((text, _))) = self.run(cmd).await
                        && self.selected.get_untracked() == Some(unit)
                    {
                        self.detail.set(Some(parse_detail(&text)));
                    }
                }
                Pane::Logs => self.load_logs(unit, None).await,
                Pane::UnitFile => {
                    let Some(cmd) = unit_file_command(&unit) else {
                        return;
                    };
                    if let Some(r) = self.run(cmd).await
                        && self.selected.get_untracked() == Some(unit)
                    {
                        self.unit_file
                            .set(Some(r.map(|(t, _)| t).unwrap_or_else(|e| e)));
                    }
                }
            }
        });
    }

    fn query(self, after: Option<String>) -> LogQuery {
        let text = |s: RwSignal<String>| {
            Some(s.get_untracked().trim().to_string()).filter(|t| !t.is_empty())
        };
        LogQuery {
            lines: self.lines.get_untracked(),
            since: text(self.since),
            until: text(self.until),
            after,
            // Every line, when the user may not read the system journal.
            password: self.sudo().filter(|_| self.partial.get_untracked()),
        }
    }

    /// Loads the log (`after`: only the lines after that cursor, added).
    async fn load_logs(self, unit: String, after: Option<String>) {
        let adding = after.is_some();
        // No unit: the Journal tab's whole journal.
        let q = self.query(after);
        let cmd = if unit.is_empty() {
            journal_command(&q)
        } else {
            logs_command(&unit, &q)
        };
        let Some(cmd) = cmd else {
            self.note.set(Some((
                "That time is not one journalctl reads: try 2026-12-08 10:00, -1h or today.".into(),
                true,
            )));
            return;
        };
        let asked_as_root = self.partial.get_untracked() && self.sudo().is_some();
        let Some(r) = self.run(cmd).await else {
            return;
        };
        if self.selected.get_untracked().as_ref() != Some(&unit) {
            return;
        }
        match r {
            Ok((text, _)) => {
                let logs = parse_logs(&text);
                if adding {
                    if !logs.lines.is_empty() {
                        self.logs.update(|l| {
                            l.extend(logs.lines);
                            let extra = l.len().saturating_sub(KEEP_LINES);
                            l.drain(..extra);
                        });
                    }
                } else {
                    self.logs.set(logs.lines);
                }
                if logs.cursor.is_some() {
                    self.cursor.set(logs.cursor);
                }
                // Partly hidden: ask again through sudo, once, if a password
                // is saved.
                if logs.partial && !self.partial.get_untracked() {
                    self.partial.set(true);
                    if !asked_as_root && !adding && self.sudo().is_some() {
                        Box::pin(self.load_logs(unit, None)).await;
                    }
                }
            }
            Err(e) => self.note.set(Some((e, true))),
        }
    }

    fn reload_logs(self) {
        if let Some(unit) = self.selected.get_untracked() {
            leptos::task::spawn_local(async move { self.load_logs(unit, None).await });
        }
    }

    fn follow_tick(self) {
        if !self.follow.get_untracked()
            || self.pane.get_untracked() != Pane::Logs
            || self.busy.get_untracked()
        {
            return;
        }
        let (Some(unit), Some(cursor)) =
            (self.selected.get_untracked(), self.cursor.get_untracked())
        else {
            return;
        };
        self.busy.set(true);
        leptos::task::spawn_local(async move {
            self.load_logs(unit, Some(cursor)).await;
            let _ = self.busy.try_set(false);
        });
    }

    fn toggle_pin(self, unit: String) {
        let host = self
            .ctx
            .with_workspace(self.workspace, |w| w.host(self.host).cloned())
            .flatten();
        let Some(mut h) = host else { return };
        let pins = toggle_pin(&h.settings.about.pinned_services, &unit);
        h.settings.about.pinned_services = pins.clone();
        self.pinned.set(pins);
        let note = self.note;
        self.ctx.change(Change::Host(Box::new(h)), move |r| {
            if let Err(e) = r {
                let _ = note.try_set(Some((format!("Could not save the pin: {e}"), true)));
            }
        });
    }

    fn ask_then(self, action: ServiceAction) {
        let Some(s) = self.selected_service() else {
            return;
        };
        match action.confirm(&s) {
            Some((title, body)) => {
                ask_then(Ask::new(&title, &body, action.label(), true), move || {
                    self.act(action)
                })
            }
            None => self.act(action),
        }
    }

    fn selected_service(self) -> Option<Service> {
        let u = self.selected.get_untracked()?;
        self.services
            .with_untracked(|s| s.iter().find(|s| s.unit == u).cloned())
    }

    fn act(self, action: ServiceAction) {
        let Some(s) = self.selected_service() else {
            return;
        };
        let Some(cmd) = action_command(action, &s.unit, self.sudo().as_deref()) else {
            return;
        };
        self.busy.set(true);
        self.note
            .set(Some((format!("{}\u{2026}", action.label()), false)));
        let title = format!("{} {}", action.label(), s.name());
        let again = Again::Service {
            unit: s.unit.clone(),
            action,
        };
        // A rule may hold it until someone approves (#110).
        let item = crate::approvals::Item::new(
            self.workspace,
            self.host,
            opnterm_web_core::proto::approvals::ActionKind::Service,
            &title,
        )
        .again(again.clone());
        let mut entry = crate::run_book::action(
            self.ctx,
            RunKind::Service,
            &title,
            self.workspace,
            self.host,
            Some(again),
        );
        leptos::task::spawn_local(async move {
            let approved = match crate::approvals::gate(self.ctx, vec![item]).await {
                Ok(ids) => ids,
                Err(why) => {
                    self.note.set(Some((why, true)));
                    self.busy.set(false);
                    return;
                }
            };
            let Some(r) = self.run(cmd).await else {
                return;
            };
            crate::approvals::ran(self.ctx, approved);
            entry.action_result(&r, opnterm_web_core::browser::unix_ms());
            crate::run_book::log(self.ctx, entry);
            self.note.set(Some(match r {
                Ok((_, Some(0) | None)) => (action.done_text(&s), false),
                Ok((text, status)) => (action_error(&text, status), true),
                Err(e) => (e, true),
            }));
            self.busy.set(false);
            self.refresh().await;
            self.load_pane();
        });
    }
}

fn state_class(s: &ServiceState) -> &'static str {
    match s {
        ServiceState::Running => "svc-dot ok",
        ServiceState::Failed => "svc-dot bad",
        ServiceState::Other(_) => "svc-dot warn",
        ServiceState::Exited | ServiceState::Inactive => "svc-dot",
    }
}

#[component]
pub(crate) fn ServicesView(id: u32, workspace: WorkspaceId, host: HostId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let terms = expect_context::<Terms>();
    let (host_name, pinned) = ctx
        .with_workspace(workspace, |w| {
            w.host(host)
                .map(|h| (h.name.clone(), h.settings.about.pinned_services.clone()))
        })
        .flatten()
        .unwrap_or_default();
    let sv = Sv {
        id,
        workspace,
        host,
        ctx,
        terms,
        sub: RwSignal::new(Sub::Services),
        user: RwSignal::new(None),
        phase: RwSignal::new(Phase::Connecting),
        services: RwSignal::new(Vec::new()),
        scroll: StoredValue::new_local(None),
        pinned: RwSignal::new(pinned),
        filter: RwSignal::new(ServiceFilter::All),
        search: RwSignal::new(String::new()),
        selected: RwSignal::new(None),
        pane: RwSignal::new(Pane::Status),
        detail: RwSignal::new(None),
        logs: RwSignal::new(Vec::new()),
        cursor: RwSignal::new(None),
        partial: RwSignal::new(false),
        follow: RwSignal::new(false),
        lines: RwSignal::new(DEFAULT_LOG_LINES),
        log_search: RwSignal::new(String::new()),
        since: RwSignal::new(String::new()),
        until: RwSignal::new(String::new()),
        unit_file: RwSignal::new(None),
        note: RwSignal::new(None),
        busy: RwSignal::new(false),
    };
    sv.start();
    if let Ok(h) = set_interval_with_handle(move || sv.reload(), Duration::from_secs(10)) {
        on_cleanup(move || h.clear());
    }
    if let Ok(h) = set_interval_with_handle(move || sv.follow_tick(), Duration::from_secs(2)) {
        on_cleanup(move || h.clear());
    }

    let list = move || {
        let shown = sv.services.with(|s| {
            sv.pinned.with(|p| {
                sv.search
                    .with(|q| shown_services(s, sv.filter.get(), q, p))
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>()
            })
        });
        if shown.is_empty() {
            return view! { <li class="muted">"No service matches."</li> }.into_any();
        }
        shown
            .into_iter()
            .map(|s| {
                let unit = s.unit.clone();
                let pin_unit = s.unit.clone();
                let on = {
                    let u = s.unit.clone();
                    move || sv.selected.with(|x| x.as_ref() == Some(&u))
                };
                let pinned = {
                    let u = s.unit.clone();
                    move || sv.pinned.with(|p| p.contains(&u))
                };
                let star = pinned.clone();
                let state = format!(
                    "{}{}",
                    s.state.label(),
                    if s.enabled() { " \u{b7} boot" } else { "" }
                );
                view! {
                    <li
                        class="svc-row"
                        class:on=on
                        class:failed=s.state == ServiceState::Failed
                        title=s.description.clone()
                        on:click=move |_| sv.select(unit.clone())
                    >
                        <span class=state_class(&s.state)></span>
                        <span class="svc-name">{s.name().to_string()}</span>
                        <span class="muted small">{state}</span>
                        <button
                            type="button"
                            class="svc-pin"
                            class:pinned=pinned
                            title="Pin to the top"
                            aria-label="Pin"
                            on:click=move |ev| {
                                ev.stop_propagation();
                                sv.toggle_pin(pin_unit.clone());
                            }
                        >
                            {move || if star() { "\u{2605}" } else { "\u{2606}" }}
                        </button>
                    </li>
                }
            })
            .collect_view()
            .into_any()
    };

    let status = move || {
        let Some(d) = sv.detail.get() else {
            return view! { <p class="muted">"Reading the status\u{2026}"</p> }.into_any();
        };
        let rows = detail_rows(&d);
        view! {
            <dl class="svc-detail">
                {rows
                    .into_iter()
                    .map(|(k, v)| view! { <dt>{k}</dt><dd>{v}</dd> })
                    .collect_view()}
            </dl>
        }
        .into_any()
    };

    let text_input = move |sig: RwSignal<String>, label: &'static str, enter: bool| {
        view! {
            <input
                type="text"
                placeholder=label
                aria-label=label
                prop:value=move || sig.get()
                on:input=move |ev| sig.set(event_target_value(&ev))
                on:keydown=move |ev: web_sys::KeyboardEvent| {
                    if enter && ev.key() == "Enter" {
                        sv.reload_logs();
                    }
                }
            />
        }
    };

    let logs = move || {
        view! {
            <div class="svc-logbar">
                <select
                    aria-label="Lines"
                    on:change=move |ev| {
                        if let Ok(n) = event_target_value(&ev).parse() {
                            sv.lines.set(n);
                            sv.reload_logs();
                        }
                    }
                >
                    {[100u32, 200, 500, 1000]
                        .into_iter()
                        .map(|n| view! {
                            <option value=n.to_string() selected=move || sv.lines.get() == n>
                                {format!("Last {n} lines")}
                            </option>
                        })
                        .collect_view()}
                </select>
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || sv.follow.get()
                        on:change=move |ev| sv.follow.set(event_target_checked(&ev))
                    />
                    "Follow live"
                </label>
                <button type="button" class="secondary small" on:click=move |_| sv.reload_logs()>
                    "Refresh"
                </button>
            </div>
            <div class="svc-logbar">
                {text_input(sv.since, "Since (2026-12-08 10:00, -1h, today)", true)}
                {text_input(sv.until, "Until", true)}
                {text_input(sv.log_search, "Search the log", false)}
            </div>
            <Show when=move || sv.partial.get()>
                <p class="muted small">
                    {move || if sv.sudo().is_some() {
                        "Read through sudo, as this user does not see the whole system journal."
                    } else {
                        "This user does not see the whole system journal: save the host\u{2019}s sudo password to read every line."
                    }}
                </p>
            </Show>
            <pre class="svc-pre">
                {move || {
                    let text = sv.logs.with(|l| {
                        sv.log_search.with(|q| {
                            search_logs(l, q).into_iter().cloned().collect::<Vec<_>>().join("\n")
                        })
                    });
                    if text.is_empty() { "No log lines.".to_string() } else { text }
                }}
            </pre>
        }
    };

    // Redraws only when the selected service changes, not on every
    // refresh of the list (that would clear the log's inputs).
    let picked = Memo::new(move |_| {
        let u = sv.selected.get()?;
        sv.services
            .with(|s| s.iter().find(|s| s.unit == u).cloned())
    });
    let detail = move || {
        let s = picked.get()?;
        let actions = ServiceAction::ALL
            .into_iter()
            .map(|a| {
                let fits = a.fits(&s);
                view! {
                    <button
                        type="button"
                        class="secondary small"
                        disabled=move || !fits || sv.busy.get()
                        on:click=move |_| sv.ask_then(a)
                    >
                        {a.label()}
                    </button>
                }
            })
            .collect_view();
        let tab = move |p: Pane, label: &'static str| {
            view! {
                <button
                    type="button"
                    class="seg"
                    class:on=move || sv.pane.get() == p
                    on:click=move |_| sv.set_pane(p)
                >
                    {label}
                </button>
            }
        };
        Some(view! {
            <h3>{s.name().to_string()}</h3>
            <p class="muted small">{s.description.clone()}</p>
            <div class="actions">{actions}</div>
            {move || sv.note.get().map(|(t, err)| view! {
                <p class=if err { "err small" } else { "muted small" }>{t}</p>
            })}
            <div class="segs">
                {tab(Pane::Status, "Status")}
                {tab(Pane::Logs, "Logs")}
                {tab(Pane::UnitFile, "Unit file")}
            </div>
            {move || match sv.pane.get() {
                Pane::Status => status().into_any(),
                Pane::Logs => logs().into_any(),
                Pane::UnitFile => view! {
                    <pre class="svc-pre">
                        {move || sv.unit_file.get().unwrap_or_else(|| "Reading the unit file\u{2026}".into())}
                    </pre>
                }
                .into_any(),
            }}
        })
    };

    // Not redrawn by a refresh that finds nothing new (the panels keep
    // what was typed in them).
    let phase = Memo::new(move |_| sv.phase.get());
    let jobs = crate::jobs::Jx::new(sv);
    let pick = move |s: Sub| {
        let was = sv.sub.get_untracked();
        if was == s {
            return;
        }
        sv.sub.set(s);
        match s {
            Sub::Services => {
                if was == Sub::Journal {
                    sv.selected.set(None);
                    sv.pane.set(Pane::Status);
                    sv.reload();
                }
            }
            // No unit: the host's whole journal.
            Sub::Journal => {
                sv.pane.set(Pane::Logs);
                sv.select(String::new());
            }
            Sub::Jobs => jobs.load_soon(),
        }
    };

    view! {
        <div class="tmux-tab svc-tab">
            <header class="tmux-head">
                <h2>{format!("Services on {host_name}")}</h2>
                <span class="spacer"></span>
                <button
                    type="button"
                    class="secondary"
                    disabled=move || phase.get() != Phase::Ready && sv.sub.get() != Sub::Jobs
                    on:click=move |_| match sv.sub.get_untracked() {
                        Sub::Jobs => jobs.load_soon(),
                        _ => sv.reload(),
                    }
                >
                    "Refresh"
                </button>
            </header>
            {move || match phase.get() {
                Phase::Connecting => view! { <p class="muted">"Connecting\u{2026}"</p> }.into_any(),
                Phase::Closed(why) => view! { <p class="err">{why}</p> }.into_any(),
                p @ (Phase::Ready | Phase::NoSystemd) => {
                    let ready = p == Phase::Ready;
                    view! {
                        <div class="seg-bar svc-sub" role="tablist">
                            {Sub::ALL
                                .into_iter()
                                .map(|s| view! {
                                    <button
                                        type="button"
                                        class="seg"
                                        role="tab"
                                        class:on=move || sv.sub.get() == s
                                        on:click=move |_| pick(s)
                                    >
                                        {s.label()}
                                    </button>
                                })
                                .collect_view()}
                        </div>
                        {move || match (sv.sub.get(), ready) {
                            (Sub::Jobs, _) => crate::jobs::jobs_view(jobs).into_any(),
                            (_, false) => view! { <p class="muted">{NO_SYSTEMD_TEXT}</p> }.into_any(),
                            (Sub::Journal, true) => view! {
                                <div class="svc-journal">{logs}</div>
                            }
                            .into_any(),
                            (Sub::Services, true) => view! {
                                <div class="svc-body">
                                    <div class="svc-left">
                                        <div class="segs">
                                            {ServiceFilter::ALL
                                                .into_iter()
                                                .map(|f| view! {
                                                    <button
                                                        type="button"
                                                        class="seg"
                                                        class:on=move || sv.filter.get() == f
                                                        on:click=move |_| sv.filter.set(f)
                                                    >
                                                        {f.label()}
                                                    </button>
                                                })
                                                .collect_view()}
                                        </div>
                                        {text_input(sv.search, "Search services", false)}
                                        <ul class="svc-list" on:scroll=move |ev| track_scroll(sv.scroll, ev)>{list}</ul>
                                    </div>
                                    <div class="svc-right">{detail}</div>
                                </div>
                            }
                            .into_any(),
                        }}
                    }
                    .into_any()
                }
            }}
        </div>
    }
}
