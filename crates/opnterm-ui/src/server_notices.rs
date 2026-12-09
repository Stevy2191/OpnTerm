// SPDX-License-Identifier: GPL-3.0-or-later
//! Notices of server accounts (#111), shown as system notifications.
//!
//! [`tick`] (with sync, about every second) reads each signed-in account's
//! notice log about every minute, and soon after it signs in, from where
//! its [`Inbox`] left off. What is new goes in [`take_fresh`], which the
//! app shows (Settings > General, "Show notifications from the server").
//! The first read on a computer shows nothing, so a new install does not
//! pop up a month of notices. A server that predates notices answers 404:
//! it is not asked again until the app restarts. Each account's inbox is
//! saved as `notices-<account>.json` in the data folder.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{App, AsyncApp, Entity, Global};
use opnterm_core::ids::{AccountId, HostId};
use opnterm_proto::ErrorCode;
use opnterm_proto::notify::Notice;
use opnterm_state::{AppData, ServerStatus, now_ms};
use opnterm_sync::notify::{Inbox, title};

use crate::server_sessions::{ServerSessions, account_call};

/// How often the log is read.
pub const EVERY_MS: i64 = 60_000;
/// How long after a failed read it is tried again.
pub const RETRY_MS: i64 = 30_000;

/// One account's inbox and how its reads stand.
#[derive(Default)]
struct Book {
    inbox: Inbox,
    loaded: bool,
    busy: bool,
    last: i64,
    failed_at: Option<i64>,
    /// The server has no notices (404).
    unsupported: bool,
}

/// The inboxes of this computer's server accounts.
#[derive(Default)]
pub struct ServerNotices {
    books: HashMap<AccountId, Book>,
    /// Notifications to show: (title, body).
    fresh: Vec<(String, String)>,
}

impl Global for ServerNotices {}

fn path(a: AccountId) -> Option<PathBuf> {
    opnterm_state::paths::data_dir().map(|d| d.join(format!("notices-{}.json", a.0)))
}

/// A saved inbox; a missing or damaged one reads as empty.
pub fn inbox_from_text(text: Option<&str>) -> Inbox {
    text.and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or_default()
}

fn save(a: AccountId, inbox: &Inbox) {
    let Some(p) = path(a) else { return };
    if let Some(dir) = p.parent() {
        let _ = opnterm_state::paths::ensure_private_dir(dir);
    }
    if let Ok(json) = serde_json::to_string(inbox) {
        let _ = std::fs::write(p, json);
    }
}

/// Whether an account's log is due to be read now.
pub fn due(now: i64, last: i64, failed_at: Option<i64>) -> bool {
    match failed_at {
        Some(f) => now - f >= RETRY_MS,
        None => now - last >= EVERY_MS,
    }
}

/// The notifications for notices read now: the notice's title (with this
/// computer's name for its host) and where it came from.
pub fn texts(
    server: &str,
    notices: &[Notice],
    name: impl Fn(uuid::Uuid) -> Option<String>,
) -> Vec<(String, String)> {
    notices
        .iter()
        .map(|n| {
            let host = n.host_id.and_then(&name);
            (
                title(n, host.as_deref()),
                format!("OpnTerm \u{b7} {server}"),
            )
        })
        .collect()
}

/// The server's name as shown: its URL without the scheme.
pub fn server_label(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string()
}

fn books(cx: &mut App) -> &mut ServerNotices {
    cx.default_global::<ServerNotices>()
}

fn book(a: AccountId, cx: &mut App) -> &mut Book {
    let b = books(cx).books.entry(a).or_default();
    if !b.loaded {
        b.loaded = true;
        let text = path(a).and_then(|p| std::fs::read_to_string(p).ok());
        b.inbox = inbox_from_text(text.as_deref());
    }
    b
}

/// Called about every second (with sync): reads the logs that are due.
pub fn tick(data: &Entity<AppData>, cx: &mut App) {
    let now = now_ms();
    let ready: Vec<AccountId> = {
        let d = data.read(cx);
        d.accounts()
            .iter()
            .map(|r| r.id)
            .filter(|a| {
                d.is_account_unlocked(*a)
                    && d.account_status(*a) == Some(ServerStatus::SignedIn)
                    && ServerSessions::live(*a, cx).is_some()
            })
            .collect()
    };
    for a in ready {
        let b = book(a, cx);
        if b.busy || b.unsupported || !due(now, b.last, b.failed_at) {
            continue;
        }
        read(data, a, cx);
    }
}

fn read(data: &Entity<AppData>, a: AccountId, cx: &mut App) {
    let after = book(a, cx).inbox.after();
    let rx = account_call(data, a, cx, move |client, shared| async move {
        opnterm_sync::notify::notices(&client, &shared, after).await
    });
    let Some(rx) = rx else { return };
    book(a, cx).busy = true;
    let data = data.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let r = rx.recv().await;
        cx.update(|cx| {
            let now = now_ms();
            let b = book(a, cx);
            b.busy = false;
            b.last = now;
            match r {
                Ok(Ok(new)) => {
                    b.failed_at = None;
                    let changed = !new.is_empty() || !b.inbox.filled;
                    let shown = b.inbox.take(new);
                    if changed {
                        save(a, &b.inbox);
                    }
                    if !shown.is_empty() {
                        let texts = {
                            let d = data.read(cx);
                            let server = d
                                .accounts()
                                .iter()
                                .find(|r| r.id == a)
                                .map(|r| server_label(&r.url))
                                .unwrap_or_default();
                            let wss = d.workspaces_of(a);
                            texts(&server, &shown, |h| {
                                wss.iter().find_map(|ws| {
                                    d.snapshot(*ws)?
                                        .hosts
                                        .iter()
                                        .find(|x| x.id == HostId(h))
                                        .map(|x| x.name.clone())
                                })
                            })
                        };
                        books(cx).fresh.extend(texts);
                    }
                }
                Ok(Err(e)) if e.code() == Some(ErrorCode::NotFound) => b.unsupported = true,
                _ => b.failed_at = Some(now),
            }
        });
    })
    .detach();
}

/// The notifications to show now (each once).
pub fn take_fresh(cx: &mut App) -> Vec<(String, String)> {
    if cx
        .try_global::<ServerNotices>()
        .is_some_and(|n| !n.fresh.is_empty())
    {
        std::mem::take(&mut books(cx).fresh)
    } else {
        Vec::new()
    }
}

/// Whether account `a`'s server keeps notices (as far as is known).
pub fn server_has_notices(a: AccountId, cx: &App) -> bool {
    cx.try_global::<ServerNotices>()
        .and_then(|n| n.books.get(&a))
        .is_none_or(|b| !b.unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::notify::Kind;
    use uuid::Uuid;

    #[test]
    fn reads_are_due_every_minute_and_retried_after_a_failure() {
        assert!(due(EVERY_MS, 0, None), "the first read");
        assert!(!due(EVERY_MS + 10, 20, None));
        assert!(due(EVERY_MS + 20, 20, None));
        assert!(!due(100, 0, Some(90)));
        assert!(due(90 + RETRY_MS, 0, Some(90)));
    }

    #[test]
    fn a_saved_inbox_reads_back() {
        let mut i = Inbox::default();
        let n = Notice {
            id: Uuid::new_v4(),
            at: 5,
            kind: Kind::SignIn,
            title: "New sign-in".into(),
            host: None,
            host_id: None,
            link: None,
        };
        i.take(vec![n]);
        i.mark_read();
        let text = serde_json::to_string(&i).unwrap();
        assert_eq!(inbox_from_text(Some(&text)), i);
        assert_eq!(inbox_from_text(Some("{damaged")), Inbox::default());
        assert_eq!(inbox_from_text(None), Inbox::default());
    }

    #[test]
    fn notifications_name_the_host_as_this_computer_does() {
        let h = Uuid::new_v4();
        let n = Notice {
            id: Uuid::new_v4(),
            at: 1,
            kind: Kind::HostAlert,
            title: "10.0.0.5 needs attention: it is down".into(),
            host: Some("10.0.0.5".into()),
            host_id: Some(h),
            link: None,
        };
        let t = texts("opnterm.example.org", &[n], |id| {
            (id == h).then(|| "web-1".to_string())
        });
        assert_eq!(
            t,
            [(
                "web-1 needs attention: it is down".to_string(),
                "OpnTerm \u{b7} opnterm.example.org".to_string()
            )]
        );
        assert_eq!(
            server_label("https://opnterm.example.org/"),
            "opnterm.example.org"
        );
    }
}
