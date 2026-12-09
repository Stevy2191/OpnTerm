// SPDX-License-Identifier: GPL-3.0-or-later
//! Run history (#108) from the apps: entries sealed with the account key
//! ([`UnlockedVault::encrypt_history`]) and stored on the server, read back
//! a page at a time, and the server's scheduled runs as entries.
//!
//! The device's copy and what it still has to send are
//! [`opnterm_core::run_book::AccountHistory`]; [`send`] sends an
//! [`Outgoing`] and says what went through.

use opnterm_core::ids::HostId;
use opnterm_core::run_book::{Outgoing, Sent, fit};
use opnterm_core::run_history::{RunEntry, RunKind, RunTarget, TargetState};
use opnterm_proto::history::{self as wire, Entry, Page, PageQuery, PutEntry};
use opnterm_proto::level2::{ScheduledRun, ScheduledRunList};
use opnterm_proto::{B64, Empty, ErrorCode, paths};
use opnterm_vault::UnlockedVault;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::transport::Method;
use crate::{ServerClient, SharedSession, SyncError, Transport, fresh_access};

/// What the seal adds to the JSON (nonce and tag), with room to spare.
const SEAL_OVERHEAD: usize = 64;

/// The device name scheduled runs show.
pub const SCHEDULE_DEVICE: &str = "Server schedule";

async fn call<T: Transport, R: serde::de::DeserializeOwned>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    method: Method,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<R, SyncError> {
    let access = fresh_access(client, shared).await?;
    shared.note(client.authed(method, path, body, access.expose()).await)
}

fn entry_path(id: Uuid) -> String {
    format!("{}/{id}", paths::HISTORY)
}

/// Seals `run` for the server, its logs cut to fit
/// [`wire::MAX_ENTRY_BYTES`]. `None` when it can't be made to fit.
pub fn seal(vault: &UnlockedVault, run: &RunEntry) -> Option<PutEntry> {
    let (_, json) = fit(run, wire::MAX_ENTRY_BYTES - SEAL_OVERHEAD)?;
    let json = Zeroizing::new(json);
    Some(PutEntry {
        at: run.started_ms,
        ciphertext: B64::new(vault.encrypt_history(run.id, &json)),
    })
}

/// Opens an entry; `None` for one that does not decrypt for its id (not
/// this account's key, or changed) or is not a run.
pub fn open(vault: &UnlockedVault, e: &Entry) -> Option<RunEntry> {
    let json = Zeroizing::new(vault.decrypt_history(e.id, e.ciphertext.as_bytes()).ok()?);
    let run: RunEntry = serde_json::from_slice(&json).ok()?;
    (run.id == e.id).then_some(run)
}

/// Stores (or replaces) one entry.
pub async fn put<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
    entry: &PutEntry,
) -> Result<(), SyncError> {
    let body = serde_json::to_value(entry).map_err(|e| SyncError::Protocol(e.to_string()))?;
    let _: Empty = call(client, shared, Method::Put, &entry_path(id), Some(body)).await?;
    Ok(())
}

pub async fn delete<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    id: Uuid,
) -> Result<(), SyncError> {
    let _: Empty = call(client, shared, Method::Delete, &entry_path(id), None).await?;
    Ok(())
}

/// Deletes all of the account's run history.
pub async fn clear<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<(), SyncError> {
    let _: Empty = call(client, shared, Method::Delete, paths::HISTORY, None).await?;
    Ok(())
}

/// One page, as the server sent it (still sealed).
pub async fn page<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    q: PageQuery,
) -> Result<Page, SyncError> {
    let query = q.to_query();
    let path = if query.is_empty() {
        paths::HISTORY.to_string()
    } else {
        format!("{}?{query}", paths::HISTORY)
    };
    call(client, shared, Method::Get, &path, None).await
}

/// A page of runs, opened: newest first, older than `before` (the newest
/// with `None`). Also whether older ones remain, and how many entries did
/// not open (skipped).
#[derive(Debug, Default)]
pub struct Opened {
    pub runs: Vec<RunEntry>,
    pub more: bool,
    pub unreadable: usize,
}

pub async fn read<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    vault: &UnlockedVault,
    before: Option<(i64, Uuid)>,
    limit: u32,
) -> Result<Opened, SyncError> {
    let p = page(
        client,
        shared,
        PageQuery {
            before,
            limit: Some(limit),
        },
    )
    .await?;
    let mut out = Opened {
        more: p.more,
        ..Opened::default()
    };
    for e in &p.entries {
        match open(vault, e) {
            Some(r) => out.runs.push(r),
            None => out.unreadable += 1,
        }
    }
    Ok(out)
}

/// Sends what the device has queued: the clear, then deletes, then
/// entries. Stops at the first error that is not about one entry, and
/// returns what went through with it.
pub async fn send<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    vault: &UnlockedVault,
    out: &Outgoing,
) -> (Sent, Option<SyncError>) {
    let mut sent = Sent::default();
    if out.clear {
        if let Err(e) = clear(client, shared).await {
            return (sent, Some(e));
        }
        sent.cleared = true;
    }
    for id in &out.deletes {
        if let Err(e) = delete(client, shared, *id).await {
            return (sent, Some(e));
        }
        sent.deleted.push(*id);
    }
    for run in &out.uploads {
        let Some(entry) = seal(vault, run) else {
            sent.refused.push(run.id);
            continue;
        };
        match put(client, shared, run.id, &entry).await {
            Ok(()) => sent.uploaded.push(run.clone()),
            Err(e)
                if matches!(
                    e.code(),
                    Some(ErrorCode::PayloadTooLarge | ErrorCode::BadRequest)
                ) =>
            {
                // This entry only (too big, or a clock far ahead).
                sent.refused.push(run.id);
            }
            Err(e) => return (sent, Some(e)),
        }
    }
    (sent, None)
}

/// The runs of every one of the account's scheduled snippets (no output).
pub async fn scheduled_runs<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<ScheduledRunList, SyncError> {
    call(
        client,
        shared,
        Method::Get,
        paths::SERVER_SESSIONS_RUNS,
        None,
    )
    .await
}

/// A scheduled run as a run history entry (its output is not in it: the
/// schedule's runs list has it). `host_name` names the host, when known.
pub fn scheduled_entry(run: &ScheduledRun, host_name: Option<&str>) -> RunEntry {
    let s = &run.summary;
    let start = s.at.saturating_mul(1000);
    let end = start.saturating_add(i64::try_from(s.duration_ms).unwrap_or(i64::MAX / 2));
    let mut t = RunTarget::new(Some(HostId(run.host)), host_name.unwrap_or("Unknown host"));
    t.started_ms = Some(start);
    t.ended_ms = Some(end);
    t.exit_code = s.exit.map(i64::from);
    t.error = s.error.clone();
    t.state = if s.exit == Some(0) && s.error.is_none() {
        TargetState::Done
    } else {
        TargetState::Failed
    };
    let mut e = RunEntry::new(RunKind::Scheduled, &run.name, vec![t], start);
    e.id = s.id;
    e.detail = "Scheduled snippet".into();
    e.device = SCHEDULE_DEVICE.into();
    e.ended_ms = Some(end);
    e.again = Some(opnterm_core::run_history::Again::Schedule {
        schedule: run.schedule,
    });
    e
}

/// Entries read in a [`round`]'s refresh.
pub const ROUND_PAGE: u32 = 100;

/// One round for an account: sends what `book` has queued, then reads the
/// newest page into it. The lock is never held across a request, so the
/// app can record runs meanwhile. Returns how many entries did not open.
pub async fn round<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    vault: &UnlockedVault,
    book: &std::sync::Mutex<opnterm_core::run_book::AccountHistory>,
) -> Result<usize, SyncError> {
    let lock = || book.lock().unwrap_or_else(|p| p.into_inner());
    let out = lock().outgoing();
    if !out.is_empty() {
        let (sent, err) = send(client, shared, vault, &out).await;
        lock().sent(&sent);
        if let Some(e) = err {
            return Err(e);
        }
    }
    let page = read(client, shared, vault, None, ROUND_PAGE).await?;
    lock().merge_newest(page.runs, page.more);
    Ok(page.unreadable)
}

/// "Load more": the page older than what `book` holds.
pub async fn load_older<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    vault: &UnlockedVault,
    book: &std::sync::Mutex<opnterm_core::run_book::AccountHistory>,
) -> Result<usize, SyncError> {
    let lock = || book.lock().unwrap_or_else(|p| p.into_inner());
    let cursor = lock().cursor();
    let page = read(client, shared, vault, cursor, ROUND_PAGE).await?;
    lock().merge_older(page.runs, page.more);
    Ok(page.unreadable)
}
