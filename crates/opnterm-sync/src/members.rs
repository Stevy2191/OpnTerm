// SPDX-License-Identifier: GPL-3.0-or-later
//! The Members page of a server workspace (#131), the same in every app:
//! what it shows, what its buttons do, and its texts.

use opnterm_core::model::Workspace;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::shared_store::saved_logins;
use opnterm_proto::ErrorCode;
use opnterm_proto::sharing::{Invitation, LogEntry, Member, MemberList, Role, SentInvite};
use uuid::Uuid;

use crate::account::SharedSession;
use crate::client::ServerClient;
use crate::shared;
use crate::transport::Transport;
use crate::{SyncError, server_text};

pub const TITLE: &str = "Members";
/// Shown in place of the list for a workspace that is not shared yet.
pub const NOT_SHARED: &str = "Only you have this workspace. Invite someone to share it.";
/// The label of the invite form's field, and what is in it while empty.
pub const INVITE_NAME: &str = "User name or email";
/// The switch for the person's own notices, and what it does.
pub const NOTICES: &str = "Notify me";
pub const NOTICES_NOTE: &str = "About its hosts that need attention and schedules that failed.";
/// The answer after an invitation, the same whether or not there is such an
/// account.
pub const INVITED: &str =
    "Invited. If they have an account on this server, they see it at their next sync.";

/// What the page shows.
#[derive(Clone, Debug, PartialEq)]
pub struct MembersPage {
    /// Whether the workspace is a shared one. If not, only the person is in
    /// it, and `members` is empty.
    pub shared: bool,
    pub role: Role,
    pub members: Vec<Member>,
    /// Invitations waiting for an answer (Owners).
    pub invites: Vec<SentInvite>,
    /// What happened, newest first (Owners).
    pub log: Vec<LogEntry>,
    /// Whether the person gets notices about its hosts and schedules;
    /// `None` for a User, who gets none.
    pub notices: Option<bool>,
}

impl MembersPage {
    fn private() -> MembersPage {
        MembersPage {
            shared: false,
            role: Role::Owner,
            members: Vec::new(),
            invites: Vec::new(),
            log: Vec::new(),
            notices: None,
        }
    }

    fn of(list: MemberList, log: Vec<LogEntry>) -> MembersPage {
        MembersPage {
            shared: true,
            role: list.role,
            notices: list.role.can_edit().then_some(!list.muted),
            members: list.members,
            invites: list.invites,
            log,
        }
    }

    /// Whether `user` may leave or get another role: not the only Owner.
    pub fn may_go(&self, user: Uuid) -> bool {
        self.members
            .iter()
            .any(|m| m.user != user && m.role == Role::Owner)
            || self
                .members
                .iter()
                .any(|m| m.user == user && m.role != Role::Owner)
    }
}

/// What a button of the page does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Invite {
        name: String,
        role: Role,
    },
    Withdraw(Uuid),
    SetRole(Uuid, Role),
    /// The person's own notices about its hosts and schedules, on or off.
    Notices(bool),
    /// Removes a member, or leaves (the person's own id).
    Remove(Uuid),
    /// Deletes the workspace for everyone.
    Delete,
}

/// Reads the page of workspace `ws`; `shared`: this device knows it as a
/// shared one.
pub async fn load<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
    shared: bool,
) -> Result<MembersPage, SyncError> {
    let list = match crate::shared::members(client, session, ws).await {
        Ok(l) => l,
        // The server knows no shared workspace by this id that the person
        // is in: it is their own.
        Err(e) if !shared && e.code() == Some(ErrorCode::NotFound) => {
            return Ok(MembersPage::private());
        }
        Err(e) => return Err(e),
    };
    let log = if list.role.can_manage() {
        crate::shared::log(client, session, ws).await?.entries
    } else {
        Vec::new()
    };
    Ok(MembersPage::of(list, log))
}

/// Does `act`, then reads the page again. `None`: the workspace is no longer
/// the person's (`me`); the next sync removes it here.
pub async fn act<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    ws: Uuid,
    me: Uuid,
    act: Act,
) -> Result<Option<MembersPage>, SyncError> {
    let gone = matches!(act, Act::Delete) || act == Act::Remove(me);
    match act {
        Act::Invite { name, role } => shared::invite(client, session, ws, &name, role).await?,
        Act::Withdraw(i) => shared::uninvite(client, session, ws, i).await?,
        Act::SetRole(user, role) => shared::set_role(client, session, ws, user, role).await?,
        Act::Notices(on) => shared::set_notices(client, session, ws, on).await?,
        Act::Remove(user) => shared::remove(client, session, ws, user).await?,
        Act::Delete => crate::hub_move::delete_workspace(client, session, ws).await?,
    }
    if gone {
        return Ok(None);
    }
    load(client, session, ws, true).await.map(Some)
}

// ----- texts -----

/// Said before a workspace with `logins` saved logins gets another member.
pub fn see_everything(logins: usize) -> String {
    let what = match logins {
        0 => return "Members can see everything in this workspace.".into(),
        1 => "its saved login".to_string(),
        n => format!("its {n} saved logins"),
    };
    format!("Members can see everything in this workspace, including {what}.")
}

/// What a role may do, in a line.
pub fn role_text(role: Role) -> &'static str {
    match role {
        Role::User => "Connects and runs; changes nothing.",
        Role::Editor => {
            "Also adds, changes and deletes hosts, logins, snippets, tunnels and schedules."
        }
        Role::Owner => "Also manages the members and can delete the workspace.",
    }
}

/// "ada invites you to “Lab” as Editor".
pub fn invitation_title(i: &Invitation) -> String {
    let from = server_text(&i.from);
    if i.one_host {
        return match i.name.as_deref().map(server_text) {
            Some(n) if !n.is_empty() => format!("{from} shares \u{201c}{n}\u{201d} with you"),
            _ => format!("{from} shares a host with you"),
        };
    }
    let what = match i.name.as_deref().map(server_text) {
        Some(n) if !n.is_empty() => format!("\u{201c}{n}\u{201d}"),
        _ => "a shared workspace".into(),
    };
    format!("{from} invites you to {what} as {}", i.role.label())
}

/// What an invitation is to, in a line.
pub fn invitation_text(i: &Invitation) -> &'static str {
    if i.one_host {
        "You open its terminals, files, containers and services through the server. You find it \
         in Shared with me."
    } else {
        role_text(i.role)
    }
}

/// The question before someone is removed, title and body.
pub fn remove_question(member: &str, workspace: &str) -> (String, String) {
    (
        format!("Remove {} from {workspace}?", server_text(member)),
        "They can no longer open it, and their sessions on its hosts end. They may still know \
         its logins: change those passwords afterwards."
            .into(),
    )
}

/// The question before the person leaves, title and body.
pub fn leave_question(workspace: &str) -> (String, String) {
    (
        format!("Leave {workspace}?"),
        "It is removed from all your devices. An Owner can invite you again.".into(),
    )
}

/// The question before a shared workspace is deleted, title and body.
pub fn delete_question(workspace: &str) -> (String, String) {
    (
        format!("Delete {workspace} for everyone?"),
        "It is removed from every member\u{2019}s devices, with all its folders, hosts, logins \
         and snippets. This can\u{2019}t be undone."
            .into(),
    )
}

/// After someone was removed: which passwords they know. `None`: nothing is
/// saved.
pub fn change_passwords(member: &str, w: &Workspace, s: &WorkspaceSnapshot) -> Option<String> {
    let logins = saved_logins(w, s);
    if logins.is_empty() {
        return None;
    }
    Some(format!(
        "{} could see these logins. Change their passwords and keys: {}.",
        server_text(member),
        logins.join(", ")
    ))
}

/// A line of the workspace's log, without its time.
pub fn log_line(e: &LogEntry) -> String {
    let by = server_text(&e.by);
    let what = e.detail.as_deref().map(server_text).unwrap_or_default();
    match e.event.as_str() {
        "shared" => format!("{by} shared the workspace"),
        "invited" => format!("{by} invited {what}"),
        "invitation withdrawn" => format!("{by} withdrew the invitation to {what}"),
        "joined" => format!("{by} joined as {what}"),
        "declined" => format!("{by} declined the invitation"),
        "role changed" => format!("{by} changed a role: {what}"),
        "shared one host" => format!("{by} shared a host with {what}"),
        "one host no longer shared" => format!("{by} ended sharing a host with {what}"),
        "left" => format!("{by} left"),
        "removed" => format!("{by} removed {what}"),
        // A newer server.
        other if what.is_empty() => format!("{by}: {}", server_text(other)),
        other => format!("{by}: {} ({what})", server_text(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(role: Role) -> Member {
        Member {
            user: Uuid::new_v4(),
            name: "ada".into(),
            role,
            joined: 0,
            disabled: false,
        }
    }

    #[test]
    fn the_only_owner_stays() {
        let (a, b, c) = (member(Role::Owner), member(Role::User), member(Role::Owner));
        let mut p = MembersPage::private();
        p.members = vec![a.clone(), b.clone()];
        assert!(!p.may_go(a.user));
        assert!(p.may_go(b.user));
        p.members.push(c);
        assert!(p.may_go(a.user));
    }

    #[test]
    fn texts() {
        assert!(see_everything(2).contains("its 2 saved logins"));
        assert!(!see_everything(0).contains("login"));
        let mut i = Invitation {
            id: Uuid::nil(),
            workspace: Uuid::nil(),
            name: Some("Lab".into()),
            role: Role::Editor,
            from: "ada".into(),
            at: 0,
            one_host: false,
        };
        assert_eq!(
            invitation_title(&i),
            "ada invites you to \u{201c}Lab\u{201d} as Editor"
        );
        i.name = None;
        assert_eq!(
            invitation_title(&i),
            "ada invites you to a shared workspace as Editor"
        );
        i.one_host = true;
        assert_eq!(invitation_title(&i), "ada shares a host with you");
        i.name = Some("web".into());
        assert_eq!(
            invitation_title(&i),
            "ada shares \u{201c}web\u{201d} with you"
        );
        let mut e = LogEntry {
            at: 0,
            by: "ada".into(),
            event: "removed".into(),
            detail: Some("bob".into()),
        };
        assert_eq!(log_line(&e), "ada removed bob");
        e.event = "something new".into();
        assert_eq!(log_line(&e), "ada: something new (bob)");
    }
}
