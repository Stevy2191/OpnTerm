// SPDX-License-Identifier: GPL-3.0-or-later
//! Command history (#105) in the app: each workspace's list, read from its
//! sealed file when first needed (the workspace must be unlocked), kept in
//! memory, and written back a moment after a change. A workspace that
//! locks is dropped from memory, so its history is hidden like the rest of
//! the vault.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui::{App, AsyncApp, BorrowAppContext, Entity, Global};
use opnterm_core::cmd_history::{CommandHistory, Entry};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_state::AppData;

use crate::settings::AppSettings;

/// How long after a change the files are written.
const SAVE_AFTER: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Histories {
    lists: HashMap<WorkspaceId, CommandHistory>,
    dirty: HashSet<WorkspaceId>,
    saving: bool,
    /// Bumped on every change, for views.
    rev: u64,
}

impl Global for Histories {}

/// Changes whenever any history changes.
pub fn rev(cx: &App) -> u64 {
    cx.try_global::<Histories>().map_or(0, |h| h.rev)
}

/// `ws`'s history, read in if needed; `None` while it is locked.
fn list<'a>(
    data: &Entity<AppData>,
    ws: WorkspaceId,
    cx: &'a mut App,
) -> Option<&'a mut CommandHistory> {
    if !data.read(cx).is_unlocked(ws) {
        let h = cx.default_global::<Histories>();
        h.lists.remove(&ws);
        h.dirty.remove(&ws);
        return None;
    }
    if !cx.default_global::<Histories>().lists.contains_key(&ws) {
        let read = opnterm_state::cmd_history::file(ws)
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| data.read(cx).open_history(ws, &b))
            .unwrap_or_default();
        cx.default_global::<Histories>().lists.insert(ws, read);
    }
    cx.default_global::<Histories>().lists.get_mut(&ws)
}

fn changed(data: &Entity<AppData>, ws: WorkspaceId, cx: &mut App) {
    let h = cx.default_global::<Histories>();
    h.dirty.insert(ws);
    let start = !h.saving;
    h.saving = true;
    // Through update_global, so views observing it redraw.
    cx.update_global::<Histories, _>(|h, _| h.rev += 1);
    if start {
        let data = data.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(SAVE_AFTER).await;
            cx.update(|cx| flush(&data, false, cx));
        })
        .detach();
    }
}

/// Writes the changed workspaces' files now: sealed here, written off the
/// UI thread unless `wait` (quitting).
pub fn flush(data: &Entity<AppData>, wait: bool, cx: &mut App) {
    let h = cx.default_global::<Histories>();
    h.saving = false;
    let dirty: Vec<WorkspaceId> = h.dirty.drain().collect();
    let mut writes = Vec::new();
    for ws in dirty {
        let Some(list) = cx.default_global::<Histories>().lists.get(&ws).cloned() else {
            continue;
        };
        let (Some(path), Some(sealed)) = (
            opnterm_state::cmd_history::file(ws),
            data.read(cx).seal_history(ws, &list),
        ) else {
            continue;
        };
        writes.push((path, sealed));
    }
    if writes.is_empty() {
        return;
    }
    if wait {
        write_all(writes);
    } else {
        cx.background_executor()
            .spawn(async move { write_all(writes) })
            .detach();
    }
}

fn write_all(writes: Vec<(std::path::PathBuf, Vec<u8>)>) {
    for (path, sealed) in writes {
        if let Some(dir) = path.parent() {
            let _ = opnterm_state::paths::ensure_private_dir(dir);
        }
        if let Err(e) = std::fs::write(&path, sealed) {
            eprintln!("opnterm: could not save command history: {e}");
        }
    }
}

/// Keeps `line`, run in a terminal on `host`, unless history is off.
pub fn add(data: &Entity<AppData>, ws: WorkspaceId, host: HostId, line: &str, cx: &mut App) {
    if !AppSettings::get(cx).keep_history {
        return;
    }
    let now = opnterm_state::now_ms() / 1000;
    let key = host.0.to_string();
    let Some(l) = list(data, ws, cx) else { return };
    if l.add(&key, line, now as i64) {
        changed(data, ws, cx);
    }
}

/// `host`'s commands, newest first, matching `query`.
pub fn entries(
    data: &Entity<AppData>,
    ws: WorkspaceId,
    host: HostId,
    query: &str,
    cx: &mut App,
) -> Vec<Entry> {
    let key = host.0.to_string();
    list(data, ws, cx)
        .map(|l| l.list(&key, query).into_iter().cloned().collect())
        .unwrap_or_default()
}

/// Drops `commands` from `host`'s history.
pub fn delete(
    data: &Entity<AppData>,
    ws: WorkspaceId,
    host: HostId,
    commands: &[String],
    cx: &mut App,
) {
    let key = host.0.to_string();
    if let Some(l) = list(data, ws, cx) {
        l.delete(&key, commands);
        changed(data, ws, cx);
    }
}

/// Forgets `host`'s history.
pub fn clear_host(data: &Entity<AppData>, ws: WorkspaceId, host: HostId, cx: &mut App) {
    let key = host.0.to_string();
    if let Some(l) = list(data, ws, cx) {
        l.clear_host(&key);
        changed(data, ws, cx);
    }
}

/// Forgets every workspace's history on this device, locked ones too
/// (their files are removed).
pub fn clear_all(cx: &mut App) {
    cx.default_global::<Histories>();
    cx.update_global::<Histories, _>(|h, _| {
        h.lists.clear();
        h.dirty.clear();
        h.rev += 1;
    });
    if let Some(dir) = opnterm_state::cmd_history::dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
}
