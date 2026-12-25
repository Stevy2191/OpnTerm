// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared workspaces (#131) on the phone: the Members screen of a server
//! workspace and the invitations waiting for an answer. What they say and
//! do is every app's ([`opnterm_sync::members`]).

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_proto::sharing::{LAST_PRIVATE, Role};
use opnterm_state::day_and_clock;
use opnterm_sync::members::{self, Act, MembersPage};
use opnterm_sync::{SyncError, server_text, shared};
use uuid::Uuid;

use crate::MobileError;
use crate::core::Core;
use crate::server::{account_id, server_err};

/// The Members screen, ready to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MembersInfo {
    /// What to say in place of the list: nobody else is in it.
    pub empty: Option<String>,
    pub members: Vec<MemberInfo>,
    /// Invitations waiting for an answer.
    pub invites: Vec<SentInviteInfo>,
    /// What happened, newest first, a line each.
    pub log: Vec<String>,
    /// Whether the person may invite, remove and change roles.
    pub can_manage: bool,
    pub can_leave: bool,
    /// Whether the person gets notices about its hosts and schedules;
    /// `None`: a User, who gets none.
    pub notices: Option<bool>,
    /// The switch's label and what it does.
    pub notices_label: String,
    pub notices_note: String,
    /// Delete it for everyone.
    pub can_delete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MemberInfo {
    pub id: String,
    pub name: String,
    /// "Owner", "Editor" or "User".
    pub role: String,
    /// "Since 25 December at 09:00".
    pub note: String,
    pub can_change_role: bool,
    pub can_remove: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SentInviteInfo {
    pub id: String,
    pub name: String,
    pub note: String,
}

/// A role to pick, and what it may do.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoleChoice {
    pub label: String,
    pub text: String,
}

/// What a button of the Members screen does. Roles go by their label.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MembersAct {
    Invite { name: String, role: String },
    Withdraw { invite_id: String },
    SetRole { member_id: String, role: String },
    Remove { member_id: String },
    Leave,
    Delete,
    Notices { on: bool },
}

/// A question to ask before a [`MembersAct`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MembersQuestion {
    pub title: String,
    pub body: String,
    pub yes: String,
}

/// What a [`MembersAct`] led to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MembersDone {
    /// `None`: the workspace is no longer the person's. Sync now, and close
    /// the screen.
    pub page: Option<MembersInfo>,
    /// Something to show with it.
    pub note: Option<String>,
}

/// An invitation to a shared workspace.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct InvitationInfo {
    pub id: String,
    /// The server account it came to.
    pub server_id: String,
    /// "ada invites you to “Lab” as Editor".
    pub title: String,
    pub text: String,
}

fn role(label: &str) -> Result<Role, MobileError> {
    Role::ALL
        .into_iter()
        .find(|r| r.label() == label)
        .ok_or(MobileError::NotFound)
}

pub(crate) fn uuid(id: &str) -> Result<Uuid, MobileError> {
    Uuid::parse_str(id).map_err(|_| MobileError::NotFound)
}

fn act_of(act: &MembersAct, me: AccountId) -> Result<Act, MobileError> {
    Ok(match act {
        MembersAct::Invite { name, role: r } => Act::Invite {
            name: name.trim().to_string(),
            role: role(r)?,
        },
        MembersAct::Withdraw { invite_id } => Act::Withdraw(uuid(invite_id)?),
        MembersAct::SetRole { member_id, role: r } => Act::SetRole(uuid(member_id)?, role(r)?),
        MembersAct::Remove { member_id } => Act::Remove(uuid(member_id)?),
        MembersAct::Leave => Act::Remove(me.0),
        MembersAct::Delete => Act::Delete,
        MembersAct::Notices { on } => Act::Notices(*on),
    })
}

fn info(p: &MembersPage, me: Uuid) -> MembersInfo {
    let manage = p.role.can_manage();
    MembersInfo {
        empty: (!p.shared).then(|| members::NOT_SHARED.to_string()),
        members: p
            .members
            .iter()
            .map(|m| {
                let name = server_text(&m.name);
                let mut note = format!("Since {}", day_and_clock(m.joined));
                if m.disabled {
                    note.push_str(" \u{b7} account disabled");
                }
                MemberInfo {
                    id: m.user.to_string(),
                    name: if m.user == me {
                        format!("{name} (you)")
                    } else {
                        name
                    },
                    role: m.role.label().into(),
                    note,
                    can_change_role: manage && p.may_go(m.user),
                    can_remove: manage && m.user != me,
                }
            })
            .collect(),
        invites: p
            .invites
            .iter()
            .map(|i| SentInviteInfo {
                id: i.id.to_string(),
                name: server_text(&i.name),
                note: format!("Invited as {} \u{b7} no answer yet", i.role.label()),
            })
            .collect(),
        log: p
            .log
            .iter()
            .map(|e| format!("{} \u{b7} {}", day_and_clock(e.at), members::log_line(e)))
            .collect(),
        can_manage: manage,
        can_leave: p.shared && p.may_go(me),
        notices: p.notices,
        notices_label: members::NOTICES.into(),
        notices_note: members::NOTICES_NOTE.into(),
        can_delete: p.shared && manage,
    }
}

/// The roles a member can have.
#[uniffi::export]
pub fn member_roles() -> Vec<RoleChoice> {
    Role::ALL
        .into_iter()
        .map(|r| RoleChoice {
            label: r.label().into(),
            text: members::role_text(r).into(),
        })
        .collect()
}

impl Core {
    /// The workspace and its server account.
    fn server_workspace(&self, id: &str) -> Result<(WorkspaceId, AccountId), MobileError> {
        let ws = WorkspaceId(uuid(id)?);
        let a = self.data().account_of(ws).ok_or(MobileError::NotFound)?;
        Ok((ws, a))
    }

    /// Runs `f` with the account's session, and keeps the refresh token
    /// that may have changed.
    pub(crate) fn members_call<R>(
        &self,
        a: AccountId,
        f: impl AsyncFnOnce(
            &crate::server::Client,
            &opnterm_sync::SharedSession,
        ) -> Result<R, SyncError>,
    ) -> Result<R, MobileError> {
        let _work = self.server_work();
        let live = {
            let s = self.servers();
            s.live.get(&a).map(|l| (l.client.clone(), l.shared.clone()))
        };
        let (client, session) = live.ok_or_else(|| server_err(SyncError::SignedOut))?;
        let r = self.runtime.block_on(f(&client, &session));
        self.settle(a, &session);
        r.map_err(server_err)
    }
}

#[uniffi::export]
impl Core {
    /// Reads the Members screen of a server workspace.
    pub fn members(&self, workspace_id: String) -> Result<MembersInfo, MobileError> {
        let (ws, a) = self.server_workspace(&workspace_id)?;
        let shared = self.data().shared_mark(ws).is_some();
        let page = self.members_call(a, async |c, s| members::load(c, s, ws.0, shared).await)?;
        Ok(info(&page, a.0))
    }

    /// What to ask before `act`; `None`: nothing, it can go ahead. An error
    /// says why it can't be done.
    pub fn members_question(
        &self,
        workspace_id: String,
        act: MembersAct,
        member_name: String,
    ) -> Result<Option<MembersQuestion>, MobileError> {
        let (ws, a) = self.server_workspace(&workspace_id)?;
        let data = self.data();
        let name = data
            .workspace(ws)
            .map(|w| w.name.clone())
            .unwrap_or_default();
        let ((title, body), yes) = match act {
            MembersAct::Invite { .. } if data.shared_mark(ws).is_none() => {
                if !data.has_other_private(a, ws) {
                    return Err(MobileError::Invalid(LAST_PRIVATE.into()));
                }
                let warning = members::see_everything(data.saved_logins(ws).len());
                ((format!("Share {name}?"), warning), "Share")
            }
            MembersAct::Remove { .. } => (members::remove_question(&member_name, &name), "Remove"),
            MembersAct::Leave => (members::leave_question(&name), "Leave"),
            MembersAct::Delete => (members::delete_question(&name), "Delete"),
            _ => return Ok(None),
        };
        Ok(Some(MembersQuestion {
            title,
            body,
            yes: yes.into(),
        }))
    }

    /// Does `act`, then reads the screen again. Sync after it.
    pub fn members_act(
        &self,
        workspace_id: String,
        act: MembersAct,
        member_name: String,
    ) -> Result<MembersDone, MobileError> {
        let (ws, a) = self.server_workspace(&workspace_id)?;
        let todo = act_of(&act, a)?;
        // The server counts the workspaces it has: one made just now, to
        // stay private, goes first.
        let first = matches!(todo, Act::Invite { .. }) && self.data().shared_mark(ws).is_none();
        if first {
            self.sync_servers();
        }
        let page = self.members_call(a, async |c, s| members::act(c, s, ws.0, a.0, todo).await)?;
        let note = match act {
            MembersAct::Invite { .. } => Some(members::INVITED.to_string()),
            MembersAct::Remove { .. } => {
                let data = self.data();
                (data.workspace(ws).zip(data.snapshot(ws)))
                    .and_then(|(w, s)| members::change_passwords(&member_name, w, s))
            }
            _ => None,
        };
        Ok(MembersDone {
            page: page.map(|p| info(&p, a.0)),
            note,
        })
    }

    /// The invitations waiting for an answer, as of the last sync.
    pub fn invitations(&self) -> Vec<InvitationInfo> {
        let data = self.data();
        data.accounts()
            .iter()
            .flat_map(|r| data.invitations(r.id).iter().map(move |i| (r.id, i)))
            .map(|(a, i)| InvitationInfo {
                id: i.id.to_string(),
                server_id: a.0.to_string(),
                title: members::invitation_title(i),
                text: members::invitation_text(i).into(),
            })
            .collect()
    }

    /// Accepts or declines one. After a yes the next sync brings the
    /// workspace.
    pub fn answer_invitation(
        &self,
        server_id: String,
        id: String,
        accept: bool,
    ) -> Result<(), MobileError> {
        let (a, id) = (account_id(&server_id)?, uuid(&id)?);
        let vault = self
            .data()
            .account_vault(a)
            .map(|v| v.duplicate())
            .ok_or(MobileError::Locked)?;
        self.members_call(a, async |c, s| {
            if accept {
                shared::accept(c, s, &vault, id).await.map(|_| ())
            } else {
                shared::decline(c, s, id).await
            }
        })?;
        self.data().answered_invitation(a, id);
        Ok(())
    }

    /// What the last syncs have to tell: workspaces they removed here.
    pub fn take_told(&self) -> Vec<String> {
        self.data()
            .take_removed()
            .iter()
            .map(opnterm_state::shared::removed_text)
            .collect()
    }
}
