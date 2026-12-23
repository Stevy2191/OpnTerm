// SPDX-License-Identifier: GPL-3.0-or-later
//! What the person said about a server that was put back to older data
//! ([`crate::SyncError::ServerWentBack`]). Pure: the app asks, and runs a
//! [`crate::Round::following`] once the person agreed. Until then the
//! account does not sync, and nothing on this device changes.

use std::collections::HashMap;

use opnterm_core::ids::AccountId;

pub const TITLE: &str = "The server was put back";
pub const YES: &str = "Use the server\u{2019}s data";
pub const NO: &str = "Not now";

/// The question. `when`: when the server went back, in local time, if it
/// told; `copy`: a copy of this device's data is kept first.
pub fn question(server: &str, when: Option<&str>, copy: bool) -> String {
    let when = when.map(|w| format!(" on {w}")).unwrap_or_default();
    let copy = if copy {
        " A copy of this device\u{2019}s data is kept first."
    } else {
        ""
    };
    format!(
        "{server} was put back to how it was before an update{when}. This device has newer \
         data.\n\nUse the server\u{2019}s data here too? Hosts, passwords and other items added or \
         changed since then are undone on this device. Local workspaces stay as they \
         are.{copy}\n\nIf nobody you know did this, choose Not now and ask your server\u{2019}s admin."
    )
}

#[derive(Debug, Default)]
struct Entry {
    question: bool,
    at: Option<i64>,
    agreed: bool,
    declined: bool,
}

/// The accounts whose server went back; locking one forgets its answer.
#[derive(Debug, Default)]
pub struct WentBack {
    accounts: HashMap<AccountId, Entry>,
}

impl WentBack {
    /// A round found that the account's server went back.
    pub fn noticed(&mut self, a: AccountId, at: Option<i64>) {
        let e = self.accounts.entry(a).or_default();
        if e.at != at {
            // Another time: asked again after "Not now" as well.
            *e = Entry::default();
        }
        e.at = at;
        e.question = !e.declined;
    }

    /// A round went well, or the account was locked.
    pub fn clear(&mut self, a: AccountId) {
        self.accounts.remove(&a);
    }

    /// The accounts to ask about, and when their server went back.
    pub fn questions(&self) -> impl Iterator<Item = (AccountId, Option<i64>)> {
        self.accounts
            .iter()
            .filter(|(_, e)| e.question)
            .map(|(a, e)| (*a, e.at))
    }

    pub fn asks(&self, a: AccountId) -> bool {
        self.accounts.get(&a).is_some_and(|e| e.question)
    }

    /// The answer; after a yes the caller also asks for a round.
    pub fn answer(&mut self, a: AccountId, yes: bool) {
        if let Some(e) = self.accounts.get_mut(&a)
            && std::mem::take(&mut e.question)
        {
            e.agreed = yes;
            e.declined = !yes;
        }
    }

    /// Whether "Not now" can be taken back.
    pub fn declined(&self, a: AccountId) -> bool {
        self.accounts.get(&a).is_some_and(|e| e.declined)
    }

    pub fn ask_again(&mut self, a: AccountId) {
        if let Some(e) = self.accounts.get_mut(&a) {
            e.question = std::mem::take(&mut e.declined);
        }
    }

    /// Whether the round that starts now takes the server's data; one yes
    /// is one try.
    pub fn take_agreed(&mut self, a: AccountId) -> bool {
        self.accounts
            .get_mut(&a)
            .is_some_and(|e| std::mem::take(&mut e.agreed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asked_once_and_one_yes_is_one_try() {
        let a = AccountId(uuid::Uuid::nil());
        let mut w = WentBack::default();
        w.noticed(a, Some(5));
        w.noticed(a, Some(5));
        assert_eq!(w.questions().collect::<Vec<_>>(), [(a, Some(5))]);
        assert!(!w.take_agreed(a));
        w.answer(a, true);
        assert_eq!(w.questions().count(), 0);
        assert!(w.take_agreed(a));
        assert!(!w.take_agreed(a));
        // That try failed: asked again.
        w.noticed(a, Some(5));
        assert!(w.asks(a));
    }

    #[test]
    fn not_now_is_quiet_until_asked_for_or_it_happens_again() {
        let a = AccountId(uuid::Uuid::nil());
        let mut w = WentBack::default();
        w.noticed(a, None);
        w.answer(a, false);
        w.noticed(a, None);
        assert!(!w.asks(a) && w.declined(a) && !w.take_agreed(a));
        w.ask_again(a);
        assert!(w.asks(a) && !w.declined(a));
        w.answer(a, false);
        w.noticed(a, Some(9));
        assert!(w.asks(a));
        w.clear(a);
        assert!(!w.asks(a) && !w.declined(a));
    }
}
