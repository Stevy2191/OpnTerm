// SPDX-License-Identifier: GPL-3.0-or-later
//! Approvals (#110) on the device: which rule holds an action, what a
//! request says it would run, and how requests show in Run history.
//!
//! The rules come from the server ([`opnterm_proto::approvals::Rule`]); only
//! the apps know a host's tags, folder and workspace, so the apps match them.
//! This holds OpnTerm's own apps back from running an action by mistake; it
//! cannot stop someone with another SSH client.

use crate::docker::{ContainerAction, ProjectAction};
use crate::ids::{FolderId, HostId, WorkspaceId};
use crate::model::Folder;
use crate::run_history::{Again, RunEntry, RunKind, RunTarget, TargetState};
use crate::services::ServiceAction;
use opnterm_proto::approvals::{ActionKind, Request, Rule, Scope, State};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What a request would run, sealed so only the asker's devices and the
/// approvers read it. Never holds a password or a key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Details {
    pub kind: ActionKind,
    #[serde(default)]
    pub host: Option<HostId>,
    #[serde(default)]
    pub host_name: String,
    /// "Restart nginx", "Run snippet Backup", "Open a terminal".
    pub title: String,
    /// More about it: "Bash, with sudo".
    #[serde(default)]
    pub detail: String,
    /// A snippet's or script's full text, when it runs one.
    #[serde(default)]
    pub text: Option<String>,
    /// The action itself, enough to run it once approved.
    #[serde(default)]
    pub again: Option<Again>,
    /// The device that asked ("Steve's MacBook").
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub workspace: Option<WorkspaceId>,
}

impl Details {
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("details serialize")
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Details> {
        serde_json::from_slice(bytes).ok()
    }
}

/// Where a host is: what a rule's scope looks at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostPlace {
    pub tags: Vec<String>,
    /// The host's folder and every folder around it.
    pub folders: Vec<FolderId>,
    pub workspace: Option<WorkspaceId>,
}

/// An action an app is about to run, handed to [`holding`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub kind: ActionKind,
    pub risky: bool,
    pub host: Option<HostId>,
    pub place: HostPlace,
}

/// `folder` and the folders around it, innermost first (a loop in the
/// parents stops the walk).
pub fn folder_chain(folders: &[Folder], folder: Option<FolderId>) -> Vec<FolderId> {
    let mut out = Vec::new();
    let mut at = folder;
    while let Some(id) = at {
        if out.contains(&id) {
            break;
        }
        out.push(id);
        at = folders.iter().find(|f| f.id == id).and_then(|f| f.parent);
    }
    out
}

/// Whether an action is a risky one (what a "risky only" rule holds):
/// stop, restart, remove, pause, prune, a project down, a service reload or
/// disable. Snippets, scripts, tunnels, terminals, Files and scheduled runs
/// have no safe ones, and an action this app does not know counts as risky.
pub fn risky(kind: ActionKind, again: Option<&Again>) -> bool {
    match (kind, again) {
        (ActionKind::Docker, Some(Again::Container { action, .. })) => {
            !matches!(action, ContainerAction::Start | ContainerAction::Unpause)
        }
        (ActionKind::Docker, Some(Again::Project { action, .. })) => {
            !matches!(action, ProjectAction::Up | ProjectAction::Pull)
        }
        (ActionKind::Docker, Some(Again::Prune { .. })) => true,
        (ActionKind::Service, Some(Again::Service { action, .. })) => {
            !matches!(action, ServiceAction::Start | ServiceAction::Enable)
        }
        _ => true,
    }
}

/// Whether `rule` applies to person `me` at all.
fn applies(rule: &Rule, me: Uuid) -> bool {
    match rule.owner {
        Some(owner) => owner == me,
        None => rule.applies_to.is_empty() || rule.applies_to.contains(&me),
    }
}

/// Whether `rule`'s hosts take in a host at `place`.
fn in_scope(scope: &Scope, place: &HostPlace) -> bool {
    match scope {
        Scope::All => true,
        Scope::Tag { tag } => crate::about::has_tag(&place.tags, tag),
        Scope::Folder { folder } => place.folders.contains(&FolderId(*folder)),
        Scope::Workspace { workspace } => place.workspace == Some(WorkspaceId(*workspace)),
        Scope::Other => false,
    }
}

/// Whether `rule` holds `action` by person `me`.
pub fn matches(rule: &Rule, action: &Action, me: Uuid) -> bool {
    rule.on
        && applies(rule, me)
        && rule.kinds.contains(&action.kind)
        && (!rule.risky_only || action.risky)
        && in_scope(&rule.scope, &action.place)
}

/// The rule that holds `action`, the first in the list's order; `None`: it
/// may run.
pub fn holding<'a>(rules: &'a [Rule], action: &Action, me: Uuid) -> Option<&'a Rule> {
    rules.iter().find(|r| matches(r, action, me))
}

/// What the server runs itself on a kept host.
const SERVER_KINDS: [ActionKind; 3] = [
    ActionKind::Schedule,
    ActionKind::Tunnel,
    ActionKind::Terminal,
];

/// The rules (other than those for all hosts, which the server applies
/// itself) that hold what the server runs on a kept host at `place`: what
/// the apps send as [`opnterm_proto::approvals::HeldBy`].
pub fn held_by(rules: &[Rule], me: Uuid, place: &HostPlace) -> Vec<Uuid> {
    rules
        .iter()
        .filter(|r| {
            r.on && applies(r, me)
                && !matches!(r.scope, Scope::All)
                && r.kinds.iter().any(|k| SERVER_KINDS.contains(k))
                && in_scope(&r.scope, place)
        })
        .map(|r| r.id)
        .collect()
}

/// How a request's state shows as one host's part of a run.
fn target_state(state: State) -> TargetState {
    match state {
        State::Waiting => TargetState::Queued,
        State::Approved => TargetState::Running,
        State::Done => TargetState::Done,
        State::Denied | State::Failed => TargetState::Failed,
        State::Expired | State::Cancelled => TargetState::Cancelled,
        State::Other => TargetState::Other,
    }
}

/// A request as a Run history row (the apps list these from the server, as
/// they do scheduled runs). `details` is what the device could open; without
/// it the row says only the kind. The log lists the votes.
pub fn request_entry(req: &Request, details: Option<&Details>) -> RunEntry {
    let host = details.and_then(|d| d.host).or(req.host.map(HostId));
    let host_name = details
        .map(|d| d.host_name.as_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("Unknown host");
    let mut t = RunTarget::new(host, host_name);
    t.state = target_state(req.state);
    t.started_ms = Some(req.asked_at);
    if req.state.over() {
        t.ended_ms = Some(req.updated);
    }
    let mut log = String::new();
    for v in &req.votes {
        let what = if v.yes { "Approved" } else { "Denied" };
        log.push_str(&format!("{what} by {} from {}", v.email, v.from));
        if let Some(r) = v.reason.as_deref().filter(|r| !r.is_empty()) {
            log.push_str(&format!(": {r}"));
        }
        log.push('\n');
    }
    t.log = log;
    t.error = match req.state {
        State::Denied => Some("Denied".into()),
        State::Expired => Some("Expired: not approved in time".into()),
        State::Cancelled => Some("Cancelled".into()),
        State::Failed => Some("Failed after it was approved".into()),
        _ => None,
    };
    let title = details
        .map(|d| d.title.clone())
        .unwrap_or_else(|| req.kind.short().to_string());
    let mut e = RunEntry::new(RunKind::Approval, &title, vec![t], req.asked_at);
    e.id = req.id;
    e.detail = format!(
        "{} - rule {} - asked by {}",
        req.state.label(),
        req.rule_name,
        req.asked_email
    );
    e.device = req.asked_from.clone();
    e.workspace = details.and_then(|d| d.workspace);
    if req.state.over() {
        e.ended_ms = Some(req.updated);
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::approvals::{Approvers, DEFAULT_WAIT, Vote};

    fn rule(scope: Scope) -> Rule {
        Rule {
            id: Uuid::new_v4(),
            name: "r".into(),
            on: true,
            order: 0,
            owner: None,
            kinds: vec![ActionKind::Service, ActionKind::Docker],
            risky_only: true,
            scope,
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

    fn action(kind: ActionKind, again: Option<Again>, tags: &[&str]) -> Action {
        Action {
            kind,
            risky: risky(kind, again.as_ref()),
            host: Some(HostId(Uuid::new_v4())),
            place: HostPlace {
                tags: tags.iter().map(|t| t.to_string()).collect(),
                folders: vec![],
                workspace: None,
            },
        }
    }

    fn service(a: ServiceAction) -> Option<Again> {
        Some(Again::Service {
            unit: "nginx".into(),
            action: a,
        })
    }

    #[test]
    fn risky_actions() {
        assert!(risky(
            ActionKind::Service,
            service(ServiceAction::Restart).as_ref()
        ));
        assert!(!risky(
            ActionKind::Service,
            service(ServiceAction::Start).as_ref()
        ));
        let c = |a| {
            Some(Again::Container {
                name: "db".into(),
                action: a,
            })
        };
        assert!(risky(
            ActionKind::Docker,
            c(ContainerAction::Remove).as_ref()
        ));
        assert!(!risky(
            ActionKind::Docker,
            c(ContainerAction::Start).as_ref()
        ));
        assert!(risky(ActionKind::Snippet, None));
        assert!(risky(ActionKind::Terminal, None));
        assert!(risky(ActionKind::Docker, None), "unknown counts as risky");
    }

    #[test]
    fn tag_rules_hold_risky_actions_on_tagged_hosts() {
        let me = Uuid::new_v4();
        let rules = vec![rule(Scope::Tag { tag: "prod".into() })];
        let restart = action(
            ActionKind::Service,
            service(ServiceAction::Restart),
            &["PROD"],
        );
        assert_eq!(
            holding(&rules, &restart, me).map(|r| r.id),
            Some(rules[0].id)
        );
        let start = action(
            ActionKind::Service,
            service(ServiceAction::Start),
            &["prod"],
        );
        assert!(holding(&rules, &start, me).is_none(), "risky only");
        let other = action(
            ActionKind::Service,
            service(ServiceAction::Restart),
            &["dev"],
        );
        assert!(holding(&rules, &other, me).is_none());
        let snippet = action(ActionKind::Snippet, None, &["prod"]);
        assert!(holding(&rules, &snippet, me).is_none(), "kind not held");
        let mut off = rules.clone();
        off[0].on = false;
        assert!(holding(&off, &restart, me).is_none());
    }

    #[test]
    fn who_a_rule_applies_to() {
        let (me, them) = (Uuid::new_v4(), Uuid::new_v4());
        let a = action(ActionKind::Docker, None, &[]);
        let mut r = rule(Scope::All);
        r.applies_to = vec![them];
        assert!(!matches(&r, &a, me));
        assert!(matches(&r, &a, them));
        r.applies_to.clear();
        r.owner = Some(them);
        assert!(!matches(&r, &a, me), "someone else's personal rule");
        assert!(matches(&r, &a, them));
    }

    #[test]
    fn folders_nest_and_workspaces_match() {
        let ws = WorkspaceId(Uuid::new_v4());
        let mk = |parent| Folder {
            id: FolderId(Uuid::new_v4()),
            workspace: ws,
            parent,
            name: "f".into(),
            sort_mode: crate::model::SortMode::Custom,
            order_key: crate::order::OrderKey::first(),
            defaults: Default::default(),
        };
        let outer = mk(None);
        let inner = mk(Some(outer.id));
        let folders = vec![outer.clone(), inner.clone()];
        let chain = folder_chain(&folders, Some(inner.id));
        assert_eq!(chain, vec![inner.id, outer.id]);
        let me = Uuid::new_v4();
        let mut r = rule(Scope::Folder { folder: outer.id.0 });
        r.owner = Some(me);
        let mut a = action(ActionKind::Docker, None, &[]);
        a.place.folders = chain;
        assert!(matches(&r, &a, me));
        r.scope = Scope::Workspace { workspace: ws.0 };
        assert!(!matches(&r, &a, me));
        a.place.workspace = Some(ws);
        assert!(matches(&r, &a, me));
        r.scope = Scope::Other;
        assert!(!matches(&r, &a, me), "an unknown scope holds nothing");
        // A loop in the parents ends.
        let mut l = mk(None);
        l.parent = Some(l.id);
        assert_eq!(folder_chain(&[l.clone()], Some(l.id)), vec![l.id]);
    }

    #[test]
    fn held_by_lists_scoped_rules_for_server_kinds() {
        let me = Uuid::new_v4();
        let mut tag = rule(Scope::Tag { tag: "prod".into() });
        tag.kinds = vec![ActionKind::Schedule];
        let mut all = rule(Scope::All);
        all.kinds = vec![ActionKind::Schedule];
        let docker = rule(Scope::Tag { tag: "prod".into() });
        let place = HostPlace {
            tags: vec!["prod".into()],
            ..Default::default()
        };
        assert_eq!(
            held_by(&[tag.clone(), all, docker], me, &place),
            vec![tag.id]
        );
        assert!(held_by(&[tag], me, &HostPlace::default()).is_empty());
    }

    #[test]
    fn requests_show_in_run_history() {
        let id = Uuid::new_v4();
        let host = Uuid::new_v4();
        let mut req = Request {
            id,
            rule: Uuid::new_v4(),
            rule_name: "Prod".into(),
            asked_by: Uuid::new_v4(),
            asked_email: "a@x".into(),
            asked_from: "Laptop".into(),
            from_here: true,
            asked_at: 1_000,
            expires_at: 9_000,
            kind: ActionKind::Service,
            risky: true,
            host: Some(host),
            sealed: opnterm_proto::B64(vec![]),
            own: None,
            boxed: None,
            votes: vec![],
            count: 1,
            state: State::Waiting,
            updated: 1_000,
            can_vote: false,
            by_server: false,
        };
        let e = request_entry(&req, None);
        assert_eq!(
            (e.id, e.kind, e.title.as_str()),
            (id, RunKind::Approval, "Service")
        );
        assert_eq!(e.targets[0].state, TargetState::Queued);
        assert_eq!(e.targets[0].host, Some(HostId(host)));
        assert_eq!(e.ended_ms, None);
        req.state = State::Denied;
        req.updated = 5_000;
        req.votes.push(Vote {
            by: Uuid::new_v4(),
            email: "b@x".into(),
            from: "Phone".into(),
            yes: false,
            reason: Some("not now".into()),
            at: 5_000,
        });
        let d = Details {
            kind: ActionKind::Service,
            host: Some(HostId(host)),
            host_name: "web-1".into(),
            title: "Restart nginx".into(),
            detail: String::new(),
            text: None,
            again: service(ServiceAction::Restart),
            device: "Laptop".into(),
            workspace: None,
        };
        let e = request_entry(&req, Some(&d));
        assert_eq!(e.title, "Restart nginx");
        assert_eq!(e.targets[0].name, "web-1");
        assert_eq!(e.targets[0].state, TargetState::Failed);
        assert!(
            e.targets[0]
                .log
                .contains("Denied by b@x from Phone: not now")
        );
        assert_eq!(e.ended_ms, Some(5_000));
        assert_eq!(Details::from_bytes(&d.to_bytes()), Some(d));
    }
}
