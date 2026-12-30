// SPDX-License-Identifier: GPL-3.0-or-later
//! The desktop path resolves the shared fixture the way the phone and the
//! web do (the same expected JSON is asserted in `opnterm-mobile` and
//! `opnterm-web-core`). Those crates cannot be dev-dependencies here: the
//! phone depends on this crate, and the web crate is wasm-first.

/// What each client resolves, as JSON (value + where it came from).
fn project(
    e: &opnterm_core::inherit::EffectiveSettings,
    host: &opnterm_core::model::Host,
) -> serde_json::Value {
    use opnterm_core::inherit::Source;
    use serde_json::json;
    let src = |s: Source| match s {
        Source::Host => "host",
        Source::Folder(_) => "folder",
        Source::Kind => "kind",
        Source::Workspace => "workspace",
        Source::App => "app",
    };
    let on_drop = |d| match d {
        opnterm_core::model::OnDrop::ShowReconnect => "show_reconnect",
        opnterm_core::model::OnDrop::Reconnect => "reconnect",
    };
    let on_exit = |d| match d {
        opnterm_core::model::OnExit::CloseTab => "close_tab",
        opnterm_core::model::OnExit::KeepTab => "keep_tab",
    };
    json!({
        "sudo_autofill": {"value": e.sudo_autofill.value, "source": src(e.sudo_autofill.source)},
        "su_autofill": {"value": e.su_autofill.value, "source": src(e.su_autofill.source)},
        "keepalive_max_misses": {"value": e.keepalive_max_misses.value, "source": src(e.keepalive_max_misses.source)},
        "on_drop": {"value": on_drop(e.on_drop.value), "source": src(e.on_drop.source)},
        "on_exit": {"value": on_exit(e.on_exit.value), "source": src(e.on_exit.source)},
        "ignore_mounts": {"value": e.ignore_mounts.value, "source": src(e.ignore_mounts.source)},
        "main_mount": {"value": e.main_mount.value, "source": src(e.main_mount.source)},
        "command_history": {"value": e.command_history.value, "source": src(e.command_history.source)},
        "env": host.settings.env,
    })
}

const FIXTURE: &str = include_str!("../../opnterm-core/tests/fixtures/parity.json");

#[test]
fn the_three_paths_resolve_alike() {
    let fx: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let input = &fx["input"];
    let workspace: opnterm_core::model::Workspace =
        serde_json::from_value(input["workspace"].clone()).unwrap();
    let folders: Vec<opnterm_core::model::Folder> =
        serde_json::from_value(input["folders"].clone()).unwrap();
    let host: opnterm_core::model::Host = serde_json::from_value(input["host"].clone()).unwrap();
    let snap = opnterm_core::repo::WorkspaceSnapshot {
        folders,
        ..Default::default()
    };
    let e = opnterm_state::host_draft::effective(&host, &snap, &workspace);
    assert_eq!(project(&e, &host), fx["expected"]);
}

/// What the desktop hands a terminal for the fixture's host, through
/// `connect_plan` (what a tab connects with) and the editor's "from" text.
/// The host sits two folders deep; the outer folder holds the sudo password
/// and the sudo and su switches, the inner one "keep the tab".
#[test]
fn the_desktop_connects_the_host_as_the_others_do() {
    use opnterm_core::host_editor::from_text;
    use opnterm_core::model::{OnDrop, OnExit};
    let fx: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let input = &fx["input"];
    let workspace: opnterm_core::model::Workspace =
        serde_json::from_value(input["workspace"].clone()).unwrap();
    let folders: Vec<opnterm_core::model::Folder> =
        serde_json::from_value(input["folders"].clone()).unwrap();
    let host: opnterm_core::model::Host = serde_json::from_value(input["host"].clone()).unwrap();
    let snap = opnterm_core::repo::WorkspaceSnapshot {
        folders,
        ..Default::default()
    };
    use opnterm_core::inherit::{InheritField as F, clear_override};
    let plan = opnterm_state::host_draft::connect_plan(&host, &snap, &workspace);
    let s = &plan.settings;
    // What a row says it inherits: the host's own value cleared, resolved
    // (the editor's `Ctx::resolved`), and where that comes from.
    let inherited = |field| {
        let mut h = host.clone();
        clear_override(&mut h, field);
        opnterm_state::host_draft::effective(&h, &snap, &workspace)
    };
    let f = |e: opnterm_core::inherit::Source| from_text(&e, &snap.folders);
    let got = serde_json::json!({
        "sudo_autofill": plan.sudo_autofill,
        "su_autofill": s.su_autofill.value,
        "sudo_password": plan.host.settings.about.sudo_password.as_ref().map(|p| p.expose().to_string()),
        "on_drop_reconnect": s.on_drop.value == OnDrop::Reconnect,
        "close_on_exit": s.on_exit.value == OnExit::CloseTab,
        "from": {
            "sudo_autofill": f(inherited(F::SudoAutofill).sudo_autofill.source),
            "su_autofill": f(inherited(F::SuAutofill).su_autofill.source),
            "on_exit": f(inherited(F::OnExit).on_exit.source),
            "on_drop": f(inherited(F::OnDrop).on_drop.source),
            "keepalive_max_misses": f(inherited(F::KeepaliveMaxMisses).keepalive_max_misses.source),
            "command_history": f(inherited(F::CommandHistory).command_history.source),
        },
    });
    assert_eq!(got, fx["paths"]);
}
