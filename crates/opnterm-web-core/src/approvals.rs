// SPDX-License-Identifier: GPL-3.0-or-later
//! Approvals (#110) on the web page, the parts without the browser: which
//! rules hold an action, whether a held action may run, what is kept in
//! the browser, and the texts the page shows. As the desktop app does it.

use opnterm_core::approvals::{Action, HostPlace, folder_chain, holding, risky};
use opnterm_core::ids::HostId;
use opnterm_core::run_history::Again;
use opnterm_proto::B64;
use opnterm_proto::approvals::{
    ActionKind, Approvers, DEFAULT_WAIT, Request, Rule, RuleList, Scope, State,
};
use opnterm_sync::approvals::{ApprovalsInbox, KeyPins, KeyState};
use opnterm_vault::UnlockedVault;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::view::WorkspaceView;

/// The empty state of the Approvals lists.
pub const EMPTY_TEXT: &str = "Nothing is waiting. Actions a rule holds for approval show up here.";
/// A request whose details do not open here.
pub const UNREADABLE_TEXT: &str = "This request's details do not open on this device";
/// How many ended requests the Recent list shows.
pub const RECENT: usize = 20;
/// The waits a rule may pick, in seconds.
pub const WAITS: [(i64, &str); 5] = [
    (15 * 60, "15 min"),
    (60 * 60, "1 hour"),
    (4 * 60 * 60, "4 hours"),
    (24 * 60 * 60, "1 day"),
    (7 * 24 * 60 * 60, "1 week"),
];

/// What the page keeps in the browser (sealed with the account key): the
/// requests, and the last rules read, so that a page reloaded while the
/// server is out of reach still holds what they hold.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub inbox: ApprovalsInbox,
    #[serde(default)]
    pub rules: Option<RuleList>,
    /// The approvers' keys this browser pinned.
    #[serde(default)]
    pub pins: KeyPins,
}

impl Saved {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// A missing or damaged copy reads as empty.
    pub fn from_json(text: &str) -> Saved {
        serde_json::from_str(text).unwrap_or_default()
    }

    /// The copy sealed with the account key under `id`, as text to keep.
    pub fn seal(&self, vault: &UnlockedVault, id: Uuid) -> String {
        let sealed = vault.encrypt_item(id, 0, self.to_json().as_bytes());
        serde_json::to_string(&B64(sealed)).unwrap_or_default()
    }

    /// A copy [`Saved::seal`] made; one that does not open reads as empty.
    pub fn open(vault: &UnlockedVault, id: Uuid, text: &str) -> Saved {
        serde_json::from_str::<B64>(text)
            .ok()
            .and_then(|b| vault.decrypt_item(id, 0, &b.0).ok())
            .and_then(|p| String::from_utf8(p).ok())
            .map(|t| Saved::from_json(&t))
            .unwrap_or_default()
    }
}

/// What the Keys list says about one approver's key, and the button it
/// offers: `(text, warning, button)`.
pub fn key_text(
    state: &KeyState,
    email: &str,
    fingerprint: &str,
) -> (String, bool, Option<&'static str>) {
    match state {
        KeyState::New => ("Not used yet".into(), false, None),
        KeyState::Pinned { checked: false } => (
            "Seen on this device".into(),
            false,
            Some("Mark as compared"),
        ),
        KeyState::Pinned { checked: true } => ("Compared".into(), false, Some("Unmark")),
        KeyState::Changed { pinned } => (
            format!(
                "This key changed: it was {pinned}, the server now shows {fingerprint}. \
                 Compare with {email} before trusting it."
            ),
            true,
            Some("Trust the new key"),
        ),
        KeyState::NoKey => ("Has not set up approvals yet".into(), false, None),
    }
}

/// The rules the gate goes by: the fresh ones, else the last known ones
/// (a read failed: the server may be out of reach), else none (never
/// read, or a server without approvals: nothing is held).
pub fn rules_in_force<'a>(
    fresh: Option<&'a RuleList>,
    last: Option<&'a RuleList>,
    unsupported: bool,
) -> Option<&'a RuleList> {
    if unsupported {
        return None;
    }
    fresh.or(last)
}

/// Where host `host` sits in workspace `ws`, for the rules; `None` when it
/// is not one of its hosts (a quick connection: never held).
pub fn place(ws: &WorkspaceView, host: HostId) -> Option<HostPlace> {
    let h = ws.host(host)?;
    Some(HostPlace {
        tags: h.settings.about.tags.clone(),
        folders: folder_chain(&ws.folders, h.folder),
        workspace: Some(ws.id()),
    })
}

/// The rule holding an action of `kind` (doing `again`) on a host at
/// `place`, for person `me`.
pub fn held<'a>(
    rules: &'a [Rule],
    me: Uuid,
    kind: ActionKind,
    again: Option<&Again>,
    host: HostId,
    place: HostPlace,
) -> Option<&'a Rule> {
    let action = Action {
        kind,
        risky: risky(kind, again),
        host: Some(host),
        place,
    };
    holding(rules, &action, me)
}

/// How a held action's requests stand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Not all approved yet.
    Wait,
    /// Every request is approved: run it now.
    Run,
    /// One ended without approval: why.
    Stop(String),
}

/// Whether a held action may run, from its requests as read (`None`: not
/// listed yet).
pub fn verdict(reqs: &[Option<&Request>]) -> Verdict {
    for r in reqs.iter().flatten() {
        match r.state {
            State::Denied => {
                let why = r
                    .votes
                    .iter()
                    .find(|v| !v.yes)
                    .map(|v| match v.reason.as_deref().filter(|r| !r.is_empty()) {
                        Some(reason) => format!("denied by {}: {reason}", v.email),
                        None => format!("denied by {}", v.email),
                    })
                    .unwrap_or_else(|| "denied".into());
                return Verdict::Stop(why);
            }
            State::Expired => return Verdict::Stop("not approved in time".into()),
            State::Cancelled => return Verdict::Stop("cancelled".into()),
            State::Done | State::Failed | State::Other => {
                return Verdict::Stop("already used".into());
            }
            State::Waiting | State::Approved => {}
        }
    }
    if !reqs.is_empty()
        && reqs
            .iter()
            .all(|r| r.is_some_and(|r| r.state == State::Approved))
    {
        Verdict::Run
    } else {
        Verdict::Wait
    }
}

/// "in 40 min", for when a request expires.
pub fn expires_text(now_ms: i64, at_ms: i64) -> String {
    let s = (at_ms - now_ms) / 1000;
    match s {
        i64::MIN..=0 => "now".into(),
        1..60 => "in under a minute".into(),
        60..3600 => format!("in {} min", s / 60),
        3600..86_400 => format!("in {} h", s / 3600),
        _ => {
            let d = s / 86_400;
            format!("in {d} day{}", if d == 1 { "" } else { "s" })
        }
    }
}

/// "3 min ago", for when a request was asked.
pub fn ago_text(now_ms: i64, at_ms: i64) -> String {
    let s = ((now_ms - at_ms) / 1000).max(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        _ => {
            let d = s / 86_400;
            format!("{d} day{} ago", if d == 1 { "" } else { "s" })
        }
    }
}

/// One line about a rule: what it holds, where, and who approves.
pub fn rule_summary(r: &Rule, name: impl Fn(Uuid) -> String) -> String {
    let kinds: Vec<&str> = r.kinds.iter().map(|k| k.short()).collect();
    let mut s = kinds.join(", ");
    if r.risky_only {
        s.push_str(" (risky only)");
    }
    match &r.scope {
        Scope::All => s.push_str(" on all hosts"),
        Scope::Tag { tag } => s.push_str(&format!(" on hosts tagged {tag}")),
        Scope::Folder { .. } => s.push_str(" on hosts in a folder"),
        Scope::Workspace { .. } => s.push_str(" on hosts in a workspace"),
        Scope::Other => s.push_str(" on hosts this app does not know"),
    }
    let mut who: Vec<String> = Vec::new();
    if r.approvers.admins {
        who.push("the admins".into());
    }
    for p in &r.approvers.people {
        if Some(*p) == r.owner {
            who.push("you, from another device".into());
        } else {
            who.push(name(*p));
        }
    }
    s.push_str(&format!(
        "; {} approval{} from {}",
        r.count,
        if r.count == 1 { "" } else { "s" },
        who.join(" or ")
    ));
    s
}

/// A new rule: a server rule (`owner` `None`) approved by the admins, or a
/// personal one approved by its owner from another device.
pub fn blank_rule(owner: Option<Uuid>) -> Rule {
    Rule {
        id: Uuid::new_v4(),
        name: String::new(),
        on: true,
        order: 0,
        owner,
        kinds: vec![ActionKind::Snippet],
        risky_only: false,
        scope: Scope::All,
        applies_to: vec![],
        approvers: match owner {
            Some(me) => Approvers {
                admins: false,
                people: vec![me],
            },
            None => Approvers {
                admins: true,
                people: vec![],
            },
        },
        count: 1,
        self_ok: owner.is_some(),
        other_device: owner.is_some(),
        wait_secs: DEFAULT_WAIT,
    }
}

/// The ids of `rules` with the one at `i` moved by `step` (-1 up, 1 down);
/// `None` when it can't move.
pub fn moved(rules: &[Uuid], i: usize, step: i32) -> Option<Vec<Uuid>> {
    let j = i as i64 + i64::from(step);
    if j < 0 || j as usize >= rules.len() || i >= rules.len() {
        return None;
    }
    let mut v = rules.to_vec();
    v.swap(i, j as usize);
    Some(v)
}

/// A short, stable text of what each kept host's rules are, to tell
/// whether they changed since last sent.
pub fn held_signature(want: &[(HostId, Vec<Uuid>)]) -> String {
    let mut parts: Vec<String> = want.iter().map(|(h, r)| format!("{}:{r:?}", h.0)).collect();
    parts.sort();
    parts.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::approvals::{Vote, check_rule};

    fn req(state: State) -> Request {
        Request {
            id: Uuid::new_v4(),
            rule: Uuid::nil(),
            rule_name: "Prod".into(),
            asked_by: Uuid::nil(),
            asked_email: "a@x".into(),
            asked_from: "Web".into(),
            from_here: true,
            asked_at: 1,
            expires_at: 2,
            kind: ActionKind::Service,
            risky: true,
            host: None,
            sealed: B64(vec![]),
            own: None,
            boxed: None,
            votes: vec![],
            count: 1,
            state,
            updated: 1,
            can_vote: false,
            by_server: false,
        }
    }

    #[test]
    fn a_held_action_runs_once_every_request_is_approved() {
        let a = req(State::Approved);
        let w = req(State::Waiting);
        assert_eq!(verdict(&[Some(&a), Some(&w)]), Verdict::Wait);
        assert_eq!(verdict(&[Some(&a), None]), Verdict::Wait);
        assert_eq!(verdict(&[Some(&a), Some(&a)]), Verdict::Run);
        assert_eq!(verdict(&[]), Verdict::Wait);
    }

    #[test]
    fn one_denial_stops_it_and_says_why() {
        let mut d = req(State::Denied);
        d.votes.push(Vote {
            by: Uuid::nil(),
            email: "boss@x".into(),
            from: "Phone".into(),
            yes: false,
            reason: Some("not now".into()),
            at: 3,
        });
        assert_eq!(
            verdict(&[Some(&req(State::Approved)), Some(&d)]),
            Verdict::Stop("denied by boss@x: not now".into())
        );
        assert_eq!(
            verdict(&[Some(&req(State::Expired))]),
            Verdict::Stop("not approved in time".into())
        );
        assert_eq!(
            verdict(&[Some(&req(State::Done))]),
            Verdict::Stop("already used".into())
        );
    }

    #[test]
    fn the_last_known_rules_hold_when_a_read_fails() {
        let fresh = RuleList::default();
        let mut last = RuleList::default();
        last.rules.push(blank_rule(None));
        assert_eq!(
            rules_in_force(Some(&fresh), Some(&last), false),
            Some(&fresh)
        );
        assert_eq!(rules_in_force(None, Some(&last), false), Some(&last));
        assert_eq!(rules_in_force(None, None, false), None);
        assert_eq!(rules_in_force(Some(&fresh), Some(&last), true), None);
    }

    #[test]
    fn saved_copies_read_back_and_damaged_ones_are_empty() {
        let mut s = Saved::default();
        let mut rules = RuleList::default();
        rules.rules.push(blank_rule(None));
        s.rules = Some(rules);
        s.inbox.filled = true;
        assert_eq!(Saved::from_json(&s.to_json()), s);
        assert_eq!(Saved::from_json("not json"), Saved::default());
        // An inbox kept on its own (no rules, no pins) still reads.
        let only = serde_json::json!({ "inbox": { "requests": [], "filled": true } });
        assert!(Saved::from_json(&only.to_string()).inbox.filled);
        // Pinned keys are kept.
        let mut s = Saved::default();
        s.pins.trust(Uuid::new_v4(), "a@example.com", &[7; 32]);
        assert_eq!(Saved::from_json(&s.to_json()).pins, s.pins);
    }

    #[test]
    fn key_texts() {
        let (t, warn, b) = key_text(&KeyState::Pinned { checked: false }, "a@x", "F");
        assert_eq!(
            (t.as_str(), warn, b),
            ("Seen on this device", false, Some("Mark as compared"))
        );
        let (t, warn, b) = key_text(&KeyState::Pinned { checked: true }, "a@x", "F");
        assert_eq!((t.as_str(), warn, b), ("Compared", false, Some("Unmark")));
        let (t, warn, b) = key_text(
            &KeyState::Changed {
                pinned: "OLD".into(),
            },
            "a@x",
            "NEW",
        );
        assert!(warn && t.contains("it was OLD") && t.contains("now shows NEW"));
        assert_eq!(b, Some("Trust the new key"));
        assert_eq!(key_text(&KeyState::New, "a", "F").0, "Not used yet");
        assert_eq!(
            key_text(&KeyState::NoKey, "a", "F").0,
            "Has not set up approvals yet"
        );
    }

    #[test]
    fn texts() {
        assert_eq!(expires_text(0, 30_000), "in under a minute");
        assert_eq!(expires_text(0, 40 * 60_000), "in 40 min");
        assert_eq!(expires_text(0, 2 * 86_400_000), "in 2 days");
        assert_eq!(ago_text(120_000, 0), "2 min ago");
        let me = Uuid::new_v4();
        let mut r = blank_rule(Some(me));
        r.kinds = vec![ActionKind::Service, ActionKind::Docker];
        r.risky_only = true;
        r.scope = Scope::Tag { tag: "prod".into() };
        assert_eq!(
            rule_summary(&r, |_| "x".into()),
            "Service, Docker (risky only) on hosts tagged prod; 1 approval from you, from \
             another device"
        );
        assert_eq!(
            rule_summary(&blank_rule(None), |_| "x".into()),
            "Snippet on all hosts; 1 approval from the admins"
        );
    }

    #[test]
    fn new_rules_are_valid_once_named() {
        let mut r = blank_rule(Some(Uuid::new_v4()));
        assert!(check_rule(&r).is_err());
        r.name = "Mine".into();
        assert_eq!(check_rule(&r), Ok(()));
        let mut s = blank_rule(None);
        s.name = "Prod".into();
        assert_eq!(check_rule(&s), Ok(()));
    }

    #[test]
    fn rules_move_up_and_down() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        assert_eq!(moved(&[a, b, c], 1, -1), Some(vec![b, a, c]));
        assert_eq!(moved(&[a, b, c], 1, 1), Some(vec![a, c, b]));
        assert_eq!(moved(&[a, b, c], 0, -1), None);
        assert_eq!(moved(&[a, b, c], 2, 1), None);
    }

    #[test]
    fn a_rule_holds_by_tag_and_quick_hosts_are_not_places() {
        let me = Uuid::new_v4();
        let mut r = blank_rule(None);
        r.name = "Prod".into();
        r.scope = Scope::Tag { tag: "prod".into() };
        let host = HostId(Uuid::new_v4());
        let tagged = HostPlace {
            tags: vec!["Prod".into()],
            ..Default::default()
        };
        let rules = [r];
        assert!(held(&rules, me, ActionKind::Snippet, None, host, tagged).is_some());
        assert!(
            held(
                &rules,
                me,
                ActionKind::Snippet,
                None,
                host,
                HostPlace::default()
            )
            .is_none()
        );
        assert!(
            held(
                &rules,
                me,
                ActionKind::Docker,
                None,
                host,
                HostPlace {
                    tags: vec!["prod".into()],
                    ..Default::default()
                }
            )
            .is_none(),
            "not a kind it holds"
        );
    }
}
