// SPDX-License-Identifier: GPL-3.0-or-later
//! Notifications (#111) from the apps: the user's notice log, their push
//! choices, "Send test notification", and an admin's ntfy settings.
//!
//! [`Inbox`] is a device's copy of the log (no I/O): what it has read,
//! which notices are new since the last look (for system notifications)
//! and how many are unread.

use opnterm_proto::notify::{Notice, NoticeList, PushSettings, TestResult, UserSettings};
use opnterm_proto::paths;
use serde::{Deserialize, Serialize};

use crate::transport::Method;
use crate::{ServerClient, SharedSession, SyncError, Transport, fresh_access};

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

fn json(v: &impl Serialize) -> Result<serde_json::Value, SyncError> {
    serde_json::to_value(v).map_err(|e| SyncError::Protocol(e.to_string()))
}

/// The notices after `after` (Unix ms; all kept ones with `None`), newest
/// first. A server older than #111 answers `NotFound`.
pub async fn notices<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    after: Option<i64>,
) -> Result<Vec<Notice>, SyncError> {
    let path = match after {
        Some(a) => format!("{}?after={a}", paths::NOTICES),
        None => paths::NOTICES.to_string(),
    };
    let l: NoticeList = call(client, shared, Method::Get, &path, None).await?;
    Ok(l.notices)
}

/// The user's push choices (made, with a new topic, the first time).
pub async fn settings<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<UserSettings, SyncError> {
    call(client, shared, Method::Get, paths::NOTIFY_SETTINGS, None).await
}

pub async fn save_settings<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    s: &UserSettings,
) -> Result<UserSettings, SyncError> {
    call(
        client,
        shared,
        Method::Put,
        paths::NOTIFY_SETTINGS,
        Some(json(s)?),
    )
    .await
}

/// Sends a test notification to this user now.
pub async fn test<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<TestResult, SyncError> {
    call(
        client,
        shared,
        Method::Post,
        paths::NOTIFY_TEST,
        Some(serde_json::json!({})),
    )
    .await
}

/// An admin's ntfy settings.
pub async fn push_settings<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
) -> Result<PushSettings, SyncError> {
    call(client, shared, Method::Get, paths::ADMIN_PUSH, None).await
}

/// Saves them (`secret: None` keeps the saved token or password).
pub async fn save_push_settings<T: Transport>(
    client: &ServerClient<T>,
    shared: &SharedSession,
    s: &PushSettings,
) -> Result<PushSettings, SyncError> {
    call(
        client,
        shared,
        Method::Put,
        paths::ADMIN_PUSH,
        Some(json(s)?),
    )
    .await
}

/// A notice's title as the app shows it: the host's address (all the
/// server knows) replaced by the app's own name for `host_id`, when it has
/// one.
pub fn title(n: &Notice, host_name: Option<&str>) -> String {
    match (&n.host, host_name) {
        (Some(addr), Some(name)) if !addr.is_empty() && n.title.contains(addr.as_str()) => {
            n.title.replacen(addr.as_str(), name, 1)
        }
        _ => n.title.clone(),
    }
}

/// Notices kept on a device.
pub const INBOX_MAX: usize = opnterm_proto::notify::PAGE_MAX;

/// A device's copy of one account's notices.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inbox {
    /// Newest first, each id once, at most [`INBOX_MAX`].
    pub notices: Vec<Notice>,
    /// The newest notice the user has seen in the list (Unix ms).
    #[serde(default)]
    pub read_at: i64,
    /// The newest notice already shown as a system notification.
    #[serde(default)]
    pub shown_at: i64,
    /// Filled at least once (the first fill shows nothing as new).
    #[serde(default)]
    pub filled: bool,
}

impl Inbox {
    /// Where the next read carries on (`None`: read everything kept).
    pub fn after(&self) -> Option<i64> {
        self.notices.first().map(|n| n.at)
    }

    /// Takes newly read notices; returns those to show as system
    /// notifications now (oldest first): none on the first fill, so a new
    /// device does not pop up a month of them.
    pub fn take(&mut self, new: Vec<Notice>) -> Vec<Notice> {
        for n in new {
            if !self.notices.iter().any(|o| o.id == n.id) {
                self.notices.push(n);
            }
        }
        self.notices
            .sort_by_key(|n| std::cmp::Reverse((n.at, n.id)));
        self.notices.truncate(INBOX_MAX);
        let newest = self.notices.first().map_or(0, |n| n.at);
        if !self.filled {
            self.filled = true;
            self.shown_at = newest;
            return Vec::new();
        }
        let mut fresh: Vec<Notice> = self
            .notices
            .iter()
            .filter(|n| n.at > self.shown_at)
            .cloned()
            .collect();
        fresh.reverse();
        self.shown_at = self.shown_at.max(newest);
        fresh
    }

    /// Notices newer than the last look at the list.
    pub fn unread(&self) -> usize {
        self.notices.iter().filter(|n| n.at > self.read_at).count()
    }

    /// The list was looked at.
    pub fn mark_read(&mut self) {
        self.read_at = self.read_at.max(self.notices.first().map_or(0, |n| n.at));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::notify::Kind;
    use uuid::Uuid;

    fn n(at: i64) -> Notice {
        Notice {
            id: Uuid::new_v4(),
            at,
            kind: Kind::SignIn,
            title: format!("at {at}"),
            host: None,
            host_id: None,
            link: None,
        }
    }

    #[test]
    fn the_first_fill_shows_nothing_and_later_ones_show_once() {
        let mut i = Inbox::default();
        assert_eq!(i.after(), None);
        assert!(i.take(vec![n(10), n(20)]).is_empty());
        assert_eq!(i.unread(), 2);
        assert_eq!(i.after(), Some(20));

        let (a, b) = (n(30), n(40));
        let shown = i.take(vec![b.clone(), a.clone()]);
        assert_eq!(shown, vec![a.clone(), b.clone()], "oldest first");
        // The same again: nothing new, nothing twice.
        assert!(i.take(vec![a, b]).is_empty());
        assert_eq!(i.notices.len(), 4);

        i.mark_read();
        assert_eq!(i.unread(), 0);
        i.take(vec![n(50)]);
        assert_eq!(i.unread(), 1);
    }

    #[test]
    fn titles_use_the_apps_host_name() {
        let mut x = n(1);
        x.title = "10.0.0.5 needs attention: it is down".into();
        x.host = Some("10.0.0.5".into());
        assert_eq!(
            title(&x, Some("web-1")),
            "web-1 needs attention: it is down"
        );
        assert_eq!(title(&x, None), x.title);
    }

    #[test]
    fn it_keeps_the_newest() {
        let mut i = Inbox::default();
        i.take((0..(INBOX_MAX as i64 + 10)).map(n).collect());
        assert_eq!(i.notices.len(), INBOX_MAX);
        assert_eq!(i.notices.last().unwrap().at, 10);
    }
}
