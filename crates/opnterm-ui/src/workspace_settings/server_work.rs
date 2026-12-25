// SPDX-License-Identifier: GPL-3.0-or-later
//! What the server runs by itself: the hosts' tunnels on it, the scheduled
//! snippets, and for an admin every account's tunnels with Publish.

use std::rc::Rc;

use gpui::{AppContext, Context, ParentElement, Styled, div, prelude::*, px};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::server_work::{Place, for_schedule, places};
use opnterm_proto::level2::{ScheduleList, TunnelList};
use opnterm_state::AppData;
use opnterm_sync::SyncError;
use opnterm_sync::server_page::NO_HOST;
use uuid::Uuid;

use super::{WorkspacesPane, row, small, small_i};
use crate::dialogs::ConfirmDialog;
use crate::schedules_dialog::{RunsDialog, ScheduleDialog, run_text};
use crate::server_sessions::session_call;
use crate::server_tunnels::{OnSaved, local_offset_minutes, tunnel_text};
use crate::theme::Theme;
use crate::widgets::ButtonKind;

/// The workspaces of the server account `ws` is in.
fn account_workspaces(d: &AppData, ws: WorkspaceId) -> Vec<WorkspaceId> {
    d.account_of(ws)
        .map_or_else(|| vec![ws], |a| d.workspaces_of(a))
}

/// What the server runs for this account.
#[derive(Clone, Debug)]
pub(super) struct Work {
    pub(super) tunnels: TunnelList,
    pub(super) schedules: ScheduleList,
}

type Loaded<T> = Option<Result<T, String>>;

fn interrupted() -> SyncError {
    SyncError::Network("interrupted".into())
}

impl WorkspacesPane {
    pub(super) fn load_work(&mut self, ws: WorkspaceId, force: bool, cx: &mut Context<Self>) {
        if self.work.contains_key(&ws) && !force {
            return;
        }
        let Some(rx) = session_call(&self.data, ws, cx, |client, shared| async move {
            let tunnels = opnterm_sync::hub_work::tunnels(&client, &shared).await?;
            let schedules = opnterm_sync::hub_work::schedules(&client, &shared).await?;
            Ok::<_, SyncError>(Work { tunnels, schedules })
        }) else {
            return;
        };
        self.work.entry(ws).or_insert(None);
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| Err(interrupted()));
            let _ = this.update(cx, |this, cx| {
                this.work.insert(ws, Some(r.map_err(|e| e.user_message())));
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresher(&self, ws: WorkspaceId, cx: &mut Context<Self>) -> OnSaved {
        let pane = cx.weak_entity();
        Rc::new(move |cx| {
            let _ = pane.update(cx, |this, cx| this.load_work(ws, true, cx));
        })
    }

    /// Runs `call` on the server, then reloads; an error is shown.
    fn work_call<Fut>(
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
                this.load_work(ws, true, cx);
            });
        })
        .detach();
    }

    pub(super) fn host_name(
        &self,
        ws: WorkspaceId,
        host: Uuid,
        cx: &Context<Self>,
    ) -> Option<String> {
        let d = self.data.read(cx);
        account_workspaces(d, ws).into_iter().find_map(|w| {
            d.snapshot(w)?
                .hosts
                .iter()
                .find(|h| h.id.0 == host)
                .map(|h| h.name.clone())
        })
    }

    /// Whether the person may change what runs on `host`: not as a User of
    /// its shared workspace.
    fn may_change(&self, ws: WorkspaceId, host: Uuid, cx: &Context<Self>) -> bool {
        let d = self.data.read(cx);
        let has = |w: &WorkspaceId| {
            d.snapshot(*w)
                .is_some_and(|s| s.hosts.iter().any(|h| h.id.0 == host))
        };
        let of = account_workspaces(d, ws).into_iter().find(has);
        of.is_none_or(|w| d.can_edit(w))
    }

    /// Where the server can run what, in every workspace of `ws`'s account
    /// that is open here.
    pub(super) fn places(&self, ws: WorkspaceId, cx: &Context<Self>) -> Vec<Place> {
        let d = self.data.read(cx);
        let mut out: Vec<Place> = account_workspaces(d, ws)
            .into_iter()
            .filter_map(|w| Some(places(d.snapshot(w)?, d.workspace(w)?, d.can_edit(w))))
            .flatten()
            .collect();
        out.sort_by_key(|p| p.name.to_lowercase());
        out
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
                        opnterm_sync::hub_work::remove_schedule(&client, &shared, id).await
                    })
                    .ok_or_else(|| "Sign in to this workspace first.".to_string())?;
                    let pane = pane.clone();
                    cx.spawn(async move |cx| {
                        let r = rx.recv().await;
                        let _ = pane.update(cx, |this, cx| {
                            if let Ok(Err(e)) = r {
                                this.error = Some(e.user_message());
                            }
                            this.load_work(ws, true, cx);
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

    /// The scheduled snippets' rows, and the New button.
    pub(super) fn schedule_rows(
        &mut self,
        ws: WorkspaceId,
        k: &Work,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> (gpui::Stateful<gpui::Div>, gpui::Div) {
        let places = for_schedule(&self.places(ws, cx));
        // Scheduled snippets.
        let new_btn = small("sched-new", "New\u{2026}", ButtonKind::Secondary, theme);
        let new_btn = if places.iter().all(|p| p.snippets.is_empty()) {
            crate::widgets::disabled(new_btn)
        } else {
            let (data, on_saved, places) =
                (self.data.clone(), self.refresher(ws, cx), places.clone());
            new_btn.on_click(cx.listener(move |this, _, _, cx| {
                let (data, on_saved, places) = (data.clone(), on_saved.clone(), places.clone());
                let view = cx.new(|cx| ScheduleDialog::new(data, ws, None, places, on_saved, cx));
                this.show(view, cx);
            }))
        };
        let mut out = div().flex().flex_col();
        let now = chrono::Utc::now().timestamp();
        let offset = local_offset_minutes();
        for (i, s) in k.schedules.schedules.iter().enumerate() {
            let on_host = self
                .host_name(ws, s.host, cx)
                .unwrap_or_else(|| NO_HOST.into());
            let mut details = vec![format!("on {on_host}"), s.when_text(offset)];
            if let Some(l) = &s.last {
                details.push(format!("last: {}", run_text(l, now)));
            }
            let (id, name) = (s.id, s.name.clone());
            let (rname, dname) = (name.clone(), name.clone());
            let (data, rdata, on_saved, places, existing) = (
                self.data.clone(),
                self.data.clone(),
                self.refresher(ws, cx),
                places.clone(),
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
                            this.work_call(ws, cx, move |client, shared| async move {
                                opnterm_sync::hub_work::run_schedule_now(&client, &shared, id).await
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
                .when(self.may_change(ws, s.host, cx), |d| {
                    d.child(
                        small_i(
                            ("sched-edit", i),
                            "Edit\u{2026}",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let (data, on_saved, places, existing) = (
                                data.clone(),
                                on_saved.clone(),
                                places.clone(),
                                existing.clone(),
                            );
                            let view = cx.new(|cx| {
                                ScheduleDialog::new(data, ws, Some(existing), places, on_saved, cx)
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
                    )
                });
            out = out.child(row(&name, Some(details.join(" \u{b7} ")), control, theme));
        }
        (new_btn, out)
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
            opnterm_sync::hub_work::admin_tunnels(&client, &shared).await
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
            opnterm_sync::hub_work::admin_publish_tunnel(&client, &shared, id, published).await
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
                this.load_work(ws, true, cx);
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
pub(super) type WorkState = Loaded<Work>;
pub(super) type AdminTunnelsState = Loaded<TunnelList>;
