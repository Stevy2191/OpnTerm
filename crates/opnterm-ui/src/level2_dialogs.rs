// SPDX-License-Identifier: GPL-3.0-or-later
//! A host's tunnels on the server, and what the server is told about a
//! host's monitoring.

use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};
use opnterm_core::ids::WorkspaceId;
use opnterm_proto::level2::{
    MAX_TUNNEL_FORWARDS, Tunnel, TunnelForward, TunnelRequest, TunnelState,
};
use opnterm_state::AppData;
use opnterm_sync::SyncError;
use uuid::Uuid;

use crate::dialogs::Dismissed;
use crate::server_sessions::session_call;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, error_text, field, modal_footer, modal_panel,
};

/// Called after a change was saved on the server (to refresh lists).
pub type OnSaved = Rc<dyn Fn(&mut App)>;

pub(crate) fn not_signed_in() -> String {
    "Sign in to this workspace first.".into()
}

pub(crate) fn interrupted() -> SyncError {
    SyncError::Network("interrupted".into())
}

/// This device's offset from UTC, in minutes.
pub fn local_offset_minutes() -> i16 {
    (chrono::Local::now().offset().local_minus_utc() / 60) as i16
}

pub(crate) fn title(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(16.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(text.into())
}

/// "→ port 20001 · listening · 2 connections" for a tunnel on the server.
pub fn tunnel_text(t: &Tunnel) -> String {
    let at = if t.published {
        format!("published on port {}", t.port)
    } else {
        format!("port {} (Docker network)", t.port)
    };
    let state = match t.state {
        TunnelState::Starting => "starting".to_string(),
        TunnelState::Listening => match t.connections {
            0 => "listening".to_string(),
            1 => "listening \u{b7} 1 connection".to_string(),
            n => format!("listening \u{b7} {n} connections"),
        },
        TunnelState::Failed => format!(
            "failed: {}",
            t.error.as_deref().unwrap_or("no reason given")
        ),
    };
    format!("\u{2192} {at} \u{b7} {state}")
}

// ----- Tunnels of a host -----

pub struct ServerTunnelsDialog {
    data: Entity<AppData>,
    ws: WorkspaceId,
    host: Uuid,
    name: String,
    forwards: Vec<TunnelForward>,
    /// How each runs now (from the server).
    live: Vec<Tunnel>,
    input: Entity<TextField>,
    error: Option<String>,
    saving: bool,
    on_saved: OnSaved,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for ServerTunnelsDialog {}

impl Focusable for ServerTunnelsDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl ServerTunnelsDialog {
    /// `live`: the host's tunnels as the server lists them.
    pub fn new(
        data: Entity<AppData>,
        ws: WorkspaceId,
        host: Uuid,
        name: String,
        live: Vec<Tunnel>,
        on_saved: OnSaved,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextField::new("", cx).mono().placeholder("db.lan:5432"));
        let subs = vec![cx.subscribe(&input, |this: &mut Self, _, e, cx| match e {
            TextFieldEvent::Submit => this.add(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {}
        })];
        let forwards = live
            .iter()
            .map(|t| TunnelForward {
                to_host: t.to_host.clone(),
                to_port: t.to_port,
            })
            .collect();
        ServerTunnelsDialog {
            data,
            ws,
            host,
            name,
            forwards,
            live,
            input,
            error: None,
            saving: false,
            on_saved,
            _subs: subs,
        }
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().to_string();
        if text.trim().is_empty() {
            return;
        }
        match TunnelForward::parse(&text) {
            Ok(f) if self.forwards.contains(&f) => {
                self.error = Some(format!("{} is there already.", f.text()));
            }
            Ok(_) if self.forwards.len() >= MAX_TUNNEL_FORWARDS => {
                self.error = Some("At most 16 tunnels per host.".into());
            }
            Ok(f) => {
                self.forwards.push(f);
                self.error = None;
                self.input.update(cx, |i, cx| i.set_text("", cx));
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let this = cx.weak_entity();
        let started = set_server_tunnels(
            &self.data,
            self.ws,
            self.host,
            &self.name,
            self.forwards.clone(),
            cx,
            move |r, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.saving = false;
                    match r {
                        Ok(()) => {
                            (this.on_saved)(cx);
                            cx.emit(Dismissed);
                        }
                        Err(e) => {
                            this.error = Some(e);
                            cx.notify();
                        }
                    }
                });
            },
        );
        if started {
            self.saving = true;
        } else {
            self.error = Some(not_signed_in());
        }
        cx.notify();
    }
}

/// Sets host `host`'s tunnels on the server to `forwards` (none removes
/// them) and keeps that in the run history (#108); `done` gets how it went.
/// False when the workspace's account is not signed in (nothing sent).
///
/// An approval rule may hold starting tunnels on the host (#110): then they
/// are set once approved, with the approval for the server to check.
pub fn set_server_tunnels(
    data: &Entity<AppData>,
    ws: WorkspaceId,
    host: Uuid,
    name: &str,
    forwards: Vec<TunnelForward>,
    cx: &mut App,
    done: impl FnOnce(Result<(), String>, &mut App) + 'static,
) -> bool {
    if crate::server_sessions::ServerSessions::live_for(data, ws, cx).is_none() {
        return false;
    }
    if forwards.is_empty() {
        return set_tunnels_now(data, ws, host, name, forwards, None, cx, done);
    }
    let item = crate::approvals::Item::new(
        ws,
        opnterm_core::ids::HostId(host),
        opnterm_proto::approvals::ActionKind::Tunnel,
        "Tunnels on the server",
    )
    .detail(
        &forwards
            .iter()
            .map(|f| f.text())
            .collect::<Vec<_>>()
            .join(", "),
    )
    .again(opnterm_core::run_history::Again::ServerTunnels {
        forwards: forwards.iter().map(|f| f.text()).collect(),
    });
    let (d, name) = (data.clone(), name.to_string());
    crate::approvals::guard(data, vec![item], cx, move |ids, cx| {
        let ids = ids.to_vec();
        let d2 = d.clone();
        let started = set_tunnels_now(
            &d,
            ws,
            host,
            &name,
            forwards,
            ids.first().copied(),
            cx,
            move |r, cx| {
                // The server takes the approval when it needs it; else it
                // is reported used here.
                if r.is_ok() && !ids.is_empty() {
                    crate::approvals::ran(&d2, ws, &ids, cx);
                }
                done(r, cx)
            },
        );
        if !started {
            crate::server_close::toast(not_signed_in(), None, cx);
        }
        false
    });
    true
}

#[allow(clippy::too_many_arguments)]
fn set_tunnels_now(
    data: &Entity<AppData>,
    ws: WorkspaceId,
    host: Uuid,
    name: &str,
    forwards: Vec<TunnelForward>,
    approval: Option<Uuid>,
    cx: &mut App,
    done: impl FnOnce(Result<(), String>, &mut App) + 'static,
) -> bool {
    let entry = server_tunnels_entry(ws, host, name, &forwards);
    let req = TunnelRequest { forwards, approval };
    let Some(rx) = session_call(data, ws, cx, move |client, shared| async move {
        opnterm_sync::level2::set_tunnels(&client, &shared, host, &req).await
    }) else {
        return false;
    };
    cx.spawn(async move |cx| {
        let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
        cx.update(|cx| {
            let mut entry = entry;
            let r = r.map(|_| ()).map_err(|e| e.user_message());
            entry.action_ended(
                r.as_ref().err().map(String::as_str),
                opnterm_state::now_ms(),
            );
            crate::run_books::log(entry, cx);
            done(r, cx);
        });
    })
    .detach();
    true
}

/// The run history entry (#108) of setting a host's tunnels on the
/// server (they run there, so the entry is the change, not the tunnel).
fn server_tunnels_entry(
    ws: WorkspaceId,
    host: Uuid,
    name: &str,
    forwards: &[TunnelForward],
) -> opnterm_core::run_history::RunEntry {
    use opnterm_core::run_history::{Again, RunEntry, RunKind};
    let forwards: Vec<String> = forwards.iter().map(|f| f.text()).collect();
    let title = if forwards.is_empty() {
        "Stop tunnels on the server"
    } else {
        "Tunnels on the server"
    };
    let mut e = RunEntry::action(
        RunKind::Tunnel,
        title,
        ws,
        opnterm_core::ids::HostId(host),
        name,
        &crate::run_books::device_name(),
        Some(Again::ServerTunnels {
            forwards: forwards.clone(),
        }),
        opnterm_state::now_ms(),
    );
    e.detail = forwards.join(", ");
    e
}

impl Render for ServerTunnelsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut list = div().flex().flex_col().gap(px(6.0));
        if self.forwards.is_empty() {
            list = list.child(caption("No tunnels on the server for this host.", &theme));
        }
        for (i, f) in self.forwards.iter().enumerate() {
            let live = self
                .live
                .iter()
                .find(|t| t.to_host == f.to_host && t.to_port == f.to_port);
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_family(theme.mono_font.clone()).child(f.text()))
                            .child(caption(
                                live.map_or_else(
                                    || "new: starts when saved".to_string(),
                                    tunnel_text,
                                ),
                                &theme,
                            )),
                    )
                    .child(
                        button(("tun-remove", i), "Remove", ButtonKind::Secondary, &theme)
                            .h(px(28.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.forwards.len() {
                                    this.forwards.remove(i);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        backdrop().child(
            modal_panel(560.0, &theme)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(title(format!("Tunnels on the server: {}", self.name)))
                        .child(caption(
                            "Like ssh -L, run by the server with the credential it keeps, also \
                             when no device is on. Each listens on a port of the server, \
                             reachable from its Docker network only, unless an admin \
                             publishes it.",
                            &theme,
                        ))
                        .child(
                            div()
                                .id("server-tunnels")
                                .max_h(px(300.0))
                                .overflow_y_scroll()
                                .child(list),
                        )
                        .child(field(
                            "Add a tunnel to (as the host sees it)",
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .child(div().flex_1().child(self.input.clone()))
                                .child(
                                    button("tun-add", "Add", ButtonKind::Secondary, &theme)
                                        .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                                ),
                            &theme,
                        ))
                        .children(self.error.clone().map(|e| error_text(e, &theme))),
                )
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(
                            button("cancel", "Cancel", ButtonKind::Secondary, &theme)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        )
                        .child(
                            button(
                                "save",
                                if self.saving {
                                    "Saving\u{2026}"
                                } else {
                                    "Save"
                                },
                                ButtonKind::Primary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}

/// Tells the server what it should alert on and how often to check `host`
/// (every Monitoring setting, as resolved here), after any of them changed,
/// when the host's credential is kept on the server (#127). Nothing is sent
/// when the account is not signed in, the host is not kept there, or the
/// server keeps nothing for it yet (the next session start stores it with
/// these).
pub fn push_host_scope(data: &Entity<AppData>, host: &opnterm_core::model::Host, cx: &mut App) {
    use opnterm_core::model::ServerSessions as Kept;
    let ws = host.workspace;
    let (scope, kept) = {
        let d = data.read(cx);
        let (Some(snap), Some(w)) = (d.snapshot(ws), d.workspace(ws)) else {
            return;
        };
        let e = opnterm_state::host_draft::effective(host, snap, w);
        (
            opnterm_core::inherit::monitor_scope(host, &snap.folders, &w.defaults),
            e.server_sessions.value == Kept::Stored,
        )
    };
    if !kept {
        return;
    }
    let id = host.id.0;
    let req = opnterm_sync::level2::scope_request(&scope);
    let Some(rx) = session_call(data, ws, cx, move |client, shared| async move {
        opnterm_sync::level2::set_scope(&client, &shared, id, &req).await
    }) else {
        return;
    };
    cx.spawn(async move |_| {
        // Best effort: a refusal changes nothing the user can act on here.
        let _ = rx.recv().await;
    })
    .detach();
}

/// Takes the snapshot for [`push_changed_scopes`]: call it before the save.
pub fn scopes_before(
    data: &Entity<AppData>,
    ws: opnterm_core::ids::WorkspaceId,
    cx: &App,
) -> Option<opnterm_core::inherit::ScopeSnapshot> {
    let d = data.read(cx);
    let (snap, w) = (d.snapshot(ws)?, d.workspace(ws)?);
    Some(opnterm_core::inherit::ScopeSnapshot::new(
        &snap.hosts,
        &snap.folders,
        &w.defaults,
    ))
}

/// After a save of a folder's Host settings or of the workspace's Host
/// defaults: tells the server the scope of each kept host whose Collect
/// metrics or Ignore mounts changed with it (hosts that override the
/// setting, and hosts the server does not keep, are left alone). Best
/// effort, like [`push_host_scope`].
pub fn push_changed_scopes(
    data: &Entity<AppData>,
    ws: opnterm_core::ids::WorkspaceId,
    before: Option<opnterm_core::inherit::ScopeSnapshot>,
    cx: &mut App,
) {
    let Some(before) = before else {
        return;
    };
    let scopes = {
        let d = data.read(cx);
        let (Some(snap), Some(w)) = (d.snapshot(ws), d.workspace(ws)) else {
            return;
        };
        opnterm_core::inherit::changed_scopes(&before, (&snap.hosts, &snap.folders, &w.defaults))
    };
    for (id, scope) in scopes {
        let req = opnterm_sync::level2::scope_request(&scope);
        let Some(rx) = session_call(data, ws, cx, move |client, shared| async move {
            opnterm_sync::level2::set_scope(&client, &shared, id.0, &req).await
        }) else {
            return;
        };
        cx.spawn(async move |_| {
            let _ = rx.recv().await;
        })
        .detach();
    }
}
