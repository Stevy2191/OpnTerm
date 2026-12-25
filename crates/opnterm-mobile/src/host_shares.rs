// SPDX-License-Identifier: GPL-3.0-or-later
//! "Share host…" (#131) on the phone: who else uses one host of a server
//! workspace, and the end of a host someone else shared. What they say and
//! do is every app's ([`opnterm_sync::host_shares`]).

use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_proto::sharing::HostShareList;
use opnterm_sync::host_shares::{self, Act};
use opnterm_sync::{members, server_text};

use crate::MobileError;
use crate::core::Core;
use crate::members::{MembersQuestion, uuid};

/// The Share host screen, ready to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostSharesInfo {
    pub shares: Vec<HostShareInfo>,
    /// What to say in place of the list: it is shared with nobody.
    pub empty: Option<String>,
    /// Why the host can't be shared, in place of the name field.
    pub why_not: Option<String>,
    /// What the other person can do.
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostShareInfo {
    pub id: String,
    pub name: String,
    /// "Can use it".
    pub note: String,
    /// "Stop" or "Withdraw".
    pub end: String,
    /// What to ask before it ends; `None`: nothing.
    pub question: Option<MembersQuestion>,
}

/// The name of the host menu's entry, for its Owners.
#[uniffi::export]
pub fn share_host_label() -> String {
    host_shares::MENU.into()
}

/// The name of the host menu's entry, for who it is shared with.
#[uniffi::export]
pub fn leave_host_label() -> String {
    host_shares::LEAVE_MENU.into()
}

/// What to say once an invitation went out.
#[uniffi::export]
pub fn host_shared_note() -> String {
    members::INVITED.into()
}

/// What to ask before a host someone else shared is removed.
#[uniffi::export]
pub fn leave_host_question(host_name: String) -> MembersQuestion {
    let (title, body) = host_shares::leave_question(&host_name);
    MembersQuestion {
        title,
        body,
        yes: "Remove".into(),
    }
}

fn info(l: &HostShareList, host: &str, why_not: Option<String>) -> HostSharesInfo {
    HostSharesInfo {
        shares: l
            .shares
            .iter()
            .map(|s| HostShareInfo {
                id: s.id.to_string(),
                name: server_text(&s.name),
                note: host_shares::state_text(s).into(),
                end: if s.accepted { "Stop" } else { "Withdraw" }.into(),
                question: s.accepted.then(|| {
                    let (title, body) = host_shares::end_question(&s.name, host);
                    MembersQuestion {
                        title,
                        body,
                        yes: "Stop sharing".into(),
                    }
                }),
            })
            .collect(),
        empty: l.shares.is_empty().then(|| host_shares::NOBODY.to_string()),
        why_not,
        note: host_shares::NOTE.into(),
    }
}

impl Core {
    fn host_place(&self, host: uuid::Uuid) -> Result<(WorkspaceId, AccountId), MobileError> {
        let data = self.data();
        let ws = Self::host_workspace(&data, host)?;
        Ok((ws, data.account_of(ws).ok_or(MobileError::NotFound)?))
    }

    /// Reads the list, after `act` if there is one.
    fn shares_of(&self, host_id: &str, act: Option<Act>) -> Result<HostSharesInfo, MobileError> {
        let host = uuid(host_id)?;
        let (ws, a) = self.host_place(host)?;
        let (name, why_not) = {
            let data = self.data();
            let (w, snap) =
                (data.workspace(ws).zip(data.snapshot(ws))).ok_or(MobileError::Locked)?;
            let h = snap
                .hosts
                .iter()
                .find(|h| h.id.0 == host)
                .ok_or(MobileError::NotFound)?;
            (h.name.clone(), host_shares::why_not(h, snap, w))
        };
        // The server shares what it has: a host added just now goes first.
        if matches!(act, Some(Act::Share(_))) && self.data().has_unsent(ws) {
            self.sync_servers();
        }
        let list = self.members_call(a, async |c, s| match act {
            None => host_shares::load(c, s, host).await,
            Some(act) => host_shares::act(c, s, host, act).await,
        })?;
        Ok(info(&list, &name, why_not))
    }
}

/// Blocking: call them off the main thread.
#[uniffi::export]
impl Core {
    /// Reads who a host is shared with.
    pub fn host_shares(&self, host_id: String) -> Result<HostSharesInfo, MobileError> {
        self.shares_of(&host_id, None)
    }

    /// Shares it with `name` (a user name or email).
    pub fn share_host(&self, host_id: String, name: String) -> Result<HostSharesInfo, MobileError> {
        self.shares_of(&host_id, Some(Act::Share(name)))
    }

    /// Ends one share, or takes its invitation back.
    pub fn end_host_share(
        &self,
        host_id: String,
        share_id: String,
    ) -> Result<HostSharesInfo, MobileError> {
        self.shares_of(&host_id, Some(Act::End(uuid(&share_id)?)))
    }

    /// Removes a host someone else shared from the person's own list. Sync
    /// after it.
    pub fn leave_host(&self, host_id: String) -> Result<(), MobileError> {
        let host = uuid(&host_id)?;
        let (_, a) = self.host_place(host)?;
        self.members_call(a, async |c, s| host_shares::end(c, s, host).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::sharing::HostShare;

    #[test]
    fn only_an_accepted_share_asks_before_it_ends() {
        let share = |name: &str, accepted| HostShare {
            id: uuid::Uuid::from_u128(1),
            name: name.into(),
            accepted,
            at: 0,
        };
        let shares = vec![share("bob", true), share("eve", false)];
        let i = info(&HostShareList { shares }, "web", None);
        assert_eq!(i.empty, None);
        assert_eq!(i.shares[0].end, "Stop");
        let q = i.shares[0].question.as_ref().unwrap();
        assert_eq!(q.title, "Stop sharing web with bob?");
        assert_eq!(i.shares[1].end, "Withdraw");
        assert_eq!(i.shares[1].question, None);
        let none = info(&HostShareList { shares: vec![] }, "web", None);
        assert_eq!(none.empty.as_deref(), Some(host_shares::NOBODY));
    }
}
