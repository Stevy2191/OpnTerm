// SPDX-License-Identifier: GPL-3.0-or-later
//! Notifications (#111): what the server tells a user about, kept in a
//! short per-user log the apps read, and pushed through ntfy when an admin
//! turned that on and the user wants that kind.
//!
//! A notice carries only a short title, the kind, the host's name and a
//! link into the app: never output, commands or credentials. In privacy
//! mode the push says only [`PRIVATE_TITLE`] (the log still has the
//! title, for the user's own apps).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Days a notice stays in the log.
pub const KEEP_DAYS: i64 = 30;
/// The most notices kept per user; past it the oldest go.
pub const MAX_PER_USER: u64 = 200;
/// The most notices in one page of the log.
pub const PAGE_MAX: usize = 200;
/// A notice's title is cut to this many characters.
pub const MAX_TITLE: usize = 120;
/// A topic is at most this long, from [`topic_ok`]'s characters.
pub const MAX_TOPIC: usize = 64;
/// The shortest topic a user may pick (an easy one is easy to guess).
pub const MIN_TOPIC: usize = 12;
/// The push text in privacy mode.
pub const PRIVATE_TITLE: &str = "Something needs your attention in OpnTerm";

/// What a notice is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A host the server monitors needs attention (down, disk, ...).
    HostAlert,
    /// It is fine again.
    HostOk,
    /// A scheduled snippet's run failed.
    ScheduleFailed,
    /// A new sign-in to the account.
    SignIn,
    /// Two-factor turned on, off or reset.
    TwoFactor,
    /// A passkey or a device that unlocks the vault added or removed.
    Device,
    /// The master password changed.
    Password,
    /// Someone asks for approval (#110).
    ApprovalRequest,
    /// An approval asked for was given or refused (#110).
    ApprovalResult,
    /// An invitation to a shared workspace, or a change to the caller's
    /// place in one (#131).
    Sharing,
    /// "Send test notification".
    Test,
    /// A kind a newer server sends.
    #[serde(other)]
    Other,
}

/// The kinds a user can choose, in the order settings list them.
pub const CHOOSABLE: [Kind; 10] = [
    Kind::HostAlert,
    Kind::HostOk,
    Kind::ScheduleFailed,
    Kind::SignIn,
    Kind::TwoFactor,
    Kind::Device,
    Kind::Password,
    Kind::ApprovalRequest,
    Kind::ApprovalResult,
    Kind::Sharing,
];

impl Kind {
    /// The setting's name ("Host alerts").
    pub fn label(self) -> &'static str {
        match self {
            Kind::HostAlert => "Host alerts",
            Kind::HostOk => "Hosts back to normal",
            Kind::ScheduleFailed => "Scheduled snippet failures",
            Kind::SignIn => "New sign-ins",
            Kind::TwoFactor => "Two-factor changes",
            Kind::Device => "Passkeys and devices added or removed",
            Kind::Password => "Master password changed",
            Kind::ApprovalRequest => "Approval requests",
            Kind::ApprovalResult => "Approval results",
            Kind::Sharing => "Shared workspaces",
            Kind::Test => "Test",
            Kind::Other => "Other",
        }
    }

    /// ntfy's priority (1 to 5): alerts and approvals high.
    pub fn priority(self) -> u8 {
        match self {
            Kind::HostAlert | Kind::ApprovalRequest => 4,
            _ => 3,
        }
    }

    /// ntfy's tags (emoji short codes shown with the notification).
    pub fn tags(self) -> &'static str {
        match self {
            Kind::HostAlert => "warning",
            Kind::HostOk => "white_check_mark",
            Kind::ScheduleFailed => "x",
            Kind::SignIn | Kind::TwoFactor | Kind::Device | Kind::Password => "lock",
            Kind::ApprovalRequest | Kind::ApprovalResult => "raised_hand",
            Kind::Sharing => "busts_in_silhouette",
            Kind::Test | Kind::Other => "bell",
        }
    }

    /// On for a user who has not chosen.
    pub fn on_by_default(self) -> bool {
        !matches!(self, Kind::HostOk)
    }
}

/// One notice in a user's log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub id: Uuid,
    /// When, in Unix milliseconds.
    pub at: i64,
    pub kind: Kind,
    pub title: String,
    /// The host it is about, as the server knows it (its address). The
    /// apps show their own name for `host_id` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<Uuid>,
    /// Where tapping it goes in the app ([`link`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// `GET /v1/notices?after=<ms>`: newest first, those at or after `after`
/// (all kept ones without it), at most [`PAGE_MAX`]. The apps skip ids
/// they already have.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeList {
    pub notices: Vec<Notice>,
}

/// A user's own choices: `GET`/`PUT /v1/notify/settings`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSettings {
    /// The ntfy topic their notices go to. The server makes a long random
    /// one the first time.
    pub topic: String,
    /// The kinds they get (pushed; the log keeps every kind).
    pub kinds: Vec<Kind>,
    /// Push only [`PRIVATE_TITLE`].
    pub private: bool,
    /// The admin turned push on (read only: ignored in a `PUT`).
    #[serde(default)]
    pub push_on: bool,
    /// The ntfy server, to subscribe to (read only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_url: Option<String>,
    /// The ntfy server needs a token or password to read too, so the ntfy
    /// app needs it to subscribe (read only).
    #[serde(default)]
    pub protected: bool,
    /// The phone's UnifiedPush endpoint, when it registered one. In a
    /// `PUT`, `None` leaves it as it is and `Some("")` removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unified_push: Option<String>,
}

/// How the server signs in to a protected ntfy server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NtfyAuth {
    #[default]
    None,
    /// An access token (`tk_...`).
    Token,
    /// A user name and password.
    Password { user: String },
}

/// The admin's push settings: `GET`/`PUT /v1/admin/push`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushSettings {
    pub on: bool,
    /// `https://ntfy.sh` or a self-hosted one.
    pub url: String,
    #[serde(default)]
    pub auth: NtfyAuth,
    /// A token or password is saved (it is never sent back).
    #[serde(default)]
    pub has_secret: bool,
    /// In a `PUT`: the new token or password; `None` keeps the saved one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

/// The ntfy server used until an admin picks one.
pub const DEFAULT_URL: &str = "https://ntfy.sh";

/// Result of "Send test notification".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResult {
    /// Sent to ntfy (and to the UnifiedPush endpoint, when there is one).
    pub pushed: bool,
    /// Why not, in a plain sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Characters a topic may have (ntfy's: letters, digits, `-` and `_`).
pub fn topic_ok(t: &str) -> bool {
    (MIN_TOPIC..=MAX_TOPIC).contains(&t.len())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A URL an admin may give for the ntfy server: `https://`, or `http://`
/// (a server on the same network), without a path's topic, query or
/// credentials.
pub fn url_ok(u: &str) -> bool {
    let rest = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("http://"));
    let Some(rest) = rest else { return false };
    let host = rest.trim_end_matches('/');
    !host.is_empty()
        && u.len() <= 200
        && !host.contains(['@', '?', '#', ' '])
        && !host.chars().any(char::is_control)
}

/// Deep links into the apps.
pub mod link {
    use uuid::Uuid;

    pub fn host(id: Uuid) -> String {
        format!("opnterm://host/{id}")
    }
    pub const RUNS: &str = "opnterm://runs";
    pub const ACCOUNT: &str = "opnterm://account";
    pub const NOTICES: &str = "opnterm://notices";
    pub const APPROVALS: &str = "opnterm://approvals";
    pub const SHARED: &str = "opnterm://shared";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_read_back_and_unknown_is_other() {
        let k: Kind = serde_json::from_str("\"host_alert\"").unwrap();
        assert_eq!(k, Kind::HostAlert);
        let k: Kind = serde_json::from_str("\"weather\"").unwrap();
        assert_eq!(k, Kind::Other);
    }

    #[test]
    fn topics_and_urls() {
        assert!(topic_ok("opnterm-abcdefgh_1234"));
        assert!(!topic_ok("short"));
        assert!(!topic_ok("has space in it here"));
        assert!(!topic_ok("slash/in/the/topic/name"));
        assert!(url_ok("https://ntfy.sh"));
        assert!(url_ok("http://ntfy.lan:8080/"));
        assert!(!url_ok("ftp://ntfy.sh"));
        assert!(!url_ok("https://user:pw@ntfy.sh"));
        assert!(!url_ok("https://"));
    }
}
