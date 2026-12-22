// SPDX-License-Identifier: GPL-3.0-or-later
//! When an account's server workspaces are handed to the server
//! ([`opnterm_sync::hub_move`], #131), and what the person said to the
//! question. Pure, like [`crate::SyncDriver`]: the app runs the move before
//! a sync round when [`HandOver::due`] says so.
//!
//! The question never holds up a sync round (or locking): the move stops,
//! the rounds go on, and the answer starts it again.

use std::collections::HashMap;

use opnterm_core::ids::AccountId;
use opnterm_proto::hub::NOT_MOVED;
use opnterm_sync::SyncError;
use opnterm_sync::hub_move::{MoveReport, NOT_FINISHED};

#[derive(Debug, Default)]
struct Entry {
    /// Run it before the next round.
    due: bool,
    /// The fingerprint to ask about.
    question: Option<String>,
    /// The fingerprint the person agreed to.
    agreed: Option<String>,
    declined: bool,
    note: Option<String>,
}

/// The unlocked accounts; locking one forgets its answers.
#[derive(Debug, Default)]
pub struct HandOver {
    accounts: HashMap<AccountId, Entry>,
}

impl HandOver {
    pub fn on_unlock(&mut self, a: AccountId) {
        self.accounts.insert(
            a,
            Entry {
                due: true,
                ..Entry::default()
            },
        );
    }

    pub fn on_lock(&mut self, a: AccountId) {
        self.accounts.remove(&a);
    }

    /// Whether to run the move before the round that starts now.
    /// `unregistered`: the account has a workspace without a key.
    pub fn due(&self, a: AccountId, unregistered: bool) -> bool {
        self.accounts
            .get(&a)
            .is_some_and(|e| e.due || (unregistered && !e.declined && e.question.is_none()))
    }

    /// The move asks about this fingerprint: what to tell it. `None`: stop
    /// the move, the person is being asked.
    pub fn answer(&mut self, a: AccountId, fingerprint: &str) -> Option<bool> {
        let e = self.accounts.get_mut(&a)?;
        if e.agreed.as_deref() == Some(fingerprint) {
            return Some(true);
        }
        e.agreed = None;
        e.due = false;
        e.question = Some(fingerprint.to_string());
        e.note = Some(NOT_MOVED.to_string());
        None
    }

    /// The fingerprint to ask the person about.
    pub fn question(&self, a: AccountId) -> Option<&str> {
        self.accounts.get(&a)?.question.as_deref()
    }

    /// Every open question.
    pub fn questions(&self) -> impl Iterator<Item = (AccountId, &str)> {
        self.accounts
            .iter()
            .filter_map(|(a, e)| Some((*a, e.question.as_deref()?)))
    }

    /// "Hand over": the caller also asks for a round.
    pub fn agree(&mut self, a: AccountId) {
        if let Some(e) = self.accounts.get_mut(&a)
            && let Some(q) = e.question.take()
        {
            e.agreed = Some(q);
            e.due = true;
        }
    }

    /// "Not now": quiet until [`Self::ask_again`] or the next unlock.
    pub fn decline(&mut self, a: AccountId) {
        if let Some(e) = self.accounts.get_mut(&a)
            && e.question.take().is_some()
        {
            e.declined = true;
        }
    }

    /// Whether "Not now" can be taken back.
    pub fn declined(&self, a: AccountId) -> bool {
        self.accounts.get(&a).is_some_and(|e| e.declined)
    }

    /// The caller also asks for a round.
    pub fn ask_again(&mut self, a: AccountId) {
        if let Some(e) = self.accounts.get_mut(&a) {
            e.declined = false;
            e.due = true;
        }
    }

    pub fn finished(&mut self, a: AccountId, r: &MoveReport) {
        if let Some(e) = self.accounts.get_mut(&a) {
            e.due = r.note == Some(NOT_FINISHED);
            e.note = r.note.map(str::to_string);
        }
    }

    /// Whether the error is about the server's key: noted here, and the
    /// round goes on. Any other one ends the round.
    pub fn failed(&mut self, a: AccountId, e: &SyncError) -> bool {
        let SyncError::SessionsKey(p) = e else {
            return false;
        };
        if let Some(entry) = self.accounts.get_mut(&a) {
            entry.due = true;
            entry.note = Some(p.user_message());
        }
        true
    }

    /// What the workspace's header and Settings show.
    pub fn note(&self, a: AccountId) -> Option<&str> {
        self.accounts.get(&a)?.note.as_deref()
    }
}
