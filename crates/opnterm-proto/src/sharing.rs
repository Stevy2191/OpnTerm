// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared workspaces (#131, piece 2): a server workspace with members.
//!
//! Its items live in a store of their own, with their own revisions, that
//! every member pulls (`/v1/workspaces/{id}/items`). The server checks who
//! may do what on every request; the apps only hide what a role can't do.

use crate::hub::SealedWorkspaceKey;
use crate::{PullResponse, PushItem, RolledBack};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Invitations waiting for an answer, per workspace.
pub const MAX_INVITES: usize = 50;
/// Members of one workspace.
pub const MAX_MEMBERS: usize = 100;
/// An invitation nobody answered goes after this many days.
pub const INVITE_DAYS: i64 = 30;
/// Entries one read of a workspace's log returns, newest first.
pub const LOG_PAGE: usize = 200;

/// Said when an account would be left with only shared workspaces.
pub const LAST_PRIVATE: &str =
    "This is your only private workspace. Make a new workspace and share that one.";
/// Said when the last Owner would leave or become something else.
pub const LAST_OWNER: &str = "Name another Owner first, or delete the workspace.";
/// Said when a role does not allow a change.
pub const READ_ONLY: &str = "Your role in this workspace can\u{2019}t change it.";

/// What a member may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Connects and runs; changes nothing.
    User,
    /// Also adds and changes hosts, logins, snippets, tunnels and schedules.
    Editor,
    /// Also manages the members and can delete the workspace.
    Owner,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Owner, Role::Editor, Role::User];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Editor => "editor",
            Role::Owner => "owner",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.as_str() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Role::User => "User",
            Role::Editor => "Editor",
            Role::Owner => "Owner",
        }
    }

    pub fn can_edit(self) -> bool {
        self >= Role::Editor
    }

    pub fn can_manage(self) -> bool {
        self == Role::Owner
    }
}

/// A shared workspace the caller is a member of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharedRow {
    pub id: Uuid,
    pub role: Role,
    /// The fingerprint of the workspace's key.
    pub key_fp: String,
    /// `false`: the server lost its copy of the key; an app of an Owner or
    /// Editor hands the same key over again.
    pub server_can_open: bool,
    /// Its revision counter: more than the device has means something new.
    pub revision: u64,
    pub members: u32,
}

/// An invitation to the caller.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Invitation {
    pub id: Uuid,
    pub workspace: Uuid,
    /// The workspace's name, when the server can read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub role: Role,
    /// The user name of who sent it.
    pub from: String,
    /// Unix seconds.
    pub at: i64,
}

/// Why a workspace is no longer the caller's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoneWhy {
    /// An Owner removed the caller.
    Removed,
    /// The caller left, on this or another device.
    Left,
    /// An Owner deleted the workspace.
    Deleted,
}

/// A device deletes its copy of a workspace only when it is named here,
/// never because it is missing from a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gone {
    pub workspace: Uuid,
    pub why: GoneWhy,
}

/// `GET /v1/shared`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SharedList {
    pub workspaces: Vec<SharedRow>,
    pub invitations: Vec<Invitation>,
    pub gone: Vec<Gone>,
    /// The account's own revision and the server's last rollback, as in
    /// [`PullResponse`]: a device sees that the server went back before it
    /// believes the rest.
    pub server_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rolled_back: Option<RolledBack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub user: Uuid,
    /// The user name.
    pub name: String,
    pub role: Role,
    /// Unix seconds.
    pub joined: i64,
    /// An admin turned the account off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
}

/// An invitation as its workspace's Owners see it. One to a name nobody has
/// looks the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentInvite {
    pub id: Uuid,
    /// The user name or email as it was typed.
    pub name: String,
    pub role: Role,
    pub at: i64,
}

/// `GET /v1/workspaces/{id}/members`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemberList {
    /// The caller's role.
    pub role: Role,
    pub members: Vec<Member>,
    /// For Owners; empty for others.
    pub invites: Vec<SentInvite>,
    /// The caller turned the notices about its hosts and schedules off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
}

/// `PUT /v1/workspaces/{id}/notices`: whether the caller gets the notices
/// about the workspace's hosts and schedules. Only Owners and Editors do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticesRequest {
    pub on: bool,
}

/// `POST /v1/workspaces/{id}/invites`. The answer never says whether there
/// is such an account. The first one makes the workspace a shared one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InviteRequest {
    /// A user name or an email.
    pub name: String,
    pub role: Role,
}

/// `PUT /v1/workspaces/{id}/members/{user}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleRequest {
    pub role: Role,
}

/// `GET /v1/workspaces/{id}/key`, and the answer to
/// `POST /v1/invitations/{id}/accept`: the workspace's key sealed to the
/// caller's identity key ([`crate::approvals::Identity`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyResponse {
    pub workspace: SharedRow,
    pub sealed: SealedWorkspaceKey,
}

/// `GET /v1/workspaces/{id}/items`, as `GET /v1/sync/items`; the revisions
/// are the workspace's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharedPull {
    pub page: PullResponse,
    /// By item: who last changed it.
    pub changed_by: BTreeMap<Uuid, Uuid>,
}

/// `POST /v1/workspaces/{id}/items`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharedPush {
    /// The fingerprint of the key the items are sealed with.
    pub key_fp: String,
    pub items: Vec<PushItem>,
}

/// One line of a workspace's log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Unix seconds.
    pub at: i64,
    /// Who did it (the user name then).
    pub by: String,
    pub event: String,
    /// Who or what it was about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// `GET /v1/workspaces/{id}/log` (Owners).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceLog {
    pub entries: Vec<LogEntry>,
}

/// A shared workspace none of whose Owners can sign in any more. An admin
/// sees who is in it, never its name or contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Orphan {
    pub id: Uuid,
    pub members: Vec<Member>,
}

/// `GET /v1/admin/orphans`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrphanList {
    pub workspaces: Vec<Orphan>,
}

/// `POST /v1/admin/orphans/{id}`: makes a member the Owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameOwner {
    pub user: Uuid,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_ordered_and_read_back() {
        assert!(Role::Owner > Role::Editor && Role::Editor > Role::User);
        assert!(!Role::User.can_edit() && Role::Editor.can_edit());
        assert!(!Role::Editor.can_manage() && Role::Owner.can_manage());
        for r in Role::ALL {
            assert_eq!(Role::parse(r.as_str()), Some(r));
            assert_eq!(serde_json::to_value(r).unwrap(), r.as_str());
        }
        assert_eq!(Role::parse("admin"), None);
    }
}
