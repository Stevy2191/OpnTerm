// SPDX-License-Identifier: GPL-3.0-or-later
//! "Share host…" (#131): who else uses one host of a server workspace, and
//! the end of a host someone else shared. What they say and do is in
//! [`opnterm_sync::host_shares`].

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::*, px,
};
use opnterm_core::ids::{AccountId, HostId, WorkspaceId};
use opnterm_proto::sharing::HostShareList;
use opnterm_state::AppData;
use opnterm_sync::host_shares::{self, Act};
use opnterm_sync::{SyncError, members, server_text};

use crate::dialogs::{ConfirmDialog, Dismissed};
use crate::members::line;
use crate::modal::ModalLayer;
use crate::server_dialogs::title;
use crate::server_sessions::account_call;
use crate::sync_runner::sync_now;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, disabled, error_text, field, modal_footer, modal_panel,
    modal_room,
};

pub struct HostSharesDialog {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    account: AccountId,
    host: HostId,
    host_name: String,
    /// Why it can't be shared.
    why_not: Option<String>,
    list: Option<HostShareList>,
    busy: bool,
    error: Option<String>,
    note: Option<String>,
    name: Entity<TextField>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<Dismissed> for HostSharesDialog {}

impl Focusable for HostSharesDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Shows the dialog for `host` of the server workspace `ws`.
pub fn show_host_shares(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    ws: WorkspaceId,
    host: HostId,
    cx: &mut App,
) {
    let d = data.read(cx);
    let (Some(account), Some(w), Some(snap)) = (d.account_of(ws), d.workspace(ws), d.snapshot(ws))
    else {
        return;
    };
    let Some(h) = snap.hosts.iter().find(|h| h.id == host) else {
        return;
    };
    let (host_name, why_not) = (h.name.clone(), host_shares::why_not(h, snap, w));
    let (d, m) = (data.clone(), modals.clone());
    let view = cx.new(|cx| {
        let name = cx.new(|cx| TextField::new("", cx).placeholder(members::INVITE_NAME));
        let sub = cx.subscribe(&name, |this: &mut HostSharesDialog, _, ev, cx| match ev {
            TextFieldEvent::Submit => this.share(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {}
        });
        let mut this = HostSharesDialog {
            data: d,
            modals: m,
            account,
            host,
            host_name,
            why_not,
            list: None,
            busy: false,
            error: None,
            note: None,
            name,
            focus: cx.focus_handle(),
            _sub: sub,
        };
        this.run(None, cx);
        this
    });
    modals.update(cx, |m, cx| m.show(view, cx));
}

impl HostSharesDialog {
    /// Does `act` (`None`: only reads the list).
    fn run(&mut self, act: Option<Act>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.error = None;
        self.note = None;
        let host = self.host.0;
        let shared = matches!(act, Some(Act::Share(_)));
        // The server shares what it has: a host added just now goes first.
        if shared {
            sync_now(&self.data.clone(), self.account, cx);
        }
        let rx = account_call(&self.data, self.account, cx, move |c, s| async move {
            match act {
                None => host_shares::load(&c, &s, host).await,
                Some(a) => host_shares::act(&c, &s, host, a).await,
            }
        });
        let Some(rx) = rx else {
            self.error = Some(SyncError::SignedOut.user_message());
            return cx.notify();
        };
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(list) => {
                        this.list = Some(list);
                        if shared {
                            this.name.update(cx, |f, cx| f.set_text("", cx));
                            this.note = Some(members::INVITED.into());
                        }
                    }
                    Err(e) => this.error = Some(e.user_message()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn share(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if !name.is_empty() && self.why_not.is_none() {
            self.run(Some(Act::Share(name)), cx);
        }
    }

    fn people(&self, list: &HostShareList, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut out = div().flex().flex_col().gap(px(6.0));
        if list.shares.is_empty() {
            return out.child(caption(host_shares::NOBODY, theme));
        }
        for (i, s) in list.shares.iter().enumerate() {
            let (id, accepted) = (s.id, s.accepted);
            let q = host_shares::end_question(&s.name, &self.host_name);
            let label = if accepted { "Stop" } else { "Withdraw" };
            out = out.child(
                line(
                    server_text(&s.name),
                    host_shares::state_text(s).into(),
                    theme,
                )
                .child(
                    button(("end-share", i), label, ButtonKind::Secondary, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if accepted {
                                this.ask_end(q.clone(), id, cx);
                            } else {
                                this.run(Some(Act::End(id)), cx);
                            }
                        }),
                    ),
                ),
            );
        }
        out
    }

    fn ask_end(&mut self, q: (String, String), id: uuid::Uuid, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                q.0,
                q.1,
                "Stop sharing",
                move |cx| {
                    let _ = this.update(cx, |this, cx| this.run(Some(Act::End(id)), cx));
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn form(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        if let Some(why) = &self.why_not {
            return div().child(caption(why.clone(), theme));
        }
        let send = button("share-host", "Share", ButtonKind::Primary, theme);
        let send = if self.busy {
            disabled(send)
        } else {
            send.on_click(cx.listener(|this, _, _, cx| this.share(cx)))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_end()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().child(field(
                        members::INVITE_NAME,
                        self.name.clone(),
                        theme,
                    )))
                    .child(send),
            )
            .child(caption(host_shares::NOTE, theme))
    }
}

impl Render for HostSharesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let list = match &self.list {
            Some(l) => self.people(l, &theme, cx),
            None if self.busy => div().child(caption("Loading\u{2026}", &theme)),
            None => div(),
        };
        let body = div()
            .id("host-shares-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(16.0))
            .px(px(22.0))
            .py(px(14.0))
            .child(list)
            .child(self.form(&theme, cx));
        let say = |el: gpui::AnyElement| div().px(px(22.0)).pb(px(12.0)).child(el);
        backdrop().child(
            modal_panel(480.0, &theme)
                .track_focus(&self.focus)
                .max_h(modal_room(window))
                .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.emit(Dismissed);
                    }
                }))
                .child(
                    div()
                        .px(px(22.0))
                        .pt(px(18.0))
                        .child(title(host_shares::TITLE))
                        .child(caption(self.host_name.clone(), &theme)),
                )
                .child(body)
                .children(self.note.clone().map(|n| say(n.into_any_element())))
                .children(
                    self.error
                        .clone()
                        .map(|e| say(error_text(e, &theme).into_any_element())),
                )
                .child(
                    modal_footer(&theme).child(div().flex_1()).child(
                        button("done", "Done", ButtonKind::Secondary, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    ),
                ),
        )
    }
}

/// Asks, then removes `host`, which someone else shared, from the person's
/// "Shared with me".
pub fn ask_leave_host(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    ws: WorkspaceId,
    host: HostId,
    cx: &mut App,
) {
    let d = data.read(cx);
    let found = d
        .snapshot(ws)
        .and_then(|s| s.hosts.iter().find(|h| h.id == host));
    let (Some(account), Some(h)) = (d.account_of(ws), found) else {
        return;
    };
    let q = host_shares::leave_question(&h.name);
    let data = data.clone();
    let view = cx.new(|cx| {
        ConfirmDialog::new(
            q.0,
            q.1,
            "Remove",
            move |cx| {
                let rx = account_call(&data, account, cx, move |c, s| async move {
                    host_shares::end(&c, &s, host.0).await
                })
                .ok_or_else(|| SyncError::SignedOut.user_message())?;
                let data = data.clone();
                cx.spawn(async move |cx| {
                    // What failed shows by the host still being there.
                    let _ = rx.recv().await;
                    cx.update(|cx| sync_now(&data, account, cx));
                })
                .detach();
                Ok(())
            },
            cx,
        )
    });
    modals.update(cx, |m, cx| m.show(view, cx));
}
