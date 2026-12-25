// SPDX-License-Identifier: GPL-3.0-or-later
//! "Share host…" (#131), the same in every app: who else may use one host
//! of a server workspace, what the buttons do, and the texts. The other
//! person finds it in their "Shared with me"
//! ([`opnterm_proto::sharing::GUEST_WORKSPACE`]).

use opnterm_core::hub_target::{TargetUse, target_for};
use opnterm_core::model::{Host, Workspace};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_proto::sharing::{HostShare, HostShareList, HostShareRequest};
use opnterm_proto::{Empty, paths};
use uuid::Uuid;

use crate::account::SharedSession;
use crate::client::ServerClient;
use crate::shared::{NONE, call};
use crate::transport::{Method, Transport};
use crate::{SyncError, server_text};

pub const TITLE: &str = "Share host";
/// The host's menu entries: for its Owners, and for who it is shared with.
pub const MENU: &str = "Share host\u{2026}";
pub const LEAVE_MENU: &str = "Remove from Shared with me\u{2026}";
pub const NOTE: &str = "They open its terminals, files, containers and services through the \
                        server. They can\u{2019}t change it, and never get its login, notes or \
                        jump hosts.";
/// Shown while it is shared with nobody.
pub const NOBODY: &str = "Not shared with anyone yet.";

/// What a button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// Shares the host with a user name or email.
    Share(String),
    /// Ends one share, or takes the invitation back.
    End(Uuid),
}

fn of(host: Uuid) -> String {
    format!("{}/{host}/shares", paths::HOSTS)
}

/// Who `host` is shared with (its Owners).
pub async fn load<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    host: Uuid,
) -> Result<HostShareList, SyncError> {
    call(client, session, Method::Get, &of(host), NONE).await
}

/// Does `act`, then reads the list again.
pub async fn act<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    host: Uuid,
    act: Act,
) -> Result<HostShareList, SyncError> {
    match act {
        Act::Share(name) => {
            let req = HostShareRequest {
                name: name.trim().to_string(),
            };
            let _: Empty = call(client, session, Method::Post, &of(host), Some(&req)).await?;
        }
        Act::End(share) => end(client, session, share).await?,
    }
    load(client, session, host).await
}

/// Ends one share: for its Owners by its id, for who it is shared with by
/// the host's id in "Shared with me", which is the same.
pub async fn end<T: Transport>(
    client: &ServerClient<T>,
    session: &SharedSession,
    share: Uuid,
) -> Result<(), SyncError> {
    let path = format!("{}/{share}", paths::HOST_SHARES);
    let _: Empty = call(client, session, Method::Delete, &path, NONE).await?;
    Ok(())
}

/// Why `host` can't be shared: the server can't connect to it by itself.
pub fn why_not(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> Option<String> {
    let why = target_for(host, snap, ws, TargetUse::Unattended).err()?;
    Some(format!(
        "Only a host the server can connect to by itself can be shared: {why}."
    ))
}

/// The line under a person's name.
pub fn state_text(s: &HostShare) -> &'static str {
    if s.accepted {
        "Can use it"
    } else {
        "Invited \u{b7} no answer yet"
    }
}

/// The question before a share someone accepted ends, title and body.
pub fn end_question(person: &str, host: &str) -> (String, String) {
    (
        format!("Stop sharing {host} with {}?", server_text(person)),
        "It goes from their Shared with me, and their sessions on it end.".into(),
    )
}

/// The question before the person removes a host shared with them.
pub fn leave_question(host: &str) -> (String, String) {
    (
        format!("Remove {host}?"),
        "It goes from your Shared with me on all your devices, and your sessions on it end. Who \
         shared it can share it again."
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::{HostId, WorkspaceId};
    use opnterm_core::model::{HostSettings, Protocol, WorkspaceKind};
    use opnterm_core::order::OrderKey;

    #[test]
    fn a_host_without_a_login_says_why_it_is_not_shared() {
        let ws = Workspace {
            id: WorkspaceId::new(),
            name: "Lab".into(),
            kind: WorkspaceKind::Server {
                url: "https://example.com".into(),
            },
            defaults: HostSettings::default(),
        };
        let mut host = Host {
            id: HostId::new(),
            workspace: ws.id,
            folder: None,
            name: "web".into(),
            protocol: Protocol::Ssh,
            address: "192.0.2.1".into(),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        };
        let snap = WorkspaceSnapshot::default();
        let why = why_not(&host, &snap, &ws).unwrap();
        assert!(why.contains("web has no saved login"), "{why}");
        host.protocol = Protocol::Telnet;
        assert_eq!(why_not(&host, &snap, &ws), None);
    }
}
