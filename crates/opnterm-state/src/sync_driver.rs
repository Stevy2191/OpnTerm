// SPDX-License-Identifier: GPL-3.0-or-later
//! When each signed-in account syncs: right after it unlocks (or signs in),
//! about 2 s after a change made here, and every 60 s. Never two rounds of
//! one account at once. After an error, the next try waits 5 s, then 30 s,
//! then 120 s; being offline is not an error (the normal schedule retries).
//! Pure: the app feeds it times and results and runs the rounds it names.

use std::collections::HashMap;

use opnterm_core::ids::AccountId;
use opnterm_core::words::THIS_COMPUTER;
use opnterm_sync::{RoundReport, SyncError};

use crate::account::StatusTone;
use crate::server_flow::ServerStatus;

/// A local change syncs this long after the last one (ms).
pub const DEBOUNCE_MS: i64 = 2_000;
/// An idle account checks the server this often (ms).
pub const POLL_MS: i64 = 60_000;
/// Waits after consecutive errors (ms); the last one repeats.
pub const BACKOFF_MS: [i64; 3] = [5_000, 30_000, 120_000];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStatus {
    /// Synced (`last`: when, ms since the epoch), or not yet.
    Idle {
        last: Option<i64>,
    },
    Syncing,
    /// Its workspaces are being handed to the server (#131).
    Moving,
    /// The server could not be reached; changes wait here.
    Offline,
    Error(String),
    /// A workspace deleted on another device still has tabs open here.
    NeedsTabsClosed,
}

#[derive(Clone, Debug, Default)]
struct Entry {
    due_now: bool,
    last_change: Option<i64>,
    last_end: Option<i64>,
    running: bool,
    errors: usize,
    retry_at: Option<i64>,
    signed_out: bool,
    status: Option<SyncStatus>,
    /// Items the last round could not upload, and why.
    rejected: Vec<(uuid::Uuid, opnterm_proto::ErrorCode)>,
}

#[derive(Clone, Debug, Default)]
pub struct SyncDriver {
    accounts: HashMap<AccountId, Entry>,
}

impl SyncDriver {
    /// The account was unlocked (or signed in again): sync now.
    pub fn on_unlock(&mut self, a: AccountId) {
        let e = self.accounts.entry(a).or_default();
        e.due_now = true;
        e.signed_out = false;
        e.errors = 0;
        e.retry_at = None;
    }

    /// The account was locked: forget it (a running round stops itself).
    pub fn on_lock(&mut self, a: AccountId) {
        if let Some(e) = self.accounts.get_mut(&a) {
            if e.running {
                // Keep the entry until the round reports back.
                e.due_now = false;
                e.last_change = None;
                e.signed_out = true;
            } else {
                self.accounts.remove(&a);
            }
        }
    }

    pub fn knows(&self, a: AccountId) -> bool {
        self.accounts.get(&a).is_some_and(|e| !e.signed_out)
    }

    /// Something changed in one of the account's workspaces on this device.
    pub fn on_local_change(&mut self, a: AccountId, now: i64) {
        if let Some(e) = self.accounts.get_mut(&a) {
            e.last_change = Some(now);
        }
    }

    /// "Sync now".
    pub fn request(&mut self, a: AccountId) {
        if let Some(e) = self.accounts.get_mut(&a)
            && !e.signed_out
        {
            e.due_now = true;
            e.retry_at = None;
        }
    }

    fn due(e: &Entry, now: i64) -> bool {
        if e.running || e.signed_out {
            return false;
        }
        if e.due_now {
            return true;
        }
        if e.retry_at.is_some_and(|t| now < t) {
            return false;
        }
        if e.retry_at.is_some() {
            return true;
        }
        e.last_change.is_some_and(|c| now >= c + DEBOUNCE_MS)
            || e.last_end.is_none_or(|t| now >= t + POLL_MS)
    }

    /// The accounts whose round should start now; they count as running
    /// until [`Self::on_round_done`].
    pub fn on_tick(&mut self, now: i64) -> Vec<AccountId> {
        let mut out: Vec<AccountId> = self
            .accounts
            .iter()
            .filter(|(_, e)| Self::due(e, now))
            .map(|(a, _)| *a)
            .collect();
        out.sort();
        for a in &out {
            let e = self.accounts.get_mut(a).expect("listed above");
            e.running = true;
            e.due_now = false;
            e.last_change = None;
            e.status = Some(SyncStatus::Syncing);
        }
        out
    }

    /// The round that started hands the account's workspaces over first
    /// (`true`), or is done with that.
    pub fn on_moving(&mut self, a: AccountId, moving: bool) {
        if let Some(e) = self.accounts.get_mut(&a)
            && e.running
        {
            e.status = Some(if moving {
                SyncStatus::Moving
            } else {
                SyncStatus::Syncing
            });
        }
    }

    /// A round of `a` ended.
    pub fn on_round_done(&mut self, a: AccountId, r: Result<&RoundReport, &SyncError>, now: i64) {
        let Some(e) = self.accounts.get_mut(&a) else {
            return;
        };
        e.running = false;
        e.last_end = Some(now);
        if e.signed_out {
            // Locked meanwhile.
            self.accounts.remove(&a);
            return;
        }
        match r {
            Ok(report) => {
                e.rejected = report.rejected.clone();
                e.errors = 0;
                e.retry_at = None;
                e.status = Some(SyncStatus::Idle { last: Some(now) });
            }
            Err(err) if err.is_signed_out() => {
                e.signed_out = true;
                e.status = Some(SyncStatus::Error(err.user_message()));
            }
            Err(SyncError::Network(_)) => {
                e.retry_at = None;
                e.status = Some(SyncStatus::Offline);
            }
            Err(err) => {
                let wait = BACKOFF_MS[e.errors.min(BACKOFF_MS.len() - 1)];
                e.errors += 1;
                e.retry_at = Some(now + wait);
                e.status = Some(SyncStatus::Error(err.user_message()));
            }
        }
    }

    pub fn status(&self, a: AccountId) -> Option<&SyncStatus> {
        self.accounts.get(&a).and_then(|e| e.status.as_ref())
    }

    /// Items the last round could not upload (they stay here, unsynced).
    pub fn rejected(&self, a: AccountId) -> &[(uuid::Uuid, opnterm_proto::ErrorCode)] {
        self.accounts.get(&a).map_or(&[], |e| e.rejected.as_slice())
    }

    pub fn is_running(&self, a: AccountId) -> bool {
        self.accounts.get(&a).is_some_and(|e| e.running)
    }

    /// Any round running (locking waits for it through the session's busy
    /// guard; this is for the UI).
    pub fn any_running(&self) -> bool {
        self.accounts.values().any(|e| e.running)
    }
}

/// The account's dot in the sidebar and its tooltip: green synced, amber
/// syncing, grey offline, red signed out or an error.
pub fn sync_dot(server: Option<ServerStatus>, sync: Option<&SyncStatus>) -> (StatusTone, String) {
    match (server, sync) {
        (None, _) => (StatusTone::Neutral, "Locked".into()),
        (Some(ServerStatus::SignedOut), _) => (StatusTone::Bad, signed_out_note()),
        (Some(ServerStatus::SignedIn), Some(SyncStatus::Moving)) => {
            (StatusTone::Busy, "Switching over\u{2026}".into())
        }
        (Some(ServerStatus::Connecting), _)
        | (_, Some(SyncStatus::Syncing | SyncStatus::Moving)) => {
            (StatusTone::Busy, "Syncing\u{2026}".into())
        }
        (Some(ServerStatus::Offline), _) | (_, Some(SyncStatus::Offline)) => (
            StatusTone::Neutral,
            "Offline - changes will sync when the server is reachable".into(),
        ),
        (_, Some(SyncStatus::Error(m))) => (StatusTone::Bad, m.clone()),
        (_, Some(SyncStatus::NeedsTabsClosed)) => (
            StatusTone::Bad,
            "Close the tabs of a workspace deleted on another device".into(),
        ),
        (Some(ServerStatus::SignedIn), Some(SyncStatus::Idle { last: Some(t) })) => {
            (StatusTone::Good, format!("Synced at {}", clock(*t)))
        }
        (Some(ServerStatus::SignedIn), _) => (StatusTone::Good, "Signed in".into()),
    }
}

/// Under the account's line while it is signed out: its hosts still show
/// (the vault opens without the server), so say what they are.
pub fn signed_out_note() -> String {
    format!(
        "Signed out of the server. These hosts are the copy on {THIS_COMPUTER}. Sign in to sync \
         changes."
    )
}

/// "14:05" in local time.
pub fn clock(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// "23 December at 14:05" in local time, from Unix seconds.
pub fn day_and_clock(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%-d %B at %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// Milliseconds since the epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Why an item stays here, for Settings.
pub fn rejected_text(code: opnterm_proto::ErrorCode) -> &'static str {
    match code {
        opnterm_proto::ErrorCode::PayloadTooLarge => "too large to sync",
        opnterm_proto::ErrorCode::QuotaExceeded => {
            "over the server\u{2019}s limit for your account"
        }
        _ => "refused by the server",
    }
}

/// Why a conflict notice was kept, for Settings.
pub fn conflict_reason_text(reason: opnterm_core::sync_store::ConflictReason) -> &'static str {
    match reason {
        opnterm_core::sync_store::ConflictReason::BothEdited => {
            "changed on two devices; this version lost"
        }
        opnterm_core::sync_store::ConflictReason::DeletedElsewhere => {
            "deleted on another device; your edit was kept"
        }
        opnterm_core::sync_store::ConflictReason::ReadOnly => {
            "your role in the workspace no longer allows it; your edit was undone"
        }
    }
}
