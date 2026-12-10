// SPDX-License-Identifier: GPL-3.0-or-later
//! Approvals (#110): rules that hold actions until a person says yes.
//!
//! - **Rules** are kept on the server in plain text: the kinds of action, the
//!   hosts (all, a tag, a folder or a workspace), who they apply to and who may
//!   approve. Server rules are set by admins; anyone may add personal rules
//!   for themselves. The apps check them, since only they know each host's
//!   tags, folder and workspace; the server checks them only for what it runs
//!   itself (scheduled snippets, server tunnels, server sessions), going by
//!   the rules the apps said hold each kept host ([`HeldBy`]).
//! - A **request** says what would run in `sealed`, which the server cannot
//!   open: the details are sealed under a random request key, and that key is
//!   sealed with the account key for the asker's own devices (`own`) and to
//!   each approver's identity public key (`boxes`). The server sees who asked,
//!   from which sign-in, the rule, the kind of action, the times, the votes
//!   and how it ended.
//! - A **vote** is Approve or Deny with an optional short reason (in plain
//!   text: the server keeps it).

use crate::B64;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Most rules per owner (the server's, or each person's).
pub const MAX_RULES: usize = 100;
/// A rule's name is at most this many characters.
pub const MAX_NAME: usize = 80;
/// A tag in a rule is at most this many characters.
pub const MAX_TAG: usize = 64;
/// A vote's reason is at most this many characters.
pub const MAX_REASON: usize = 300;
/// Most approvals a rule may ask for.
pub const MAX_COUNT: u8 = 10;
/// Most people a rule may list (who it applies to, who approves).
pub const MAX_PEOPLE: usize = 100;
/// How long a request may wait, in seconds: a minute to a week.
pub const MIN_WAIT: i64 = 60;
pub const MAX_WAIT: i64 = 7 * 24 * 60 * 60;
/// The wait a new rule starts with: an hour.
pub const DEFAULT_WAIT: i64 = 60 * 60;
/// The sealed details of a request are at most this many bytes (a snippet's
/// full text fits).
pub const MAX_SEALED: usize = 256 * 1024;
/// Most waiting requests per person at once.
pub const MAX_WAITING: usize = 50;
/// The most requests in one page of the list.
pub const PAGE_MAX: usize = 200;
/// Days an ended request stays listed (it shows in Run history).
pub const KEEP_DAYS: i64 = 90;

/// What kind of action a rule holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// Running a snippet or a script on hosts.
    Snippet,
    /// Docker actions (#106).
    Docker,
    /// Service actions (#107).
    Service,
    /// Starting a tunnel: a device's port forwards, or changing a kept
    /// host's tunnels on the server.
    Tunnel,
    /// A scheduled snippet's run on the server.
    Schedule,
    /// Opening a terminal (on the device, or a server session).
    Terminal,
    /// Opening Files (SFTP).
    Files,
    /// A kind a newer app or server wrote.
    #[serde(other)]
    Other,
}

impl ActionKind {
    /// The kinds a rule may hold, in the order the apps list them.
    pub const ALL: [ActionKind; 7] = [
        ActionKind::Snippet,
        ActionKind::Docker,
        ActionKind::Service,
        ActionKind::Tunnel,
        ActionKind::Schedule,
        ActionKind::Terminal,
        ActionKind::Files,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ActionKind::Snippet => "Running a snippet or script",
            ActionKind::Docker => "Docker actions",
            ActionKind::Service => "Service actions",
            ActionKind::Tunnel => "Starting a tunnel",
            ActionKind::Schedule => "Scheduled snippets",
            ActionKind::Terminal => "Opening a terminal",
            ActionKind::Files => "Opening Files",
            ActionKind::Other => "Other",
        }
    }

    /// Short, for a request's line: "Snippet".
    pub fn short(self) -> &'static str {
        match self {
            ActionKind::Snippet => "Snippet",
            ActionKind::Docker => "Docker",
            ActionKind::Service => "Service",
            ActionKind::Tunnel => "Tunnel",
            ActionKind::Schedule => "Scheduled snippet",
            ActionKind::Terminal => "Terminal",
            ActionKind::Files => "Files",
            ActionKind::Other => "Action",
        }
    }
}

/// Which hosts a rule holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum Scope {
    All,
    /// Hosts with this tag (#103), compared without case.
    Tag {
        tag: String,
    },
    /// Hosts in this folder or one inside it (personal rules only: folder
    /// ids are per vault).
    Folder {
        folder: Uuid,
    },
    /// Hosts in this workspace (personal rules only).
    Workspace {
        workspace: Uuid,
    },
    /// A scope a newer app wrote: it holds nothing until understood.
    #[serde(other)]
    Other,
}

/// Who may approve a rule's requests.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approvers {
    /// Every admin of the server.
    #[serde(default)]
    pub admins: bool,
    /// These people (server rules only; a personal rule may name only its
    /// owner, approving from another device).
    #[serde(default)]
    pub people: Vec<Uuid>,
}

/// A rule. `owner` is `None` for a server rule (admins set it) and the
/// person's id for a personal one (it applies to them only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: Uuid,
    pub name: String,
    pub on: bool,
    /// Its place in the list (the server sets it; lower first).
    #[serde(default)]
    pub order: i64,
    #[serde(default)]
    pub owner: Option<Uuid>,
    pub kinds: Vec<ActionKind>,
    /// Only the risky actions of those kinds: stop, restart, remove,
    /// disable (and the like). Snippets, tunnels, terminals and Files have
    /// no safe ones: a risky-only rule still holds them.
    #[serde(default)]
    pub risky_only: bool,
    pub scope: Scope,
    /// Who it applies to; empty is everyone (server rules). A personal rule
    /// applies to its owner whatever this says.
    #[serde(default)]
    pub applies_to: Vec<Uuid>,
    pub approvers: Approvers,
    /// How many approvals are needed (1 to [`MAX_COUNT`]).
    pub count: u8,
    /// The person who asked may approve their own request.
    #[serde(default)]
    pub self_ok: bool,
    /// An approval must come from another sign-in than the one that asked
    /// (run from the computer, approve on the phone).
    #[serde(default)]
    pub other_device: bool,
    /// How long a request waits before it expires, in seconds.
    pub wait_secs: i64,
}

impl Rule {
    pub fn is_server(&self) -> bool {
        self.owner.is_none()
    }
}

/// `GET /v1/approvals/rules`: the server's rules and the caller's own, in
/// order. `admin` says whether the caller may change the server's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleList {
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub admin: bool,
}

/// `PUT /v1/approvals/rules/order`: the ids of the server's rules (admins)
/// or the caller's own, in their new order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleOrder {
    pub ids: Vec<Uuid>,
}

/// An account's identity: an X25519 key pair whose private half is sealed
/// by the account key. Requests are sealed to the public half.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub public_key: B64,
    pub sealed: B64,
}

/// `GET /v1/identity`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityState {
    #[serde(default)]
    pub identity: Option<Identity>,
}

/// A person, for picking approvers and sealing to them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: Uuid,
    pub email: String,
    #[serde(default)]
    pub admin: bool,
    /// Their identity's public key; `None` until one of their devices made
    /// it (they cannot approve until then).
    #[serde(default)]
    pub public_key: Option<B64>,
}

/// `GET /v1/approvals/people` (admins: everyone) and
/// `GET /v1/approvals/rules/{id}/approvers` (whoever the rule applies to:
/// who may approve it, to seal the request to).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct People {
    pub people: Vec<Person>,
}

/// The request key sealed to one person's identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBox {
    pub user: Uuid,
    pub key: B64,
}

/// `POST /v1/approvals/requests`: an action a rule held. The id is made by
/// the device (the details are bound to it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewRequest {
    pub id: Uuid,
    pub rule: Uuid,
    pub kind: ActionKind,
    #[serde(default)]
    pub risky: bool,
    /// The host, by the vault's id (the server matches it to a kept host).
    #[serde(default)]
    pub host: Option<Uuid>,
    /// The details, sealed under the request key.
    pub sealed: B64,
    /// The request key sealed with the account key.
    pub own: B64,
    /// The request key sealed to each approver.
    pub boxes: Vec<KeyBox>,
}

/// How a request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Waiting,
    /// Approved: the asker's device (or the server) may run it now.
    Approved,
    Denied,
    Expired,
    Cancelled,
    /// It ran, and the asker reported how it went.
    Done,
    Failed,
    #[serde(other)]
    Other,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Waiting => "Waiting for approval",
            State::Approved => "Approved",
            State::Denied => "Denied",
            State::Expired => "Expired",
            State::Cancelled => "Cancelled",
            State::Done => "Done",
            State::Failed => "Failed",
            State::Other => "Unknown",
        }
    }

    /// It will not change again.
    pub fn over(self) -> bool {
        !matches!(self, State::Waiting | State::Approved)
    }

    /// A colour role for the apps: "ok", "bad", "busy" or "muted".
    pub fn tone(self) -> &'static str {
        match self {
            State::Approved | State::Done => "ok",
            State::Denied | State::Failed => "bad",
            State::Waiting => "busy",
            _ => "muted",
        }
    }
}

/// One person's answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vote {
    pub by: Uuid,
    pub email: String,
    /// The device name of the sign-in it came from.
    pub from: String,
    pub yes: bool,
    #[serde(default)]
    pub reason: Option<String>,
    /// Unix milliseconds.
    pub at: i64,
}

/// A request, as one person sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: Uuid,
    pub rule: Uuid,
    /// The rule's name when it was asked.
    pub rule_name: String,
    pub asked_by: Uuid,
    pub asked_email: String,
    /// The device name of the sign-in that asked ("Server" for a scheduled
    /// run the server held).
    pub asked_from: String,
    /// The caller is that same sign-in.
    #[serde(default)]
    pub from_here: bool,
    /// Unix milliseconds.
    pub asked_at: i64,
    pub expires_at: i64,
    pub kind: ActionKind,
    #[serde(default)]
    pub risky: bool,
    #[serde(default)]
    pub host: Option<Uuid>,
    pub sealed: B64,
    /// The request key sealed with the account key (the asker's own
    /// devices only).
    #[serde(default)]
    pub own: Option<B64>,
    /// The request key sealed to the caller's identity, when there is one.
    #[serde(default)]
    pub boxed: Option<B64>,
    pub votes: Vec<Vote>,
    /// Approvals needed.
    pub count: u8,
    pub state: State,
    /// When it last changed (Unix milliseconds): the list's cursor.
    pub updated: i64,
    /// The caller may still vote on it.
    #[serde(default)]
    pub can_vote: bool,
    /// The server made it, for something it runs itself (a scheduled run):
    /// it runs on the server once approved.
    #[serde(default)]
    pub by_server: bool,
}

/// `GET /v1/approvals/requests?after=`: the caller's own requests and those
/// they may approve, changed at or after `after` (Unix ms), oldest change
/// first. `waiting` counts those waiting for the caller's vote.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestList {
    pub requests: Vec<Request>,
    #[serde(default)]
    pub waiting: u32,
    /// More changed than fit: ask again after the last one.
    #[serde(default)]
    pub more: bool,
}

/// The query of [`RequestList`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestQuery {
    #[serde(default)]
    pub after: Option<i64>,
}

/// `POST /v1/approvals/requests/{id}/vote`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoteRequest {
    pub yes: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// `POST /v1/approvals/requests/{id}/done`: how the approved action went
/// (the asker's device).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoneRequest {
    pub ok: bool,
}

/// `PUT /v1/approvals/held/{host}`: the rules that hold a kept host (level 2),
/// as the asker's apps matched them, so the server can hold what it runs on
/// it. Rules with scope All need not be listed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldBy {
    pub rules: Vec<Uuid>,
}

/// What a server-held request's details are, when the server made them (a
/// scheduled run): the apps read this from the opened `sealed`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerDetails {
    pub schedule: Uuid,
    pub name: String,
    pub body: String,
    pub host: Uuid,
    pub address: String,
}

/// One line of the approvals log: a rule added, changed, removed or
/// reordered (`GET /v1/admin/approvals/log`, admins). Names and ids only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Unix milliseconds.
    pub at: i64,
    pub user: Uuid,
    pub email: String,
    pub event: String,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Log {
    pub entries: Vec<LogEntry>,
}

/// Whether `tag` is a tag a rule may name.
pub fn tag_ok(tag: &str) -> bool {
    let t = tag.trim();
    !t.is_empty() && t.chars().count() <= MAX_TAG && !t.chars().any(char::is_control)
}

/// Checks a rule as a person sent it: what the server refuses. `Err` says
/// why, for the person.
pub fn check_rule(rule: &Rule) -> Result<(), &'static str> {
    let name = rule.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err("a rule needs a name of at most 80 characters");
    }
    if rule.kinds.is_empty() || rule.kinds.contains(&ActionKind::Other) {
        return Err("a rule must hold at least one kind of action");
    }
    if !(1..=MAX_COUNT).contains(&rule.count) {
        return Err("a rule needs 1 to 10 approvals");
    }
    if !(MIN_WAIT..=MAX_WAIT).contains(&rule.wait_secs) {
        return Err("a request may wait a minute to a week");
    }
    if rule.applies_to.len() > MAX_PEOPLE || rule.approvers.people.len() > MAX_PEOPLE {
        return Err("a rule may name at most 100 people");
    }
    match &rule.scope {
        Scope::All => {}
        Scope::Tag { tag } if tag_ok(tag) => {}
        Scope::Tag { .. } => return Err("the tag is empty or too long"),
        Scope::Folder { .. } | Scope::Workspace { .. } if rule.is_server() => {
            return Err("only a personal rule may hold a folder or a workspace");
        }
        Scope::Folder { .. } | Scope::Workspace { .. } => {}
        Scope::Other => return Err("this app does not know that kind of hosts"),
    }
    if !rule.approvers.admins && rule.approvers.people.is_empty() {
        return Err("a rule needs someone who may approve");
    }
    if let Some(owner) = rule.owner {
        if rule.approvers.people.iter().any(|p| *p != owner) {
            return Err("a personal rule may name only you or the admins as approvers");
        }
        // The owner may approve their own (by name, or as an admin when the
        // admins approve) only from another device.
        let owner_approves = rule.approvers.people.contains(&owner) || rule.approvers.admins;
        if owner_approves && rule.self_ok && !rule.other_device {
            return Err("to approve your own requests, turn on approving from another device");
        }
        if rule.approvers.people.contains(&owner) && !rule.self_ok {
            return Err("to approve your own requests, turn on approving your own");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule() -> Rule {
        Rule {
            id: Uuid::new_v4(),
            name: "Prod restarts".into(),
            on: true,
            order: 0,
            owner: None,
            kinds: vec![ActionKind::Service, ActionKind::Docker],
            risky_only: true,
            scope: Scope::Tag { tag: "prod".into() },
            applies_to: vec![],
            approvers: Approvers {
                admins: true,
                people: vec![],
            },
            count: 1,
            self_ok: false,
            other_device: false,
            wait_secs: DEFAULT_WAIT,
        }
    }

    #[test]
    fn unknown_kinds_scopes_and_states_read_as_other() {
        let k: ActionKind = serde_json::from_str("\"launch_rocket\"").unwrap();
        assert_eq!(k, ActionKind::Other);
        let s: Scope = serde_json::from_str(r#"{"on":"label","label":"x"}"#).unwrap();
        assert_eq!(s, Scope::Other);
        let s: State = serde_json::from_str("\"paused\"").unwrap();
        assert_eq!(s, State::Other);
        let s: Scope = serde_json::from_str(r#"{"on":"tag","tag":"prod"}"#).unwrap();
        assert_eq!(s, Scope::Tag { tag: "prod".into() });
    }

    #[test]
    fn rules_are_checked() {
        assert_eq!(check_rule(&rule()), Ok(()));
        let mut r = rule();
        r.name = " ".into();
        assert!(check_rule(&r).is_err());
        let mut r = rule();
        r.kinds.clear();
        assert!(check_rule(&r).is_err());
        let mut r = rule();
        r.count = 0;
        assert!(check_rule(&r).is_err());
        let mut r = rule();
        r.wait_secs = 10;
        assert!(check_rule(&r).is_err());
        let mut r = rule();
        r.scope = Scope::Folder {
            folder: Uuid::new_v4(),
        };
        assert!(check_rule(&r).is_err(), "server rules hold no folders");
        r.owner = Some(Uuid::new_v4());
        assert_eq!(check_rule(&r), Ok(()));
        let mut r = rule();
        r.approvers.admins = false;
        assert!(check_rule(&r).is_err(), "nobody may approve");
    }

    #[test]
    fn personal_rules_name_only_their_owner() {
        let me = Uuid::new_v4();
        let mut r = rule();
        r.owner = Some(me);
        r.approvers = Approvers {
            admins: false,
            people: vec![Uuid::new_v4()],
        };
        assert!(check_rule(&r).is_err());
        r.approvers.people = vec![me];
        assert!(check_rule(&r).is_err(), "own approval needs another device");
        r.self_ok = true;
        assert!(check_rule(&r).is_err(), "only from another device");
        r.other_device = true;
        assert_eq!(check_rule(&r), Ok(()));
        // An admin's personal rule approved by the admins: not on the same
        // device either.
        r.approvers = Approvers {
            admins: true,
            people: vec![],
        };
        r.other_device = false;
        assert!(check_rule(&r).is_err());
        r.self_ok = false;
        assert_eq!(check_rule(&r), Ok(()));
    }

    #[test]
    fn states() {
        assert!(!State::Waiting.over());
        assert!(!State::Approved.over());
        assert!(State::Done.over() && State::Expired.over());
    }
}
