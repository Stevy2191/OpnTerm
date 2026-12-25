// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared workspaces (#131): the Members dialog of a server workspace, and
//! the question an invitation asks. What they say and do is in
//! [`opnterm_sync::members`].

use std::collections::HashSet;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Global, IntoElement,
    KeyDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::*, px,
};
use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_proto::sharing::{Invitation, LAST_PRIVATE, Role};
use opnterm_state::{AppData, day_and_clock};
use opnterm_sync::members::{self, Act, MembersPage};
use opnterm_sync::{SyncError, server_text, shared};
use uuid::Uuid;

use crate::dialogs::{ConfirmDialog, Dismissed};
use crate::modal::ModalLayer;
use crate::server_dialogs::title;
use crate::server_sessions::account_call;
use crate::sync_runner::sync_now;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, disabled, dropdown, error_text,
    field, modal_footer, modal_panel, modal_room,
};

/// Which role list of the dialog is open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RoleOf {
    Invite,
    Member(Uuid),
}

pub struct MembersDialog {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    ws: WorkspaceId,
    account: AccountId,
    workspace: String,
    page: Option<MembersPage>,
    busy: bool,
    error: Option<String>,
    /// What the last action led to.
    note: Option<String>,
    name: Entity<TextField>,
    role: Role,
    open: Option<RoleOf>,
    show_log: bool,
    focus: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<Dismissed> for MembersDialog {}

impl Focusable for MembersDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Shows the Members dialog of `ws`; nothing for a Local workspace.
pub fn show_members(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    ws: WorkspaceId,
    cx: &mut App,
) {
    let Some(account) = data.read(cx).account_of(ws) else {
        return;
    };
    let (d, m) = (data.clone(), modals.clone());
    let view = cx.new(|cx| MembersDialog::new(d, m, ws, account, cx));
    modals.update(cx, |m, cx| m.show(view, cx));
}

impl MembersDialog {
    fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        ws: WorkspaceId,
        account: AccountId,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace = data
            .read(cx)
            .workspace(ws)
            .map(|w| w.name.clone())
            .unwrap_or_default();
        let name = cx.new(|cx| TextField::new("", cx).placeholder(members::INVITE_NAME));
        let sub = cx.subscribe(&name, |this: &mut Self, _, ev, cx| match ev {
            TextFieldEvent::Submit => this.invite(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {}
        });
        let mut this = MembersDialog {
            data,
            modals,
            ws,
            account,
            workspace,
            page: None,
            busy: false,
            error: None,
            note: None,
            name,
            role: Role::User,
            open: None,
            show_log: false,
            focus: cx.focus_handle(),
            _sub: sub,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ws = self.ws.0;
        let shared = self.data.read(cx).shared_mark(self.ws).is_some();
        let rx = account_call(&self.data, self.account, cx, move |c, s| async move {
            members::load(&c, &s, ws, shared).await.map(Some)
        });
        self.wait(rx, |_, _| {}, cx);
    }

    fn act(&mut self, act: Act, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (ws, me, sent) = (self.ws.0, self.account.0, act.clone());
        // Read now: a sync may take the workspace away before the answer.
        let after = self.after(&act, cx);
        let rx = account_call(&self.data, self.account, cx, move |c, s| async move {
            members::act(&c, &s, ws, me, act).await
        });
        self.wait(
            rx,
            move |this, cx| {
                this.note = after;
                if matches!(sent, Act::Invite { .. }) {
                    this.name.update(cx, |f, cx| f.set_text("", cx));
                }
                // The first invitation changed how it syncs; leaving and
                // deleting remove it here.
                sync_now(&this.data.clone(), this.account, cx);
            },
            cx,
        );
    }

    /// What to say once `act` is done.
    fn after(&self, act: &Act, cx: &App) -> Option<String> {
        match act {
            Act::Invite { .. } => Some(members::INVITED.into()),
            Act::Remove(user) if *user != self.account.0 => {
                let member = self
                    .page
                    .as_ref()?
                    .members
                    .iter()
                    .find(|m| m.user == *user)?;
                let d = self.data.read(cx);
                members::change_passwords(&member.name, d.workspace(self.ws)?, d.snapshot(self.ws)?)
            }
            _ => None,
        }
    }

    fn wait(
        &mut self,
        rx: Option<async_channel::Receiver<Result<Option<MembersPage>, SyncError>>>,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.note = None;
        let Some(rx) = rx else {
            self.error = Some(SyncError::SignedOut.user_message());
            cx.notify();
            return;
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
                    Ok(page) => {
                        done(this, cx);
                        match page {
                            Some(p) => this.page = Some(p),
                            None => cx.emit(Dismissed),
                        }
                    }
                    Err(e) => this.error = Some(e.user_message()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn invite(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        let Some(page) = self.page.as_ref().filter(|p| p.role.can_manage()) else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let act = Act::Invite {
            name: name.clone(),
            role: self.role,
        };
        if page.shared {
            return self.act(act, cx);
        }
        let d = self.data.read(cx);
        if !d.has_other_private(self.account, self.ws) {
            self.error = Some(LAST_PRIVATE.into());
            return cx.notify();
        }
        let warning = members::see_everything(d.saved_logins(self.ws).len());
        let q = (format!("Share {}?", self.workspace), warning);
        self.ask(q, "Share", act, cx);
    }

    /// Does `act` after a question (title and body).
    fn ask(&mut self, q: (String, String), yes: &str, act: Act, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let safe = matches!(act, Act::Invite { .. });
        let yes = yes.to_string();
        let view = cx.new(|cx| {
            let ask = ConfirmDialog::new(
                q.0,
                q.1,
                yes,
                move |cx| {
                    let act = act.clone();
                    let _ = this.update(cx, |this, cx| this.act(act, cx));
                    Ok(())
                },
                cx,
            );
            if safe { ask.safe() } else { ask }
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn role_list(
        &self,
        of: RoleOf,
        role: Role,
        enabled: bool,
        pick: impl Fn(&mut Self, Role, &mut Context<Self>) + Clone + 'static,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let id = match of {
            RoleOf::Invite => "invite-role".to_string(),
            RoleOf::Member(u) => format!("role-{u}"),
        };
        let items = Role::ALL
            .into_iter()
            .map(|r| {
                let pick = pick.clone();
                DropdownItem::new(
                    r.label(),
                    r == role,
                    cx.listener(move |this, _, _, cx| {
                        this.open = None;
                        if r != role {
                            pick(this, r, cx);
                        }
                        cx.notify();
                    }),
                )
            })
            .collect();
        let this = cx.entity().downgrade();
        div()
            .w(px(110.0))
            .flex_shrink_0()
            .child(dropdown(
                id,
                role.label(),
                self.open == Some(of),
                enabled,
                items,
                cx.listener(move |this, _, _, cx| {
                    this.open = (this.open != Some(of)).then_some(of);
                    cx.notify();
                }),
                move |_, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.open = None;
                        cx.notify();
                    });
                },
                theme,
            ))
            .into_any_element()
    }

    fn people(&self, page: &MembersPage, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let me = self.account.0;
        let manage = page.role.can_manage();
        let mut out = div().flex().flex_col().gap(px(6.0));
        if !page.shared {
            return out.child(caption(members::NOT_SHARED, theme));
        }
        for (i, m) in page.members.iter().enumerate() {
            let (user, role) = (m.user, m.role);
            let name = server_text(&m.name);
            let mut sub = format!("Since {}", day_and_clock(m.joined));
            if m.disabled {
                sub.push_str(" \u{b7} account disabled");
            }
            let shown = if user == me {
                format!("{name} (you)")
            } else {
                name.clone()
            };
            let may_go = page.may_go(user);
            let workspace = self.workspace.clone();
            out = out.child(
                line(shown, sub, theme)
                    .child(self.role_list(
                        RoleOf::Member(user),
                        role,
                        manage && may_go && !self.busy,
                        move |this, r, cx| this.act(Act::SetRole(user, r), cx),
                        theme,
                        cx,
                    ))
                    .when(manage && user != me, |d| {
                        d.child(
                            button(("remove-member", i), "Remove", ButtonKind::Secondary, theme)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let q = members::remove_question(&name, &workspace);
                                    this.ask(q, "Remove", Act::Remove(user), cx);
                                })),
                        )
                    }),
            );
        }
        for (i, v) in page.invites.iter().enumerate() {
            let id = v.id;
            let sub = format!("Invited as {} \u{b7} no answer yet", v.role.label());
            out =
                out.child(line(server_text(&v.name), sub, theme).child(
                    button(("withdraw", i), "Withdraw", ButtonKind::Secondary, theme).on_click(
                        cx.listener(move |this, _, _, cx| this.act(Act::Withdraw(id), cx)),
                    ),
                ));
        }
        out
    }

    fn invite_form(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let send = button("invite", "Invite", ButtonKind::Primary, theme);
        let send = if self.busy {
            disabled(send)
        } else {
            send.on_click(cx.listener(|this, _, _, cx| this.invite(cx)))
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
                    .child(self.role_list(
                        RoleOf::Invite,
                        self.role,
                        !self.busy,
                        |this, r, _| this.role = r,
                        theme,
                        cx,
                    ))
                    .child(send),
            )
            .child(caption(members::role_text(self.role), theme))
    }

    fn log(&self, page: &MembersPage, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let label = if self.show_log {
            "Hide activity"
        } else {
            "Show activity"
        };
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(div().flex().child(
                button("show-log", label, ButtonKind::Ghost, theme).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.show_log = !this.show_log;
                        cx.notify();
                    },
                )),
            ));
        if self.show_log {
            for e in &page.log {
                out = out.child(caption(
                    format!("{} \u{b7} {}", day_and_clock(e.at), members::log_line(e)),
                    theme,
                ));
            }
        }
        out
    }
}

/// A person: the name, a line under it, and controls after them.
pub(crate) fn line(name: String, sub: String, theme: &Theme) -> gpui::Div {
    div().flex().flex_row().items_center().gap(px(8.0)).child(
        div()
            .flex_1()
            .min_w_0()
            .child(div().truncate().child(name))
            .child(caption(sub, theme)),
    )
}

impl Render for MembersDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut body = div()
            .id("members-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(16.0))
            .px(px(22.0))
            .py(px(14.0));
        let mut footer = modal_footer(&theme);
        match self.page.clone() {
            Some(p) => {
                body = body.child(self.people(&p, &theme, cx));
                if let Some(on) = p.notices {
                    let set = checkbox("ws-notices", on, !self.busy, members::NOTICES, &theme)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.busy {
                                this.act(Act::Notices(!on), cx);
                            }
                        }));
                    let note = caption(members::NOTICES_NOTE, &theme);
                    body = body.child(div().flex().flex_col().child(set).child(note));
                }
                if p.role.can_manage() {
                    body = body.child(self.invite_form(&theme, cx));
                }
                if !p.log.is_empty() {
                    body = body.child(self.log(&p, &theme, cx));
                }
                let me = self.account.0;
                if p.shared && p.may_go(me) {
                    footer = footer.child(
                        button("leave", "Leave\u{2026}", ButtonKind::Secondary, &theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                let q = members::leave_question(&this.workspace);
                                this.ask(q, "Leave", Act::Remove(me), cx);
                            }),
                        ),
                    );
                }
                if p.shared && p.role.can_manage() {
                    footer = footer.child(
                        button(
                            "delete-shared",
                            "Delete workspace\u{2026}",
                            ButtonKind::Danger,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let q = members::delete_question(&this.workspace);
                            this.ask(q, "Delete", Act::Delete, cx);
                        })),
                    );
                }
            }
            None if self.busy => body = body.child(caption("Loading\u{2026}", &theme)),
            None => {}
        }
        backdrop().child(
            modal_panel(560.0, &theme)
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
                        .child(title(members::TITLE))
                        .child(caption(self.workspace.clone(), &theme)),
                )
                .child(body)
                .children(
                    self.note
                        .clone()
                        .map(|n| div().px(px(22.0)).pb(px(12.0)).child(n)),
                )
                .children(
                    self.error
                        .clone()
                        .map(|e| div().px(px(22.0)).pb(px(12.0)).child(error_text(e, &theme))),
                )
                .child(
                    footer.child(div().flex_1()).child(
                        button("done", "Done", ButtonKind::Secondary, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    ),
                ),
        )
    }
}

// ----- invitations -----

/// Invitations the person said "Later" to; Settings > Workspaces has them.
#[derive(Default)]
struct Later(HashSet<Uuid>);

impl Global for Later {}

/// The next invitation to ask about ([`InvitationDialog`]).
pub fn next_invitation(data: &Entity<AppData>, cx: &App) -> Option<(AccountId, Invitation)> {
    let later = cx.try_global::<Later>();
    let d = data.read(cx);
    d.accounts()
        .iter()
        .flat_map(|r| d.invitations(r.id).iter().map(move |i| (r.id, i)))
        .find(|(_, i)| later.is_none_or(|l| !l.0.contains(&i.id)))
        .map(|(a, i)| (a, i.clone()))
}

/// Asks about an invitation again after "Later".
pub fn ask_invitation_again(id: Uuid, cx: &mut App) {
    cx.default_global::<Later>().0.remove(&id);
}

/// "ada invites you to “Lab” as Editor". Escape means "Later".
pub struct InvitationDialog {
    data: Entity<AppData>,
    account: AccountId,
    invitation: Invitation,
    place: String,
    busy: bool,
    error: Option<String>,
    focus: FocusHandle,
}

impl EventEmitter<Dismissed> for InvitationDialog {}

impl Focusable for InvitationDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl InvitationDialog {
    pub fn new(
        data: Entity<AppData>,
        account: AccountId,
        invitation: Invitation,
        cx: &mut Context<Self>,
    ) -> Self {
        let place = data
            .read(cx)
            .account(account)
            .map(|r| format!("{} \u{b7} {}", r.email, opnterm_state::server_host(&r.url)))
            .unwrap_or_default();
        Self {
            data,
            account,
            invitation,
            place,
            busy: false,
            error: None,
            focus: cx.focus_handle(),
        }
    }

    fn later(&mut self, cx: &mut Context<Self>) {
        cx.default_global::<Later>().0.insert(self.invitation.id);
        cx.emit(Dismissed);
    }

    fn answer(&mut self, yes: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let id = self.invitation.id;
        let vault = self
            .data
            .read(cx)
            .account_vault(self.account)
            .map(|v| v.duplicate());
        let rx = vault.and_then(|vault| {
            account_call(&self.data, self.account, cx, move |c, s| async move {
                if yes {
                    shared::accept(&c, &s, &vault, id).await.map(|_| ())
                } else {
                    shared::decline(&c, &s, id).await
                }
            })
        });
        let Some(rx) = rx else {
            self.error = Some(SyncError::SignedOut.user_message());
            return cx.notify();
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("interrupted".into())));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(()) => {
                        let a = this.account;
                        this.data.update(cx, |d, cx| {
                            d.answered_invitation(a, id);
                            cx.notify();
                        });
                        sync_now(&this.data.clone(), a, cx);
                        cx.emit(Dismissed);
                    }
                    Err(e) => this.error = Some(e.user_message()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for InvitationDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let answer =
            |id: &'static str, label: &'static str, kind, yes: bool, cx: &mut Context<Self>| {
                let b = button(id, label, kind, &theme);
                if self.busy {
                    disabled(b)
                } else {
                    b.on_click(cx.listener(move |this, _, _, cx| this.answer(yes, cx)))
                }
            };
        let decline = answer("invite-no", "Decline", ButtonKind::Secondary, false, cx);
        let accept = answer("invite-yes", "Accept", ButtonKind::Primary, true, cx);
        backdrop().child(
            modal_panel(460.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    // Enter does nothing: joining takes a click.
                    if e.keystroke.key == "escape" {
                        this.later(cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .p(px(20.0))
                        .child(title(members::invitation_title(&self.invitation)))
                        .child(members::invitation_text(&self.invitation))
                        .child(caption(self.place.clone(), &theme))
                        .children(self.error.clone().map(|e| error_text(e, &theme))),
                )
                .child(
                    modal_footer(&theme)
                        .child(
                            button("invite-later", "Later", ButtonKind::Ghost, &theme)
                                .on_click(cx.listener(|this, _, _, cx| this.later(cx))),
                        )
                        .child(div().flex_1())
                        .child(decline)
                        .child(accept),
                ),
        )
    }
}
