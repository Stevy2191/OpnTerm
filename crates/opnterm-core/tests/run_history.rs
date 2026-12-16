// SPDX-License-Identifier: GPL-3.0-or-later
//! Run history entries and the device-local history.

use opnterm_core::run_history::{
    CUT_MARK, LocalHistory, MAX_RUNS, MAX_TARGET_LOG, Outcome, RunEntry, RunKind, RunTarget,
    TargetState, duration_text, last_runs,
};

fn run(n: usize, at: i64) -> RunEntry {
    let targets = (0..n)
        .map(|i| RunTarget::new(None, &format!("h{i}")))
        .collect();
    RunEntry::new(RunKind::Script, "update-docker.sh", targets, at)
}

#[test]
fn at_most_n_hosts_run_at_once_and_one_failure_stops_nothing() {
    let mut r = run(6, 0);
    assert_eq!(r.startable(4), vec![0, 1, 2, 3]);
    for t in &mut r.targets[..4] {
        t.start(0);
    }
    assert!(r.startable(4).is_empty());
    r.targets[1].exited(Some(2), 500);
    assert_eq!(r.targets[1].state, TargetState::Failed);
    assert_eq!(r.startable(4), vec![4]);
    r.targets[4].start(500);
    r.targets[0].exited(Some(0), 600);
    assert_eq!(r.startable(4), vec![5]);
    assert_eq!(r.outcome(), Outcome::Running);
    r.targets[5].start(600);
    for i in [2, 3, 4, 5] {
        r.targets[i].exited(Some(0), 900);
    }
    r.finish_if_over(900);
    assert_eq!(r.outcome(), Outcome::Partial);
    assert_eq!(r.ended_ms, Some(900));
    assert_eq!(r.counts_text(), "5 done, 1 failed");
    assert_eq!(
        r.targets[1].summary(900),
        "Failed \u{b7} exit 2 \u{b7} 500 ms"
    );
}

#[test]
fn cancel_stops_queued_and_running_hosts() {
    let mut r = run(3, 0);
    r.targets[0].start(0);
    r.targets[1].exited(Some(0), 10);
    r.cancel(100);
    assert!(r.startable(4).is_empty());
    assert_eq!(r.targets[0].state, TargetState::Cancelled);
    assert_eq!(r.targets[0].ended_ms, Some(100));
    assert_eq!(r.targets[2].state, TargetState::Cancelled);
    assert_eq!(r.targets[1].state, TargetState::Done);
    assert_eq!(r.outcome(), Outcome::Cancelled);
    // A late exit after Cancel changes nothing.
    r.targets[0].exited(Some(0), 200);
    assert_eq!(r.targets[0].state, TargetState::Cancelled);
}

#[test]
fn logs_keep_their_end() {
    let mut t = RunTarget::new(None, "h");
    for i in 0..20_000 {
        t.append(&format!("line {i}\n"));
    }
    assert!(t.log.len() <= MAX_TARGET_LOG + 200);
    assert!(t.log.starts_with(CUT_MARK));
    assert!(t.log.ends_with("line 19999\n"));
    assert!(t.log[CUT_MARK.len()..].starts_with("line "));
}

#[test]
fn the_history_keeps_the_last_100_newest_first() {
    let mut h = LocalHistory::default();
    for i in 0..120 {
        h.put(run(1, i));
    }
    assert_eq!(h.runs.len(), MAX_RUNS);
    assert_eq!(h.runs[0].started_ms, 119);
    assert_eq!(h.runs.last().unwrap().started_ms, 20);
    // Putting a run again replaces it.
    let mut r = h.runs[5].clone();
    r.targets[0].exited(Some(0), 1);
    h.put(r.clone());
    assert_eq!(h.runs.len(), MAX_RUNS);
    assert_eq!(h.get(r.id), Some(&r));
}

#[test]
fn old_logs_go_first_when_there_is_too_much() {
    let mut h = LocalHistory::default();
    for i in 0..80 {
        let mut r = run(1, i);
        r.targets[0].append(&"x".repeat(60_000));
        h.put(r);
    }
    let total: usize = h
        .runs
        .iter()
        .flat_map(|r| &r.targets)
        .map(|t| t.log.len())
        .sum();
    assert!(total <= opnterm_core::run_history::MAX_TOTAL_LOG);
    assert_eq!(h.runs[0].targets[0].log.len(), 60_000);
    assert_eq!(h.runs.last().unwrap().targets[0].log, CUT_MARK);
}

#[test]
fn a_saved_history_reads_back_and_unfinished_runs_read_as_cancelled() {
    let mut h = LocalHistory::default();
    let mut r = run(2, 5);
    r.targets[0].start(6);
    h.put(r);
    let back = LocalHistory::from_json(&h.to_json());
    let r = &back.runs[0];
    assert_eq!(r.outcome(), Outcome::Cancelled);
    assert!(r.ended_ms.is_some());
    assert!(r.targets[0].error.is_some());
    assert_eq!(LocalHistory::from_json("not json"), LocalHistory::default());
    // A newer app's kind or state reads as Other.
    let json = h
        .to_json()
        .replace("\"script\"", "\"backup\"")
        .replace("\"running\"", "\"paused\"");
    let back = LocalHistory::from_json(&json);
    assert_eq!(back.runs[0].kind, RunKind::Other);
}

#[test]
fn durations_read_well() {
    assert_eq!(duration_text(850), "850 ms");
    assert_eq!(duration_text(3_210), "3.2 s");
    assert_eq!(duration_text(245_000), "4 min 5 s");
    assert_eq!(duration_text(3_720_000), "1 h 2 min");
}

#[test]
fn one_host_actions_and_what_they_keep_for_run_again() {
    use opnterm_core::docker::ContainerAction;
    use opnterm_core::ids::{HostId, WorkspaceId};
    use opnterm_core::run_history::Again;
    let again = Again::Container {
        name: "shop-db-1".into(),
        action: ContainerAction::Stop,
    };
    let mut e = RunEntry::action(
        RunKind::Docker,
        "Stop shop-db-1",
        WorkspaceId::new(),
        HostId::new(),
        "web-1",
        "Laptop",
        Some(again.clone()),
        1000,
    );
    assert_eq!(e.targets[0].state, TargetState::Running);
    e.action_result(&Ok(("Stopped\n".into(), Some(0))), 1500);
    assert_eq!(e.outcome(), Outcome::Done);
    assert_eq!(e.targets[0].log, "Stopped\n");
    assert_eq!(e.ended_ms, Some(1500));

    let mut f = e.clone();
    f.targets[0] = RunTarget::new(None, "web-1");
    f.targets[0].start(0);
    f.ended_ms = None;
    f.action_result(&Err("Could not connect".into()), 10);
    assert_eq!(f.outcome(), Outcome::Failed);
    assert_eq!(f.targets[0].error.as_deref(), Some("Could not connect"));

    // Round trip, and an action a newer app wrote reads as Other.
    let back: RunEntry = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
    assert_eq!(back.again, Some(again));
    let mut v = serde_json::to_value(&e).unwrap();
    v["again"] = serde_json::json!({"do": "teleport", "where": "moon"});
    let newer: RunEntry = serde_json::from_value(v).unwrap();
    assert_eq!(newer.again, Some(Again::Other));
    // Entries from before #108 have none.
    let mut v = serde_json::to_value(&e).unwrap();
    v.as_object_mut().unwrap().remove("again");
    let old: RunEntry = serde_json::from_value(v).unwrap();
    assert_eq!(old.again, None);
}

#[test]
fn last_run_is_the_newest_per_host_of_that_script() {
    use opnterm_core::ids::{HostId, ScriptId};
    let script = ScriptId::new();
    let (a, b) = (HostId::new(), HostId::new());
    let mk =
        |at: i64, script: Option<ScriptId>, rows: &[(HostId, &str, TargetState, Option<i64>)]| {
            let targets = rows
                .iter()
                .map(|(h, n, st, code)| {
                    let mut t = RunTarget::new(Some(*h), n);
                    t.state = *st;
                    t.exit_code = *code;
                    t.started_ms = Some(at);
                    t
                })
                .collect();
            let mut r = RunEntry::new(RunKind::Script, "Update packages", targets, at);
            r.script = script;
            r
        };
    let old = mk(
        10,
        Some(script),
        &[
            (a, "web-01", TargetState::Failed, Some(1)),
            (b, "Sandbox", TargetState::Done, Some(0)),
        ],
    );
    let new = mk(
        20,
        Some(script),
        &[
            (a, "web-01", TargetState::Done, Some(0)),
            (b, "Sandbox", TargetState::Failed, Some(100)),
        ],
    );
    let other = mk(
        30,
        Some(ScriptId::new()),
        &[(a, "web-01", TargetState::Failed, None)],
    );
    let got = last_runs([&old, &new, &other], script);
    let line = |l: &opnterm_core::run_history::LastRun| format!("{} \u{b7} {}", l.name, l.text);
    assert_eq!(
        got.iter().map(line).collect::<Vec<_>>(),
        ["Sandbox \u{b7} exit 100", "web-01 \u{b7} ok"]
    );
    assert!(got[1].ok && !got[0].ok);
    assert!(last_runs([&other], script).is_empty());
}
