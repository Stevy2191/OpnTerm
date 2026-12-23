// SPDX-License-Identifier: GPL-3.0-or-later
//! An account's run history on a device (#108): what is sent, what pages
//! from the server do to it, the saved copy, filters.

use opnterm_core::docker::ContainerAction;
use opnterm_core::ids::{HostId, ScriptId, SnippetId, WorkspaceId};
use opnterm_core::run_book::{
    AccountHistory, AgainLookup, AgainPlan, CACHE_RUNS, RunFilter, Sent, again_plan, choices,
    deletable, fit, merged, searching_text,
};
use opnterm_core::run_history::{Again, CUT_MARK, LocalHistory, RunEntry, RunKind, RunTarget};
use uuid::Uuid;

fn run(at: i64, host: &str) -> RunEntry {
    let mut r = RunEntry::new(
        RunKind::Script,
        "update.sh",
        vec![RunTarget::new(None, host)],
        at,
    );
    r.device = "Laptop".into();
    r
}

fn ended(mut r: RunEntry, code: i64) -> RunEntry {
    let at = r.started_ms;
    r.targets[0].start(at);
    r.targets[0].exited(Some(code), at + 1000);
    r.finish_if_over(at + 1000);
    r
}

fn ids(h: &AccountHistory) -> Vec<Uuid> {
    h.runs.iter().map(|r| r.id).collect()
}

#[test]
fn records_are_sent_and_a_change_in_flight_goes_again() {
    let mut h = AccountHistory::default();
    let r = run(100, "web-1");
    h.record(r.clone());
    let out = h.outgoing();
    assert_eq!(out.uploads, vec![r.clone()]);
    // It ends while the first state is on its way.
    let done = ended(r.clone(), 0);
    h.record(done.clone());
    h.sent(&Sent {
        uploaded: out.uploads,
        ..Sent::default()
    });
    assert_eq!(h.outgoing().uploads, vec![done.clone()]);
    h.sent(&Sent {
        uploaded: vec![done],
        ..Sent::default()
    });
    assert!(h.outgoing().is_empty());
}

#[test]
fn deletes_and_clear_are_sent_and_win_over_pages() {
    let mut h = AccountHistory::default();
    let a = ended(run(100, "a"), 0);
    let b = ended(run(200, "b"), 0);
    h.merge_newest(vec![b.clone(), a.clone()], false);
    assert_eq!(ids(&h), vec![b.id, a.id]);
    h.delete(a.id);
    // A page read before the delete went through does not bring it back.
    h.merge_newest(vec![b.clone(), a.clone()], false);
    assert_eq!(ids(&h), vec![b.id]);
    assert_eq!(h.outgoing().deletes, vec![a.id]);
    h.sent(&Sent {
        deleted: vec![a.id],
        ..Sent::default()
    });
    assert!(h.outgoing().is_empty());

    h.clear_all();
    assert!(h.runs.is_empty() && h.outgoing().clear);
    h.merge_newest(vec![b.clone()], false);
    assert!(h.runs.is_empty());
    h.sent(&Sent {
        cleared: true,
        ..Sent::default()
    });
    h.merge_newest(vec![b.clone()], false);
    assert_eq!(ids(&h), vec![b.id]);
}

#[test]
fn pages_merge_newest_first_and_drop_what_another_device_deleted() {
    let mut h = AccountHistory::default();
    let runs: Vec<RunEntry> = (1..=5).map(|i| ended(run(i * 100, "h"), 0)).collect();
    let newest: Vec<RunEntry> = runs.iter().rev().take(2).cloned().collect();
    h.merge_newest(newest, true);
    assert!(h.more_on_server);
    assert_eq!(h.cursor(), Some((400, runs[3].id)));
    let older: Vec<RunEntry> = runs.iter().rev().skip(2).cloned().collect();
    h.merge_older(older, false);
    assert!(!h.more_on_server);
    assert_eq!(h.runs.len(), 5);

    // Another device deleted the 400 one; this device's unsent run stays.
    let mine = run(450, "mine");
    h.record(mine.clone());
    h.merge_newest(vec![runs[4].clone(), runs[2].clone()], true);
    let got = ids(&h);
    assert!(!got.contains(&runs[3].id), "{got:?}");
    assert!(got.contains(&mine.id));
    // Older ones loaded before stay, and "more" is not reset by the page.
    assert!(got.contains(&runs[0].id));
    assert!(!h.more_on_server);
}

#[test]
fn the_server_copy_of_an_unsent_run_does_not_win() {
    let mut h = AccountHistory::default();
    let r = run(100, "h");
    h.record(ended(r.clone(), 1));
    h.merge_newest(vec![r.clone()], false);
    assert_eq!(h.runs[0].targets[0].exit_code, Some(1));
}

#[test]
fn backfill_sends_this_devices_old_runs_once() {
    let mut local = LocalHistory::default();
    let mine = ended(run(100, "a"), 0);
    let mut other = ended(run(200, "b"), 0);
    other.title = "elsewhere".into();
    local.put(mine.clone());
    local.put(other.clone());
    let mut h = AccountHistory::default();
    h.backfill(&local, |r| r.title != "elsewhere");
    assert_eq!(h.outgoing().uploads, vec![mine.clone()]);
    h.sent(&Sent {
        uploaded: vec![mine],
        ..Sent::default()
    });
    h.backfill(&local, |_| true);
    assert!(h.outgoing().is_empty());
}

#[test]
fn saved_copy_ends_this_devices_running_runs_and_keeps_unsent_ones() {
    let mut h = AccountHistory::default();
    let mut going = run(100, "a");
    going.targets[0].start(100);
    let mut theirs = run(50, "b");
    theirs.device = "Phone".into();
    theirs.targets[0].start(50);
    h.merge_newest(vec![going.clone(), theirs.clone()], false);
    let back = AccountHistory::from_json(&h.to_json(), "Laptop");
    let g = back.get(going.id).unwrap();
    assert!(g.ended_ms.is_some() && g.targets[0].state.over());
    assert_eq!(back.outgoing().uploads, vec![g.clone()]);
    // Another device's run is its business.
    assert!(back.get(theirs.id).unwrap().ended_ms.is_none());
    assert_eq!(
        AccountHistory::from_json("not json", "Laptop"),
        AccountHistory::default()
    );

    // Past the cap the oldest go, never an unsent one.
    let mut big = AccountHistory::default();
    let page: Vec<RunEntry> = (0..CACHE_RUNS as i64 + 10)
        .map(|i| ended(run(10_000 + i, "h"), 0))
        .collect();
    big.merge_newest(page, false);
    let oldest_unsent = ended(run(1, "h"), 0);
    big.record(oldest_unsent.clone());
    let back = AccountHistory::from_json(&big.to_json(), "Laptop");
    assert_eq!(back.runs.len(), CACHE_RUNS + 1);
    assert!(back.get(oldest_unsent.id).is_some());
    assert!(back.more_on_server);
}

#[test]
fn fit_cuts_the_longest_log_from_the_start() {
    let mut r = run(100, "a");
    r.targets.push(RunTarget::new(None, "b"));
    r.targets[0].log = "x".repeat(50_000) + "the end\n";
    r.targets[1].log = "short\n".into();
    let (small, json) = fit(&r, 20_000).unwrap();
    assert!(json.len() <= 20_000);
    assert!(small.targets[0].log.starts_with(CUT_MARK));
    assert!(small.targets[0].log.ends_with("the end\n"));
    assert_eq!(small.targets[1].log, "short\n");
    // Small enough already: unchanged.
    let (same, _) = fit(&small, 20_000).unwrap();
    assert_eq!(same, small);
    // Too many hosts to ever fit.
    let mut many = run(100, "a");
    many.targets = (0..2000)
        .map(|i| RunTarget::new(None, &format!("host-{i}")))
        .collect();
    assert!(fit(&many, 1000).is_none());
}

#[test]
fn filters_and_search() {
    let mut a = ended(run(100, "web-1"), 0);
    a.targets[0].log = "Pulled nginx:latest\n".into();
    let mut b = ended(run(200, "db-1"), 3);
    b.kind = RunKind::Docker;
    b.title = "Restart postgres".into();
    b.device = "Phone".into();
    let runs = [a.clone(), b.clone()];
    let only = |f: RunFilter| -> Vec<Uuid> { f.apply(&runs).iter().map(|r| r.id).collect() };
    assert_eq!(only(RunFilter::default()), vec![a.id, b.id]);
    assert_eq!(
        only(RunFilter {
            host: Some("db-1".into()),
            ..Default::default()
        }),
        vec![b.id]
    );
    assert_eq!(
        only(RunFilter {
            device: Some("Laptop".into()),
            ..Default::default()
        }),
        vec![a.id]
    );
    assert_eq!(
        only(RunFilter {
            kind: Some(RunKind::Docker),
            ..Default::default()
        }),
        vec![b.id]
    );
    assert_eq!(
        only(RunFilter {
            failed_only: true,
            ..Default::default()
        }),
        vec![b.id]
    );
    // Search finds output too, every word, any case.
    assert_eq!(
        only(RunFilter {
            search: "NGINX pulled".into(),
            ..Default::default()
        }),
        vec![a.id]
    );
    assert!(
        only(RunFilter {
            search: "nginx postgres".into(),
            ..Default::default()
        })
        .is_empty()
    );
    let (hosts, devices, kinds) = choices(&runs);
    assert_eq!(hosts, ["db-1", "web-1"]);
    assert_eq!(devices, ["Laptop", "Phone"]);
    assert_eq!(kinds, [RunKind::Docker, RunKind::Script]);
}

#[test]
fn merged_lists_are_newest_first_and_each_run_once() {
    let a = run(100, "a");
    let b = run(300, "b");
    let c = run(200, "c");
    let one = [a.clone(), b.clone()];
    let two = [c.clone(), a.clone()];
    let m: Vec<Uuid> = merged(&[&one, &two]).iter().map(|r| r.id).collect();
    assert_eq!(m, vec![b.id, c.id, a.id]);
}

struct Known {
    hosts: Vec<HostId>,
    scripts: Vec<ScriptId>,
    snippets: Vec<SnippetId>,
}

impl AgainLookup for Known {
    fn has_host(&self, _: WorkspaceId, host: HostId) -> bool {
        self.hosts.contains(&host)
    }
    fn has_script(&self, _: WorkspaceId, script: ScriptId) -> bool {
        self.scripts.contains(&script)
    }
    fn has_snippet(&self, _: WorkspaceId, snippet: SnippetId) -> bool {
        self.snippets.contains(&snippet)
    }
}

#[test]
fn run_again_needs_what_the_run_used() {
    let ws = WorkspaceId::new();
    let (web1, web2) = (HostId::new(), HostId::new());
    let script = ScriptId::new();
    let snippet = SnippetId::new();
    let mut known = Known {
        hosts: vec![web1],
        scripts: vec![script],
        snippets: vec![snippet],
    };

    // A script: the hosts that still exist.
    let mut s = RunEntry::new(
        RunKind::Script,
        "update.sh",
        vec![
            RunTarget::new(Some(web1), "web-1"),
            RunTarget::new(Some(web2), "web-2"),
        ],
        1,
    );
    s.workspace = Some(ws);
    s.script = Some(script);
    assert_eq!(
        again_plan(&s, &known),
        Some(Ok(AgainPlan::Script {
            workspace: ws,
            script,
            hosts: vec![web1],
        }))
    );

    // Save config is in nobody's library, and still found (#161).
    let mut c = s.clone();
    c.script = Some(opnterm_core::scripts::SAVE_CONFIG_ID);
    assert_eq!(
        again_plan(&c, &known),
        Some(Ok(AgainPlan::SaveConfigs {
            workspace: ws,
            hosts: vec![web1],
        }))
    );

    // A Docker action asks first, naming the host.
    let d = RunEntry::action(
        RunKind::Docker,
        "Restart nginx",
        ws,
        web1,
        "web-1",
        "Laptop",
        Some(Again::Container {
            name: "nginx".into(),
            action: ContainerAction::Restart,
        }),
        1,
    );
    match again_plan(&d, &known) {
        Some(Ok(AgainPlan::Confirm { question, host, .. })) => {
            assert_eq!(question, "Restart nginx on web-1 again?");
            assert_eq!(host, web1);
        }
        other => panic!("{other:?}"),
    }

    // A snippet.
    let mut sn = RunEntry::action(
        RunKind::Snippet,
        "Disk",
        ws,
        web1,
        "web-1",
        "Laptop",
        Some(Again::Snippet { snippet }),
        1,
    );
    assert!(matches!(
        again_plan(&sn, &known),
        Some(Ok(AgainPlan::Snippet { .. }))
    ));

    // Greyed with why once things are gone.
    known.hosts.clear();
    assert_eq!(
        again_plan(&d, &known),
        Some(Err("web-1 no longer exists.".into()))
    );
    assert_eq!(
        again_plan(&s, &known),
        Some(Err("None of its hosts exist any more.".into()))
    );
    known.scripts.clear();
    known.snippets.clear();
    assert_eq!(
        again_plan(&s, &known),
        Some(Err("The script no longer exists.".into()))
    );
    assert_eq!(
        again_plan(&sn, &known),
        Some(Err("The snippet no longer exists.".into()))
    );

    // Nothing to do again: an entry from before #108, or a newer kind.
    sn.again = None;
    assert_eq!(again_plan(&sn, &known), None);
    sn.again = Some(Again::Other);
    assert_eq!(again_plan(&sn, &known), None);

    // A scheduled run: Run now, whatever the hosts.
    let mut sc = run(5, "web-1");
    sc.kind = RunKind::Scheduled;
    let schedule = Uuid::new_v4();
    sc.again = Some(Again::Schedule { schedule });
    assert_eq!(
        again_plan(&sc, &known),
        Some(Ok(AgainPlan::Schedule { schedule }))
    );
    assert!(!deletable(&sc));
    assert!(!deletable(&run(5, "web-1")), "still running");
    assert!(deletable(&ended(run(5, "web-1"), 0)));
}

#[test]
fn search_says_what_it_covers() {
    let none = RunFilter::default();
    assert_eq!(searching_text(&none, 120, true), "");
    let f = RunFilter {
        search: "disk".into(),
        ..RunFilter::default()
    };
    assert_eq!(
        searching_text(&f, 120, true),
        "Searching the last 120 runs. Load more to search older ones."
    );
    assert_eq!(searching_text(&f, 1, false), "Searching all 1 run.");
}

#[test]
fn run_again_on_a_pull_says_pull_again() {
    use opnterm_core::docker::ProjectAction;
    use opnterm_core::run_book::{again_label, again_tip};
    let mut pull = run(0, "web-1");
    pull.kind = RunKind::Docker;
    pull.title = "Pull & redeploy blog".into();
    pull.again = Some(Again::Project {
        name: "blog".into(),
        action: ProjectAction::Pull,
    });
    assert_eq!(again_label(&pull, "Run again"), "Pull again");
    assert_eq!(
        again_tip(&pull),
        Some("Pulls the images again. Redeploy from the Docker tool.")
    );
    pull.again = Some(Again::Project {
        name: "blog".into(),
        action: ProjectAction::Up,
    });
    assert_eq!(again_label(&pull, "Run again"), "Run again");
    assert_eq!(again_tip(&pull), None);
    assert_eq!(
        again_label(&run(0, "web-1"), "Run again\u{2026}"),
        "Run again\u{2026}"
    );
}
