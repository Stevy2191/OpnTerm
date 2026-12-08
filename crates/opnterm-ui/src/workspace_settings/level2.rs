// SPDX-License-Identifier: GPL-3.0-or-later
//! "Kept on the server" (level 2): the hosts whose credential the server
//! keeps, their tunnels on the server, the scheduled snippets, and for an
//! admin every account's tunnels with Publish.

use std::rc::Rc;

use gpui::{AppContext, Context, ParentElement, Styled, div, prelude::*, px};
use opnterm_core::ids::WorkspaceId;
use opnterm_proto::level2::{ScheduleList, StoredList, TunnelList};
use opnterm_proto::server_sessions::Protocol;
use opnterm_sync::SyncError;
use uuid::Uuid;

use super::{WorkspacesPane, row, small, small_i};
use crate::dialogs::ConfirmDialog;
use crate::level2_dialogs::{
    OnSaved, RunsDialog, ScheduleDialog, ServerTunnelsDialog, local_offset_minutes, run_text,
    tunnel_text,
};
use crate::server_sessions::session_call;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, caption};

/// What the server keeps for this account.
#[derive(Clone, Debug)]
pub(super) struct Kept {
    stored: StoredList,
    tunnels: TunnelList,
    schedules: ScheduleList,
}

type Loaded<T> = Option<Result<T, String>>;

fn interrupted() -> SyncError {
    SyncError::Network("interrupted".into())
}

impl WorkspacesPane {
    pub(super) fn load_kept(&mut self, ws: WorkspaceId, force: bool, cx: &mut Context<Self>) {
        if self.kept.contains_key(&ws) && !force {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            let stored = opnterm_sync::level2::stored_credentials(&client, &shared).await?;
            let tunnels = opnterm_sync::level2::tunnels(&client, &shared).await?;
            let schedules = opnterm_sync::level2::schedules(&client, &shared).await?;
            Ok::<_, SyncError>(Kept {
                stored,
                tunnels,
                schedules,
            })
        }) else {
            return;
        };
        self.kept.entry(ws).or_insert(None);
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.kept.insert(ws, Some(r.map_err(|e| e.user_message())));
                cx.notify();
            });
        })
        .detach();
    }

    fn refresher(&self, ws: WorkspaceId, cx: &mut Context<Self>) -> OnSaved {
        let pane = cx.weak_entity();
        Rc::new(move |cx| {
            let _ = pane.update(cx, |this, cx| this.load_kept(ws, true, cx));
        })
    }

    /// Runs `call` on the server, then reloads; an error is shown.
    fn kept_call<Fut>(
        &mut self,
        ws: WorkspaceId,
        cx: &mut Context<Self>,
        call: impl FnOnce(
            std::sync::Arc<opnterm_sync::ServerClient<opnterm_sync::HttpTransport>>,
            opnterm_sync::SharedSession,
        ) -> Fut,
    ) where
        Fut: std::future::Future<Output = Result<(), SyncError>> + Send + 'static,
    {
        let Some(rx) = session_call(&self.data, ws, cx, call) else {
            self.error = Some("Sign in to this workspace first.".into());
            cx.notify();
            return;
        };
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                if let Err(e) = r {
                    this.error = Some(e.user_message());
                }
                this.load_kept(ws, true, cx);
            });
        })
        .detach();
    }

    fn host_name(&self, ws: WorkspaceId, host: Uuid, cx: &Context<Self>) -> Option<String> {
        self.data.read(cx).snapshot(ws).and_then(|s| {
            s.hosts
                .iter()
                .find(|h| h.id.0 == host)
                .map(|h| h.name.clone())
        })
    }

    /// Whether `host` is still set to "Kept" in this vault (directly or from
    /// its folder or workspace).
    fn wants_kept(&self, ws: WorkspaceId, host: Uuid, cx: &Context<Self>) -> bool {
        let d = self.data.read(cx);
        let (Some(snap), Some(w)) = (d.snapshot(ws), d.workspace(ws)) else {
            return false;
        };
        snap.hosts.iter().find(|h| h.id.0 == host).is_some_and(|h| {
            opnterm_state::host_draft::effective(h, snap, w)
                .server_sessions
                .value
                == opnterm_core::model::ServerSessions::Stored
        })
    }

    fn confirm_forget(
        &mut self,
        ws: WorkspaceId,
        host: Uuid,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let data = self.data.clone();
        let pane = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Forget {name} on the server?"),
                "The server deletes the credential it keeps for this host, with its tunnels, \
                 scheduled snippets and their runs, and its metrics. Set the host back to \
                 \u{201c}Kept\u{201d} to keep it again."
                    .to_string(),
                "Forget",
                move |cx| {
                    let rx = session_call(&data, ws, cx, move |client, shared| async move {
                        opnterm_sync::level2::forget_credential(&client, &shared, host).await
                    })
                    .ok_or_else(|| "Sign in to this workspace first.".to_string())?;
                    // Gone from the list at once; back with the next fetch
                    // if the server refuses (#117).
                    let _ = pane.update(cx, |this, cx| {
                        if let Some(Some(Ok(k))) = this.kept.get_mut(&ws) {
                            k.stored.credentials.retain(|c| c.host != host);
                            k.tunnels.tunnels.retain(|t| t.host != host);
                            k.schedules.schedules.retain(|s| s.host != host);
                        }
                        cx.notify();
                    });
                    let pane = pane.clone();
                    cx.spawn(async move |cx| {
                        let r = rx.recv().await;
                        let _ = pane.update(cx, |this, cx| {
                            if let Ok(Err(e)) = r {
                                this.error = Some(e.user_message());
                            }
                            this.load_kept(ws, true, cx);
                        });
                    })
                    .detach();
                    Ok(())
                },
                cx,
            )
        });
        self.show(view, cx);
    }

    fn confirm_remove_schedule(
        &mut self,
        ws: WorkspaceId,
        id: Uuid,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let data = self.data.clone();
        let pane = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Delete \u{201c}{name}\u{201d}?"),
                "It stops running, and its runs are deleted from the server.".to_string(),
                "Delete",
                move |cx| {
                    let rx = session_call(&data, ws, cx, move |client, shared| async move {
                        opnterm_sync::level2::remove_schedule(&client, &shared, id).await
                    })
                    .ok_or_else(|| "Sign in to this workspace first.".to_string())?;
                    let pane = pane.clone();
                    cx.spawn(async move |cx| {
                        let r = rx.recv().await;
                        let _ = pane.update(cx, |this, cx| {
                            if let Ok(Err(e)) = r {
                                this.error = Some(e.user_message());
                            }
                            this.load_kept(ws, true, cx);
                        });
                    })
                    .detach();
                    Ok(())
                },
                cx,
            )
        });
        self.show(view, cx);
    }

    /// "Kept on the server": shown when level 2 is on and this account may
    /// use it.
    pub(super) fn kept_group(
        &mut self,
        ws: WorkspaceId,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> Option<gpui::Div> {
        let on = matches!(self.sessions.get(&ws), Some(Some(Ok(st))) if st.allowed && st.stored);
        if !on {
            return None;
        }
        self.load_kept(ws, false, cx);
        let refresh = small("kept-refresh", "Refresh", ButtonKind::Secondary, theme)
            .on_click(cx.listener(move |this, _, _, cx| this.load_kept(ws, true, cx)));
        let k = match self.kept.get(&ws)? {
            None => return None,
            Some(Err(e)) => {
                return Some(row("Kept hosts", Some(e.clone()), refresh, theme));
            }
            Some(Ok(k)) => k.clone(),
        };
        let mut out = div().flex().flex_col().child(row(
            "Kept hosts",
            Some(
                "Hosts set to \u{201c}Kept\u{201d} keep their credential here, sealed with the \
                 server\u{2019}s key, so the server can run tunnels, checks and scheduled \
                 snippets with no device on. It is sent again each time you connect."
                    .into(),
            ),
            refresh,
            theme,
        ));
        if k.stored.credentials.is_empty() {
            out = out.child(caption(
                "Nothing yet: set a host\u{2019}s Server sessions to \u{201c}Kept\u{201d} and \
                 connect to it once.",
                theme,
            ));
        }
        let mut ssh_hosts = Vec::new();
        for (i, c) in k.stored.credentials.iter().enumerate() {
            let name = self
                .host_name(ws, c.host, cx)
                .unwrap_or_else(|| format!("{}:{}", c.address, c.port));
            if c.protocol == Protocol::Ssh {
                ssh_hosts.push((c.host, name.clone()));
            }
            let tunnels: Vec<_> = k
                .tunnels
                .tunnels
                .iter()
                .filter(|t| t.host == c.host)
                .cloned()
                .collect();
            let mut details = vec![format!("{}:{}", c.address, c.port)];
            if !self.wants_kept(ws, c.host, cx) {
                details.push("no longer set to Kept here: Forget deletes it".into());
            }
            if c.metrics {
                details.push("monitored".into());
            }
            match tunnels.len() {
                0 => {}
                1 => details.push("1 tunnel".into()),
                n => details.push(format!("{n} tunnels")),
            }
            if tunnels
                .iter()
                .any(|t| t.state == opnterm_proto::level2::TunnelState::Failed)
            {
                details.push("a tunnel failed".into());
            }
            let host = c.host;
            let (tn, fname) = (name.clone(), name.clone());
            let data = self.data.clone();
            let on_saved = self.refresher(ws, cx);
            let control = div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .when(c.protocol == Protocol::Ssh, |d| {
                    d.child(
                        small_i(
                            ("kept-tunnels", i),
                            "Tunnels\u{2026}",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let (data, on_saved, live, tn) =
                                (data.clone(), on_saved.clone(), tunnels.clone(), tn.clone());
                            let view = cx.new(|cx| {
                                ServerTunnelsDialog::new(data, ws, host, tn, live, on_saved, cx)
                            });
                            this.show(view, cx);
                        })),
                    )
                })
                .child(
                    small_i(
                        ("kept-forget", i),
                        "Forget\u{2026}",
                        ButtonKind::Secondary,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_forget(ws, host, fname.clone(), cx)
                    })),
                );
            out = out.child(row(&name, Some(details.join(" \u{b7} ")), control, theme));
        }
        // Scheduled snippets.
        let new_btn = small("sched-new", "New\u{2026}", ButtonKind::Secondary, theme);
        let new_btn = if ssh_hosts.is_empty() {
            crate::widgets::disabled(new_btn)
        } else {
            let (data, on_saved, hosts) =
                (self.data.clone(), self.refresher(ws, cx), ssh_hosts.clone());
            new_btn.on_click(cx.listener(move |this, _, _, cx| {
                let (data, on_saved, hosts) = (data.clone(), on_saved.clone(), hosts.clone());
                let view = cx.new(|cx| ScheduleDialog::new(data, ws, None, hosts, on_saved, cx));
                this.show(view, cx);
            }))
        };
        out = out.child(row(
            "Scheduled snippets",
            Some(format!(
                "Run by the server on a kept SSH host. {} of 20.",
                k.schedules.schedules.len()
            )),
            new_btn,
            theme,
        ));
        let now = chrono::Utc::now().timestamp();
        let offset = local_offset_minutes();
        for (i, s) in k.schedules.schedules.iter().enumerate() {
            let on_host = self
                .host_name(ws, s.host, cx)
                .unwrap_or_else(|| "a host no longer kept".into());
            let mut details = vec![
                format!("on {on_host}"),
                if s.enabled {
                    s.schedule.describe(offset)
                } else {
                    "off".into()
                },
            ];
            if let Some(l) = &s.last {
                details.push(format!("last: {}", run_text(l, now)));
            }
            let (id, name) = (s.id, s.name.clone());
            let (rname, dname) = (name.clone(), name.clone());
            let (data, rdata, on_saved, hosts, existing) = (
                self.data.clone(),
                self.data.clone(),
                self.refresher(ws, cx),
                ssh_hosts.clone(),
                s.clone(),
            );
            let control = div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(
                    small_i(("sched-run", i), "Run now", ButtonKind::Secondary, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.note = Some("Started on the server: see its runs.".into());
                            this.kept_call(ws, cx, move |client, shared| async move {
                                opnterm_sync::level2::run_schedule_now(&client, &shared, id).await
                            })
                        }),
                    ),
                )
                .child(
                    small_i(
                        ("sched-runs", i),
                        "Runs\u{2026}",
                        ButtonKind::Secondary,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (data, rname) = (rdata.clone(), rname.clone());
                        let view = cx.new(|cx| RunsDialog::new(data, ws, id, rname, cx));
                        this.show(view, cx);
                    })),
                )
                .child(
                    small_i(
                        ("sched-edit", i),
                        "Edit\u{2026}",
                        ButtonKind::Secondary,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (data, on_saved, hosts, existing) = (
                            data.clone(),
                            on_saved.clone(),
                            hosts.clone(),
                            existing.clone(),
                        );
                        let view = cx.new(|cx| {
                            ScheduleDialog::new(data, ws, Some(existing), hosts, on_saved, cx)
                        });
                        this.show(view, cx);
                    })),
                )
                .child(
                    small_i(
                        ("sched-del", i),
                        "Delete\u{2026}",
                        ButtonKind::Secondary,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_remove_schedule(ws, id, dname.clone(), cx)
                    })),
                );
            out = out.child(row(&name, Some(details.join(" \u{b7} ")), control, theme));
        }
        Some(out)
    }

    pub(super) fn load_admin_tunnels(
        &mut self,
        ws: WorkspaceId,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        if self.admin_tunnels.contains_key(&ws) && !force {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            opnterm_sync::level2::admin_tunnels(&client, &shared).await
        }) else {
            return;
        };
        self.admin_tunnels.entry(ws).or_insert(None);
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.admin_tunnels
                    .insert(ws, Some(r.map_err(|e| e.user_message())));
                cx.notify();
            });
        })
        .detach();
    }

    fn publish(&mut self, ws: WorkspaceId, id: Uuid, published: bool, cx: &mut Context<Self>) {
        let Some(rx) = session_call(&self.data, ws, cx, move |client, shared| async move {
            opnterm_sync::level2::admin_publish_tunnel(&client, &shared, id, published).await
        }) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                let r = r.map_err(|e| e.user_message());
                if let Err(e) = &r {
                    this.error = Some(e.clone());
                }
                if r.is_ok() {
                    this.admin_tunnels.insert(ws, Some(r));
                }
                this.load_kept(ws, true, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Admin: every account's tunnels on the server, with Publish.
    pub(super) fn admin_tunnels_group(
        &mut self,
        ws: WorkspaceId,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        self.load_admin_tunnels(ws, false, cx);
        let refresh = small("adm-tun-refresh", "Refresh", ButtonKind::Ghost, theme)
            .on_click(cx.listener(move |this, _, _, cx| this.load_admin_tunnels(ws, true, cx)));
        let mut g = div().flex().flex_col().pt(px(10.0));
        let list = match self.admin_tunnels.get(&ws) {
            Some(Some(Ok(l))) => l.clone(),
            Some(Some(Err(e))) => {
                return g.child(row(
                    "Tunnels on the server",
                    Some(e.clone()),
                    refresh,
                    theme,
                ));
            }
            _ => return g,
        };
        let range = match list.published_ports {
            Some((a, b)) => format!(
                "Published tunnels use ports {a}\u{2013}{b}, which must be mapped to the \
                 server\u{2019}s host (compose ports)."
            ),
            None => "Publishing is off. On the server\u{2019}s host, run \
                     `opnterm-server publish PORT` to publish a port."
                .into(),
        };
        g = g.child(row(
            &format!("Tunnels on the server ({})", list.tunnels.len()),
            Some(format!(
                "Reachable from the server\u{2019}s Docker network only, unless published. {range}"
            )),
            refresh,
            theme,
        ));
        for (i, t) in list.tunnels.iter().enumerate() {
            let who = t.email.clone().unwrap_or_default();
            let label = format!("{}:{} ({who})", t.to_host, t.to_port);
            let (id, published) = (t.id, t.published);
            let b = small_i(
                ("adm-tun-pub", i),
                if published { "Unpublish" } else { "Publish" },
                ButtonKind::Secondary,
                theme,
            );
            let b = if !published && list.published_ports.is_none() {
                crate::widgets::disabled(b)
            } else {
                b.on_click(cx.listener(move |this, _, _, cx| this.publish(ws, id, !published, cx)))
            };
            g = g.child(row(&label, Some(tunnel_text(t)), b, theme));
        }
        g
    }
}

/// The state kept per workspace by the pane.
pub(super) type KeptState = Loaded<Kept>;
pub(super) type AdminTunnelsState = Loaded<TunnelList>;
