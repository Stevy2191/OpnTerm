// SPDX-License-Identifier: GPL-3.0-or-later
//! Notifications on the phone (#111).
//!
//! Each linked server keeps a short log of notices (host alerts, scheduled
//! snippet failures, sign-ins and other account changes). The phone reads
//! each account's log with its sync round into an inbox
//! ([`opnterm_sync::notify::Inbox`], saved as `notices-<account>.json`),
//! shows the list ([`Core::notices`]) and hands new ones to the app to show
//! as Android notifications ([`Core::take_new_notices`]), except for
//! accounts that push to the phone through UnifiedPush (those arrive by
//! themselves, and would show twice).
//!
//! The user's push choices (topic, kinds, privacy) are kept on the server
//! ([`Core::push_choices`], [`Core::save_push_choices`]). A server that
//! predates notifications answers 404: its account shows as not supported.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use opnterm_core::ids::AccountId;
use opnterm_proto::ErrorCode;
use opnterm_proto::notify::{CHOOSABLE, Kind, Notice, UserSettings};
use opnterm_sync::SyncError;
use opnterm_sync::notify::{self as wire, Inbox};
use uuid::Uuid;

use crate::core::{Core, parse_id};
use crate::error::MobileError;

/// How long one call to the server may take.
const CALL: Duration = Duration::from_secs(20);

struct Account {
    inbox: Inbox,
    /// The server has no notifications (404).
    unsupported: bool,
}

/// The phone's inboxes, and which accounts push through UnifiedPush.
#[derive(Default)]
pub(crate) struct Inboxes {
    accounts: HashMap<AccountId, Account>,
    /// Read from `unified-push.json` once.
    unified: Option<HashSet<AccountId>>,
    /// New notices to show, oldest first (taken by the app).
    pending: Vec<NoticeItem>,
}

fn inbox_path(dir: &Path, a: AccountId) -> PathBuf {
    dir.join(format!("notices-{}.json", a.0))
}

fn unified_path(dir: &Path) -> PathBuf {
    dir.join("unified-push.json")
}

impl Inboxes {
    fn account(&mut self, dir: &Path, a: AccountId) -> &mut Account {
        self.accounts.entry(a).or_insert_with(|| Account {
            inbox: std::fs::read_to_string(inbox_path(dir, a))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default(),
            unsupported: false,
        })
    }

    fn unified(&mut self, dir: &Path) -> &mut HashSet<AccountId> {
        self.unified.get_or_insert_with(|| {
            std::fs::read_to_string(unified_path(dir))
                .ok()
                .and_then(|t| serde_json::from_str::<Vec<Uuid>>(&t).ok())
                .map(|v| v.into_iter().map(AccountId).collect())
                .unwrap_or_default()
        })
    }

    fn save_unified(&mut self, dir: &Path) {
        let ids: Vec<Uuid> = self.unified(dir).iter().map(|a| a.0).collect();
        let _ = std::fs::write(
            unified_path(dir),
            serde_json::to_string(&ids).unwrap_or_default(),
        );
    }

    fn save(&mut self, dir: &Path, a: AccountId) {
        let inbox = &self.account(dir, a).inbox;
        let _ = std::fs::write(
            inbox_path(dir, a),
            serde_json::to_string(inbox).unwrap_or_default(),
        );
    }
}

/// A kind a user can choose, for the toggles.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PushKind {
    /// "host_alert".
    pub id: String,
    /// "Host alerts".
    pub label: String,
}

/// One linked server's push choices, for Settings > Notifications.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PushChoices {
    pub account_id: String,
    /// The OpnTerm server ("https://opnterm.example.com").
    pub server: String,
    pub email: String,
    /// The server has notifications (older ones answer 404).
    pub supported: bool,
    /// Why the choices could not be read (offline, signed out), ready to
    /// show; the other fields are then empty.
    pub error: Option<String>,
    /// An admin turned push with ntfy on.
    pub push_on: bool,
    /// The ntfy server ("https://ntfy.sh").
    pub ntfy_url: String,
    /// The ntfy server needs a sign-in, so the ntfy app needs one too.
    pub needs_sign_in: bool,
    pub topic: String,
    /// Ids of the kinds pushed ([`PushKind::id`]).
    pub kinds: Vec<String>,
    /// Push only "Something needs your attention in OpnTerm".
    pub private_mode: bool,
    /// The phone's UnifiedPush endpoint is registered with this server.
    pub unified_push: bool,
}

/// A notice, for the list and for Android notifications.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoticeItem {
    pub id: String,
    pub account_id: String,
    /// Unix milliseconds.
    pub at_ms: i64,
    /// "host_alert".
    pub kind: String,
    /// "Host alerts".
    pub kind_label: String,
    /// With the phone's own name for the host.
    pub title: String,
    /// Where tapping it goes ("opnterm://host/<id>").
    pub link: Option<String>,
    /// Newer than the last look at the list.
    pub unread: bool,
}

fn kind_id(k: Kind) -> String {
    serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "other".into())
}

fn kind_of(id: &str) -> Option<Kind> {
    serde_json::from_value(serde_json::Value::String(id.to_string()))
        .ok()
        .filter(|k| CHOOSABLE.contains(k))
}

fn item(a: AccountId, n: &Notice, names: &[(Uuid, String)], read_at: i64) -> NoticeItem {
    let name = n
        .host_id
        .and_then(|h| names.iter().find(|(id, _)| *id == h))
        .map(|(_, name)| name.as_str());
    NoticeItem {
        id: n.id.to_string(),
        account_id: a.0.to_string(),
        at_ms: n.at,
        kind: kind_id(n.kind),
        kind_label: n.kind.label().to_string(),
        title: wire::title(n, name),
        link: n.link.clone(),
        unread: n.at > read_at,
    }
}

/// A long random topic: "opnterm-" and 24 letters and digits.
#[uniffi::export]
pub fn new_push_topic() -> String {
    const ABC: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 24];
    let _ = getrandom::fill(&mut bytes);
    let tail: String = bytes
        .iter()
        .map(|b| ABC[*b as usize % ABC.len()] as char)
        .collect();
    format!("opnterm-{tail}")
}

/// The kinds a user can choose, in the order Settings lists them.
#[uniffi::export]
pub fn push_kinds() -> Vec<PushKind> {
    CHOOSABLE
        .iter()
        .map(|k| PushKind {
            id: kind_id(*k),
            label: k.label().to_string(),
        })
        .collect()
}

fn choices(a: AccountId, server: &str, email: &str, s: &UserSettings) -> PushChoices {
    PushChoices {
        account_id: a.0.to_string(),
        server: server.to_string(),
        email: email.to_string(),
        supported: true,
        error: None,
        push_on: s.push_on,
        ntfy_url: s.server_url.clone().unwrap_or_default(),
        needs_sign_in: s.protected,
        topic: s.topic.clone(),
        kinds: s.kinds.iter().map(|k| kind_id(*k)).collect(),
        private_mode: s.private,
        unified_push: s.unified_push.is_some(),
    }
}

impl Core {
    fn inboxes(&self) -> std::sync::MutexGuard<'_, Inboxes> {
        self.inboxes.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notices_dir(&self) -> PathBuf {
        self.runs_state().dir().to_path_buf()
    }

    fn host_names(&self, a: AccountId) -> Vec<(Uuid, String)> {
        let data = self.data();
        data.workspaces_of(a)
            .into_iter()
            .filter_map(|ws| data.snapshot(ws))
            .flat_map(|s| s.hosts.iter().map(|h| (h.id.0, h.name.clone())))
            .collect()
    }

    /// Account `a`'s notices round, after its sync round: reads what is
    /// new and keeps what to show. Call with the server work lock held.
    pub(crate) fn notices_round(&self, a: AccountId) {
        let dir = self.notices_dir();
        let after = {
            let mut i = self.inboxes();
            let acc = i.account(&dir, a);
            if acc.unsupported {
                return;
            }
            acc.inbox.after()
        };
        let Some((client, shared)) = self.live_session(a) else {
            return;
        };
        let r = self.runtime.block_on(async {
            tokio::time::timeout(CALL, wire::notices(&client, &shared, after)).await
        });
        self.settle(a, &shared);
        let new = match r {
            Ok(Ok(new)) => new,
            Ok(Err(e)) if e.code() == Some(ErrorCode::NotFound) => {
                self.inboxes().account(&dir, a).unsupported = true;
                return;
            }
            _ => return,
        };
        let names = self.host_names(a);
        let mut i = self.inboxes();
        let unified = i.unified(&dir).contains(&a);
        let acc = i.account(&dir, a);
        let shown = acc.inbox.take(new);
        let read_at = acc.inbox.read_at;
        if !unified {
            // Approval notices show from the approvals round instead (#110),
            // with Approve and Deny.
            let items: Vec<NoticeItem> = shown
                .iter()
                .filter(|n| !matches!(n.kind, Kind::ApprovalRequest | Kind::ApprovalResult))
                .map(|n| item(a, n, &names, read_at))
                .collect();
            i.pending.extend(items);
        }
        i.save(&dir, a);
    }

    /// Runs `call` with account `a`'s live session (holding the server
    /// work lock), within [`CALL`].
    pub(crate) fn with_session<R>(
        &self,
        a: AccountId,
        call: impl AsyncFnOnce(
            &opnterm_sync::ServerClient<opnterm_sync::HttpTransport>,
            &opnterm_sync::SharedSession,
        ) -> Result<R, SyncError>,
    ) -> Result<R, SyncError> {
        let _work = self.server_work();
        let (client, shared) = self.live_session(a).ok_or(SyncError::SignedOut)?;
        let r = self.runtime.block_on(async {
            tokio::time::timeout(CALL, call(&client, &shared))
                .await
                .unwrap_or_else(|_| Err(SyncError::Network("timed out".into())))
        });
        self.settle(a, &shared);
        r
    }

    /// Account `a` pushes to this phone through UnifiedPush.
    pub(crate) fn pushes_through_unified(&self, a: AccountId) -> bool {
        let dir = self.notices_dir();
        self.inboxes().unified(&dir).contains(&a)
    }

    fn account_row(&self, a: AccountId) -> Result<(String, String), MobileError> {
        self.data()
            .account(a)
            .map(|r| (r.url.clone(), r.email.clone()))
            .ok_or(MobileError::NotFound)
    }

    fn not_supported(e: &SyncError) -> bool {
        e.code() == Some(ErrorCode::NotFound)
    }
}

fn sync_error(e: SyncError) -> MobileError {
    if e.code() == Some(ErrorCode::NotFound) {
        return MobileError::Invalid("This server does not have notifications yet.".into());
    }
    MobileError::Invalid(e.user_message())
}

/// A notice pushed to the phone through UnifiedPush, ready to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PushedNotice {
    pub title: String,
    /// Where tapping it goes (only opnterm:// links).
    pub link: Option<String>,
}

/// Reads a pushed message; `host` finds a host's (address, name) by id.
fn pushed(body: &[u8], host: impl Fn(Uuid) -> Option<(String, String)>) -> PushedNotice {
    // What the server posts: {title, kind?, link?, host_id?}.
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let title = text("title").filter(|t| !t.trim().is_empty());
    let link = text("link");
    let host_id = text("host_id").and_then(|h| Uuid::parse_str(&h).ok());
    let Some(title) = title else {
        return PushedNotice {
            title: opnterm_proto::notify::PRIVATE_TITLE.to_string(),
            link: Some(opnterm_proto::notify::link::NOTICES.to_string()),
        };
    };
    let found = host_id.and_then(&host);
    let n = Notice {
        id: Uuid::nil(),
        at: 0,
        kind: Kind::Other,
        title: opnterm_sync::server_text(&title),
        host: found.as_ref().map(|(addr, _)| addr.clone()),
        host_id,
        link: None,
    };
    PushedNotice {
        title: wire::title(&n, found.as_ref().map(|(_, name)| name.as_str())),
        link: link.filter(|l| l.starts_with("opnterm://")),
    }
}

#[uniffi::export]
impl Core {
    /// A message pushed through UnifiedPush (the raw bytes the connector
    /// gives): its title, with the phone's own name for the host when the
    /// vault is unlocked, and its link.
    pub fn pushed_notice(&self, body: Vec<u8>) -> PushedNotice {
        let data = self.data();
        let accounts: Vec<AccountId> = data.accounts().iter().map(|r| r.id).collect();
        pushed(&body, |id| {
            accounts
                .iter()
                .flat_map(|a| data.workspaces_of(*a))
                .filter_map(|ws| data.snapshot(ws))
                .flat_map(|s| s.hosts.iter())
                .find(|h| h.id.0 == id)
                .map(|h| (h.address.clone(), h.name.clone()))
        })
    }

    /// The push choices of each linked server account (a section each in
    /// Settings > Notifications). Asks each signed-in server: blocks, call
    /// it off the main thread.
    pub fn push_choices(&self) -> Vec<PushChoices> {
        let accounts: Vec<(AccountId, String, String)> = self
            .data()
            .accounts()
            .iter()
            .map(|r| (r.id, r.url.clone(), r.email.clone()))
            .collect();
        accounts
            .into_iter()
            .map(|(a, server, email)| {
                let failed = |error: String, supported: bool| PushChoices {
                    account_id: a.0.to_string(),
                    server: server.clone(),
                    email: email.clone(),
                    supported,
                    error: Some(error),
                    push_on: false,
                    ntfy_url: String::new(),
                    needs_sign_in: false,
                    topic: String::new(),
                    kinds: Vec::new(),
                    private_mode: false,
                    unified_push: false,
                };
                match self.with_session(a, async |c, s| wire::settings(c, s).await) {
                    Ok(s) => choices(a, &server, &email, &s),
                    Err(e) if Self::not_supported(&e) => {
                        failed("This server does not have notifications yet.".into(), false)
                    }
                    Err(SyncError::SignedOut) => failed(
                        "Sign in to this server (Servers) to set its notifications.".into(),
                        true,
                    ),
                    Err(e) => failed(e.user_message(), true),
                }
            })
            .collect()
    }

    /// Saves an account's topic, kinds (ids from [`push_kinds`]) and
    /// privacy. Leaves its UnifiedPush endpoint as it is.
    pub fn save_push_choices(
        &self,
        account_id: String,
        topic: String,
        kinds: Vec<String>,
        private_mode: bool,
    ) -> Result<PushChoices, MobileError> {
        let a = AccountId(parse_id(&account_id)?);
        let (server, email) = self.account_row(a)?;
        let topic = topic.trim().to_string();
        if !opnterm_proto::notify::topic_ok(&topic) {
            return Err(MobileError::Invalid(
                "A topic is 12 to 64 letters, digits, - or _.".into(),
            ));
        }
        let want = UserSettings {
            topic,
            kinds: kinds.iter().filter_map(|k| kind_of(k)).collect(),
            private: private_mode,
            push_on: false,
            server_url: None,
            protected: false,
            unified_push: None,
        };
        let s = self
            .with_session(a, async |c, s| wire::save_settings(c, s, &want).await)
            .map_err(sync_error)?;
        Ok(choices(a, &server, &email, &s))
    }

    /// Sends a test notification from this account's server; the answer
    /// is a sentence to show ("Sent." or why not).
    pub fn send_test_push(&self, account_id: String) -> Result<String, MobileError> {
        let a = AccountId(parse_id(&account_id)?);
        let r = self
            .with_session(a, async |c, s| wire::test(c, s).await)
            .map_err(sync_error)?;
        Ok(match (r.pushed, r.error) {
            (true, _) => "Sent. It should show on your phone in a moment.".into(),
            (false, Some(e)) => e,
            (false, None) => "It was not sent.".into(),
        })
    }

    /// Registers this phone's UnifiedPush endpoint with account
    /// `account_id`'s server, or removes it with `""`. The server takes
    /// only an endpoint on its own ntfy server.
    pub fn set_unified_push(
        &self,
        account_id: String,
        endpoint: String,
    ) -> Result<(), MobileError> {
        let a = AccountId(parse_id(&account_id)?);
        let current = self
            .with_session(a, async |c, s| wire::settings(c, s).await)
            .map_err(sync_error)?;
        let ntfy = current.server_url.clone().unwrap_or_default();
        let mut want = current;
        want.unified_push = Some(endpoint.clone());
        let r = self.with_session(a, async |c, s| wire::save_settings(c, s, &want).await);
        match r {
            Ok(_) => {}
            Err(e) if e.code() == Some(ErrorCode::BadRequest) => {
                return Err(MobileError::Invalid(format!(
                    "The ntfy app\u{2019}s default server must be {ntfy} (ntfy app > Settings > \
                     Default server)."
                )));
            }
            Err(e) => return Err(sync_error(e)),
        }
        let dir = self.notices_dir();
        let mut i = self.inboxes();
        if endpoint.is_empty() {
            i.unified(&dir).remove(&a);
        } else {
            i.unified(&dir).insert(a);
        }
        i.save_unified(&dir);
        Ok(())
    }

    /// Every account's notices, newest first.
    pub fn notices(&self) -> Vec<NoticeItem> {
        let dir = self.notices_dir();
        let accounts: Vec<AccountId> = self.data().accounts().iter().map(|r| r.id).collect();
        let mut out = Vec::new();
        for a in accounts {
            let names = self.host_names(a);
            let mut i = self.inboxes();
            let acc = i.account(&dir, a);
            let read_at = acc.inbox.read_at;
            out.extend(
                acc.inbox
                    .notices
                    .iter()
                    .map(|n| item(a, n, &names, read_at)),
            );
        }
        out.sort_by_key(|n| std::cmp::Reverse(n.at_ms));
        out
    }

    /// Notices not yet looked at, over every account.
    pub fn unread_notices(&self) -> u32 {
        let dir = self.notices_dir();
        let accounts: Vec<AccountId> = self.data().accounts().iter().map(|r| r.id).collect();
        let mut i = self.inboxes();
        accounts
            .into_iter()
            .map(|a| i.account(&dir, a).inbox.unread() as u32)
            .sum()
    }

    /// The list was looked at.
    pub fn mark_notices_read(&self) {
        let dir = self.notices_dir();
        let accounts: Vec<AccountId> = self.data().accounts().iter().map(|r| r.id).collect();
        let mut i = self.inboxes();
        for a in accounts {
            i.account(&dir, a).inbox.mark_read();
            i.save(&dir, a);
        }
    }

    /// New notices from the last sync rounds, oldest first, to show as
    /// Android notifications (each once). Accounts with UnifiedPush on are
    /// left out: theirs arrive by push.
    pub fn take_new_notices(&self) -> Vec<NoticeItem> {
        std::mem::take(&mut self.inboxes().pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(at: i64, host: Option<Uuid>) -> Notice {
        Notice {
            id: Uuid::new_v4(),
            at,
            kind: Kind::HostAlert,
            title: "10.0.0.5 needs attention: it is down".into(),
            host: Some("10.0.0.5".into()),
            host_id: host,
            link: host.map(opnterm_proto::notify::link::host),
        }
    }

    #[test]
    fn topics_are_long_and_random() {
        let (a, b) = (new_push_topic(), new_push_topic());
        assert!(a.starts_with("opnterm-") && a.len() == 32, "{a}");
        assert!(opnterm_proto::notify::topic_ok(&a));
        assert_ne!(a, b);
    }

    #[test]
    fn kinds_match_the_servers() {
        let k = push_kinds();
        assert_eq!(k.len(), CHOOSABLE.len());
        assert_eq!(k[0].id, "host_alert");
        assert_eq!(k[0].label, "Host alerts");
        assert_eq!(kind_of("sign_in"), Some(Kind::SignIn));
        assert_eq!(kind_of("test"), None, "not choosable");
        assert_eq!(kind_of("weather"), None);
    }

    #[test]
    fn items_use_the_phones_host_name() {
        let a = AccountId(Uuid::new_v4());
        let h = Uuid::new_v4();
        let names = vec![(h, "web-1".to_string())];
        let i = item(a, &notice(50, Some(h)), &names, 10);
        assert_eq!(i.title, "web-1 needs attention: it is down");
        assert_eq!(i.kind, "host_alert");
        assert_eq!(
            i.link.as_deref(),
            Some(format!("opnterm://host/{h}").as_str())
        );
        assert!(i.unread);
        let i = item(a, &notice(5, None), &names, 10);
        assert!(i.title.starts_with("10.0.0.5"));
        assert!(!i.unread);
    }

    #[test]
    fn pushed_messages_use_the_phones_host_name() {
        let h = Uuid::new_v4();
        let body = format!(
            r#"{{"title":"10.0.0.5 needs attention: it is down","kind":"host_alert","link":"opnterm://host/{h}","host_id":"{h}"}}"#
        );
        let n = pushed(body.as_bytes(), |id| {
            (id == h).then(|| ("10.0.0.5".to_string(), "web-1".to_string()))
        });
        assert_eq!(n.title, "web-1 needs attention: it is down");
        assert_eq!(n.link, Some(format!("opnterm://host/{h}")));
        // Not found (or locked): the server's words.
        let n = pushed(body.as_bytes(), |_| None);
        assert!(n.title.starts_with("10.0.0.5"));
        // Private, or garbled.
        let n = pushed(
            br#"{"title":"Something needs your attention in OpnTerm","link":"opnterm://notices"}"#,
            |_| None,
        );
        assert_eq!(n.link.as_deref(), Some("opnterm://notices"));
        let n = pushed(b"\x00junk", |_| None);
        assert_eq!(n.title, opnterm_proto::notify::PRIVATE_TITLE);
        let n = pushed(br#"{"title":"Hi","link":"https://evil.example"}"#, |_| None);
        assert_eq!(n.link, None);
    }

    #[test]
    fn inboxes_and_unified_push_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let a = AccountId(Uuid::new_v4());
        let mut i = Inboxes::default();
        let acc = i.account(dir.path(), a);
        acc.inbox.take(vec![notice(10, None)]);
        i.save(dir.path(), a);
        i.unified(dir.path()).insert(a);
        i.save_unified(dir.path());

        let mut again = Inboxes::default();
        assert_eq!(again.account(dir.path(), a).inbox.notices.len(), 1);
        assert!(again.unified(dir.path()).contains(&a));
    }
}
