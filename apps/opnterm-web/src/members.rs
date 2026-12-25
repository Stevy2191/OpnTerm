// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared workspaces (#131): the Members dialog of a workspace, and the
//! question an invitation asks. What they say and do is the apps'
//! ([`opnterm_web_core::sync::members`]).

use crate::app::{Ctx, Screen};
use crate::modal::{Answer, Ask, Dialog, Parts, ask_then, modal};
use crate::server_page::{BUSY, net_when_free};
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::WorkspaceId;
use opnterm_web_core::core::shared_store::saved_logins;
use opnterm_web_core::proto::sharing::{Invitation, LAST_PRIVATE, Member, Role, SentInvite};
use opnterm_web_core::sync::members::{self, Act, MembersPage};
use opnterm_web_core::sync::{self, server_text};
use std::rc::Rc;

fn when(secs: i64) -> String {
    browser::local_time(secs * 1000)
}

/// What the dialog's buttons need.
#[derive(Clone, Copy)]
struct Dlg {
    ctx: Ctx,
    ws: WorkspaceId,
    page: RwSignal<Option<MembersPage>>,
    busy: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    note: RwSignal<Option<String>>,
    name: RwSignal<String>,
    role: RwSignal<Role>,
}

impl Dlg {
    fn workspace(self) -> String {
        self.ctx
            .with_workspace(self.ws, |w| w.name().to_string())
            .unwrap_or_default()
    }

    /// Reads the page, or does `act` and then reads it.
    fn run(self, act: Option<Act>) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.error.set(None);
        self.note.set(None);
        let ws = self.ws;
        let shared = self
            .ctx
            .current_view()
            .is_some_and(|v| v.shared_mark(ws).is_some());
        // Read now: a sync may take the workspace away before the answer.
        let after = act.as_ref().and_then(|a| self.after(a));
        leptos::task::spawn_local(async move {
            // The server counts the workspaces it has: one made just now,
            // to stay private, goes first.
            if !shared && matches!(act, Some(Act::Invite { .. })) {
                self.ctx.sync().await;
            }
            let Some(net) = net_when_free(self.ctx).await else {
                let _ = self.busy.try_set(false);
                let _ = self.error.try_set(Some(BUSY.into()));
                return;
            };
            let me = net.shared.user().id;
            let acted = act.is_some();
            let invited = matches!(act, Some(Act::Invite { .. }));
            let res = match act {
                None => members::load(&net.client, &net.shared, ws.0, shared)
                    .await
                    .map(Some),
                Some(a) => members::act(&net.client, &net.shared, ws.0, me, a).await,
            };
            // The dialog may be closed by now.
            let _ = self.busy.try_set(false);
            match res {
                Ok(Some(p)) => {
                    let _ = self.page.try_set(Some(p));
                    let _ = self.note.try_set(after);
                    if invited {
                        let _ = self.name.try_set(String::new());
                    }
                }
                Ok(None) => self.ctx.close(Dialog::Members(ws)),
                Err(e) => {
                    let _ = self.error.try_set(Some(e.user_message()));
                    return;
                }
            }
            // The first invitation changed how it syncs; leaving and
            // deleting remove it here.
            if acted {
                self.ctx.sync().await;
            }
        });
    }

    fn me(self) -> Option<uuid::Uuid> {
        self.ctx
            .account
            .with_value(|a| a.as_ref().map(|a| a.user().id))
    }

    /// What to say once `act` is done.
    fn after(self, act: &Act) -> Option<String> {
        match act {
            Act::Invite { .. } => Some(members::INVITED.into()),
            Act::Remove(user) => {
                let page = self.page.get_untracked()?;
                let member = page.members.iter().find(|m| m.user == *user)?;
                self.ctx
                    .with_workspace(self.ws, |w| {
                        members::change_passwords(&member.name, w.workspace_ref(), &w.snapshot())
                    })
                    .flatten()
            }
            _ => None,
        }
    }

    fn invite(self) {
        let name = self.name.get_untracked().trim().to_string();
        let Some(page) = self.page.get_untracked().filter(|p| p.role.can_manage()) else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let act = Act::Invite {
            name,
            role: self.role.get_untracked(),
        };
        if page.shared {
            return self.run(Some(act));
        }
        let Some(v) = self.ctx.current_view() else {
            return;
        };
        let private = |id| id != self.ws && v.shared_mark(id).is_none();
        if !v.workspaces.iter().any(|w| private(w.id())) {
            return self.error.set(Some(LAST_PRIVATE.into()));
        }
        let logins = v
            .workspace(self.ws)
            .map_or(0, |w| saved_logins(w.workspace_ref(), &w.snapshot()).len());
        let q = Ask::new(
            &format!("Share {}?", self.workspace()),
            &members::see_everything(logins),
            "Share",
            false,
        );
        ask_then(q, move || self.run(Some(act)));
    }

    fn ask(self, (title, body): (String, String), yes: &str, act: Act) {
        ask_then(Ask::new(&title, &body, yes, true), move || {
            self.run(Some(act))
        });
    }
}

/// A role to pick from.
fn role_select(
    label: String,
    role: Role,
    disabled: impl Fn() -> bool + Send + 'static,
    pick: impl Fn(Role) + 'static,
) -> impl IntoView {
    view! {
        <select
            aria-label=label
            disabled=disabled
            on:change=move |ev| {
                if let Some(r) = Role::parse(&event_target_value(&ev)) {
                    pick(r);
                }
            }
        >
            {Role::ALL
                .into_iter()
                .map(|r| view! {
                    <option value=r.as_str() selected=r == role>{r.label()}</option>
                })
                .collect_view()}
        </select>
    }
}

fn member_row(d: Dlg, page: &MembersPage, m: &Member, me: Option<uuid::Uuid>) -> impl IntoView {
    let (user, role) = (m.user, m.role);
    let mine = me == Some(user);
    let name = server_text(&m.name);
    let manage = page.role.can_manage();
    let fixed = !manage || !page.may_go(user);
    let q = members::remove_question(&name, &d.workspace());
    view! {
        <li class="member">
            <div>
                <strong>{name.clone()}</strong>
                {mine.then(|| view! { <span class="muted small">" (you)"</span> })}
                <div class="caption">
                    {format!("Since {}", when(m.joined))}
                    {m.disabled.then_some(" \u{b7} account disabled")}
                </div>
            </div>
            <div class="actions">
                {if manage {
                    role_select(
                        format!("Role of {name}"),
                        role,
                        move || fixed || d.busy.get(),
                        move |r| d.run(Some(Act::SetRole(user, r))),
                    )
                    .into_any()
                } else {
                    view! { <span>{role.label()}</span> }.into_any()
                }}
                {(manage && !mine).then(|| view! {
                    <button
                        type="button"
                        class="secondary"
                        disabled=move || d.busy.get()
                        on:click=move |_| d.ask(q.clone(), "Remove", Act::Remove(user))
                    >
                        "Remove"
                    </button>
                })}
            </div>
        </li>
    }
}

fn invite_row(d: Dlg, i: &SentInvite) -> impl IntoView {
    let id = i.id;
    view! {
        <li class="member invited">
            <div>
                <strong>{server_text(&i.name)}</strong>
                <div class="caption">
                    {format!("Invited as {} \u{b7} no answer yet", i.role.label())}
                </div>
            </div>
            <button
                type="button"
                class="secondary"
                disabled=move || d.busy.get()
                on:click=move |_| d.run(Some(Act::Withdraw(id)))
            >
                "Withdraw"
            </button>
        </li>
    }
}

/// Members… of workspace `ws`.
#[component]
pub(crate) fn MembersDialog(ws: WorkspaceId) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let d = Dlg {
        ctx,
        ws,
        page: RwSignal::new(None),
        busy: RwSignal::new(false),
        error: RwSignal::new(None),
        note: RwSignal::new(None),
        name: RwSignal::new(String::new()),
        role: RwSignal::new(Role::User),
    };
    d.run(None);
    let me = d.me();
    let people = move || {
        let p = d.page.get()?;
        if !p.shared {
            return Some(view! { <p class="muted">{members::NOT_SHARED}</p> }.into_any());
        }
        Some(
            view! {
                <ul class="notices members">
                    {p.members.iter().map(|m| member_row(d, &p, m, me)).collect_view()}
                    {p.invites.iter().map(|i| invite_row(d, i)).collect_view()}
                </ul>
            }
            .into_any(),
        )
    };
    let manage = Memo::new(move |_| {
        d.page
            .with(|p| p.as_ref().is_some_and(|p| p.role.can_manage()))
    });
    let log = move || {
        let entries = d.page.get()?.log;
        (!entries.is_empty()).then(|| {
            view! {
                <details class="workspace-log">
                    <summary>"Activity"</summary>
                    <ul>
                        {entries
                            .iter()
                            .map(|e| view! {
                                <li class="caption">
                                    {format!("{} \u{b7} {}", when(e.at), members::log_line(e))}
                                </li>
                            })
                            .collect_view()}
                    </ul>
                </details>
            }
        })
    };
    let body = view! {
        <Show when=move || d.page.with(Option::is_none) && d.busy.get()>
            <p class="muted">"Loading\u{2026}"</p>
        </Show>
        {people}
        {move || d.page.get().and_then(|p| p.notices).map(|on| view! {
            <div class="field-group">
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=on
                        disabled=move || d.busy.get()
                        on:change=move |e| d.run(Some(Act::Notices(event_target_checked(&e))))
                    />
                    {members::NOTICES}
                </label>
                <p class="caption">{members::NOTICES_NOTE}</p>
            </div>
        })}
        <Show when=move || manage.get()>
            <div class="field-group invite-member">
                <span class="caption-head">"Invite"</span>
                <div class="actions">
                    <input
                        type="text"
                        autocomplete="off"
                        autocapitalize="none"
                        aria-label=members::INVITE_NAME
                        placeholder=members::INVITE_NAME
                        prop:value=move || d.name.get()
                        on:input=move |ev| d.name.set(event_target_value(&ev))
                    />
                    {role_select(
                        "Role".into(),
                        Role::User,
                        move || d.busy.get(),
                        move |r| d.role.set(r),
                    )}
                    <button type="submit" class="primary" disabled=move || d.busy.get()>
                        "Invite"
                    </button>
                </div>
                <p class="caption">{move || members::role_text(d.role.get())}</p>
            </div>
        </Show>
        <Show when=move || d.note.get().is_some()>
            <p class="members-note" role="status">{move || d.note.get()}</p>
        </Show>
        {log}
    };
    let left = view! {
        {move || {
            let p = d.page.get().filter(|p| p.shared)?;
            let leave = me.filter(|me| p.may_go(*me));
            Some(view! {
                {leave.map(|me| view! {
                    <button
                        type="button"
                        class="secondary"
                        id="leave-workspace"
                        on:click=move |_| {
                            d.ask(members::leave_question(&d.workspace()), "Leave", Act::Remove(me))
                        }
                    >
                        "Leave\u{2026}"
                    </button>
                })}
                {p.role.can_manage().then(|| view! {
                    <button
                        type="button"
                        class="secondary danger"
                        id="delete-shared"
                        on:click=move |_| {
                            d.ask(members::delete_question(&d.workspace()), "Delete", Act::Delete)
                        }
                    >
                        "Delete workspace\u{2026}"
                    </button>
                })}
            })
        }}
    };
    modal(Parts {
        title: Signal::derive(|| members::TITLE.to_string()),
        subtitle: Some(Signal::derive(move || d.workspace())),
        tabs: None,
        actions: None,
        width: 560,
        class: "members-dialog",
        body: body.into_any(),
        error: Some(d.error),
        left: Some(left.into_any()),
        save: None,
        on_save: Rc::new(move || d.invite()),
        on_close: Rc::new(move || ctx.close(Dialog::Members(ws))),
        fixed: false,
    })
}

// ----- invitations -----

impl Ctx {
    /// After a sync: says which shared workspaces are gone, and asks about
    /// the first invitation not put off.
    pub(crate) fn after_shared(self, told: Vec<String>, invitations: Vec<Invitation>) {
        if !told.is_empty() {
            self.error.set(Some(told.join(" ")));
        }
        let ask = self
            .later
            .with_value(|l| invitations.iter().find(|i| !l.contains(&i.id)).cloned());
        self.invitations.set(invitations);
        if let Some(i) = ask {
            self.answer_invitation(i);
        }
    }

    /// Asks "ada invites you to “Lab” as Editor", and does what is answered.
    pub(crate) fn answer_invitation(self, i: Invitation) {
        if self.asking_invitation.get_value() {
            return;
        }
        self.asking_invitation.set_value(true);
        leptos::task::spawn_local(async move {
            // Another question is answered first, not pushed aside.
            while crate::modal::asking() {
                browser::sleep_ms(300).await;
            }
            let q = Ask::new(
                &members::invitation_title(&i),
                members::invitation_text(&i),
                "Accept",
                false,
            )
            .other("Decline")
            .no("Later")
            .careful();
            let answer = if self.screen.get_untracked() == Screen::Vault {
                crate::modal::ask_three(q).await
            } else {
                Answer::No
            };
            self.asking_invitation.set_value(false);
            // Locking closes the question: the next unlock asks again.
            if self.screen.get_untracked() != Screen::Vault {
                return;
            }
            if answer == Answer::No {
                self.later.update_value(|l| {
                    l.insert(i.id);
                });
                return;
            }
            let Some(mut a) = self.take_when_free().await else {
                return self.error.set(Some(BUSY.into()));
            };
            let res = match (answer, a.vault_handle()) {
                (Answer::Yes, Some(vault)) => {
                    sync::shared::accept(a.client(), &a.shared(), &vault, i.id)
                        .await
                        .map(|_| ())
                }
                (Answer::Yes, None) => {
                    self.put_back(a);
                    return;
                }
                _ => sync::shared::decline(a.client(), &a.shared(), i.id).await,
            };
            if res.is_ok() {
                a.answered_invitation(i.id);
                self.invitations.update(|l| l.retain(|x| x.id != i.id));
            }
            self.put_back(a);
            match res {
                Ok(()) => self.sync().await,
                Err(e) => self.error.set(Some(e.user_message())),
            }
        });
    }
}

/// The invitations waiting for an answer, over the page.
#[component]
pub(crate) fn Invitations() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    move || {
        ctx.invitations
            .get()
            .into_iter()
            .map(|i| {
                view! {
                    <p class="banner invitation" role="status">
                        {members::invitation_title(&i)}
                        <button
                            type="button"
                            class="secondary"
                            on:click=move |_| ctx.answer_invitation(i.clone())
                        >
                            "Answer\u{2026}"
                        </button>
                    </p>
                }
            })
            .collect_view()
    }
}
