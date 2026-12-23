// SPDX-License-Identifier: GPL-3.0-or-later
//! Save config on a switch and Save configs on a folder (#161): a run of
//! the built-in script (`opnterm_run::builtin`), each switch's config to
//! where Save configs to says. The rules are in
//! `opnterm_core::config_targets`.

use std::collections::BTreeMap;

use gpui::{App, AppContext, Entity};
use opnterm_core::config_targets::{
    CHOOSE_NOW, FOLDER_NOTE, NO_SWITCHES, NOT_SET, RunSave, config_save_of, folder_question,
    folder_targets, host_offers_save, save_places,
};
use opnterm_core::host_editor::Section;
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::Host;
use opnterm_core::run_history::DEFAULT_PARALLEL;
use opnterm_run::builtin::save_config_script;
use opnterm_state::AppData;

use crate::dialogs::ConfirmDialog;
use crate::host_editor::HostEditor;
use crate::modal::ModalLayer;
use crate::runs::{self, RunRequest};

/// Whether OpnTerm can read the config of device type `id`.
fn can_save(id: &str) -> bool {
    opnterm_highlight::builtin_profiles()
        .iter()
        .any(|p| p.id == id && p.config.is_some())
}

/// Whether host `h`'s menu has Save config.
pub fn offered(data: &AppData, w: WorkspaceId, h: HostId) -> bool {
    let (Some(ws), Some(snap)) = (data.workspace(w), data.snapshot(w)) else {
        return false;
    };
    snap.hosts.iter().find(|x| x.id == h).is_some_and(|host| {
        let kind = opnterm_state::effective(host, snap, ws)
            .device_profile
            .value;
        host_offers_save(host, &kind, can_save)
    })
}

/// Whether any of `hosts` has a place to save to.
fn any_place(data: &AppData, w: WorkspaceId, hosts: &[HostId]) -> bool {
    let (Some(ws), Some(snap)) = (data.workspace(w), data.snapshot(w)) else {
        return false;
    };
    snap.hosts
        .iter()
        .filter(|h| hosts.contains(&h.id))
        .any(|h| config_save_of(h, ws, &snap.folders).is_some())
}

/// Save config on one host.
pub fn save_host(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    w: WorkspaceId,
    h: HostId,
    cx: &mut App,
) {
    if any_place(data.read(cx), w, &[h]) {
        return start(data, w, vec![h], cx);
    }
    let (d, m) = (data.clone(), modals.clone());
    choose_first(modals, NOT_SET, "", cx, move |cx| {
        let view = cx.new(|cx| {
            HostEditor::new(d.clone(), m.clone(), w, Some(h), None, cx).at(Section::Terminal)
        });
        m.update(cx, |m, cx| m.show(view, cx));
    });
}

/// Save configs on a folder: asks, then saves every switch in it and in
/// the folders inside.
pub fn save_folder(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    w: WorkspaceId,
    f: FolderId,
    cx: &mut App,
) {
    let hosts = {
        let d = data.read(cx);
        let (Some(ws), Some(snap)) = (d.workspace(w), d.snapshot(w)) else {
            return;
        };
        folder_targets(f, ws, &snap.hosts, &snap.folders, can_save)
    };
    let missing = if hosts.is_empty() {
        Some((NO_SWITCHES, FOLDER_NOTE))
    } else if !any_place(data.read(cx), w, &hosts) {
        Some((NOT_SET, ""))
    } else {
        None
    };
    if let Some((title, body)) = missing {
        let (d, m) = (data.clone(), modals.clone());
        return choose_first(modals, title, body, cx, move |cx| {
            HostEditor::show_folder_at(d.clone(), m.clone(), w, f, Section::Terminal, cx)
        });
    }
    ask(data, modals, w, hosts, cx);
}

/// Run again: the same question as for a folder.
pub fn ask(
    data: &Entity<AppData>,
    modals: &Entity<ModalLayer>,
    w: WorkspaceId,
    hosts: Vec<HostId>,
    cx: &mut App,
) {
    let data = data.clone();
    let view = cx.new(|cx| {
        ConfirmDialog::new(
            folder_question(hosts.len()),
            FOLDER_NOTE,
            if hosts.len() == 1 {
                "Save config"
            } else {
                "Save configs"
            },
            move |cx| {
                start(&data, w, hosts.clone(), cx);
                Ok(())
            },
            cx,
        )
        .safe()
    });
    modals.update(cx, |m, cx| m.show(view, cx));
}

/// Says what is missing, with a button to the editor it is set in.
fn choose_first(
    modals: &Entity<ModalLayer>,
    title: &'static str,
    body: &'static str,
    cx: &mut App,
    open: impl Fn(&mut App) + Clone + 'static,
) {
    let view = cx.new(|cx| {
        ConfirmDialog::new(
            title,
            body,
            CHOOSE_NOW,
            move |cx| {
                // After this dialog has closed.
                let open = open.clone();
                cx.defer(move |cx| open(cx));
                Ok(())
            },
            cx,
        )
        .safe()
    });
    modals.update(cx, |m, cx| m.show(view, cx));
}

/// Starts the run and shows Runs.
fn start(data: &Entity<AppData>, w: WorkspaceId, hosts: Vec<HostId>, cx: &mut App) {
    let known = crate::destinations::listed(data.read(cx), w, cx);
    let places = {
        let d = data.read(cx);
        let (Some(ws), Some(snap)) = (d.workspace(w), d.snapshot(w)) else {
            return;
        };
        let of: Vec<&Host> = snap
            .hosts
            .iter()
            .filter(|h| hosts.contains(&h.id))
            .collect();
        save_places(&of, ws, &snap.folders, &known)
    };
    let script = save_config_script(w);
    let items = hosts
        .iter()
        .map(|h| {
            crate::approvals::Item::new(
                w,
                *h,
                opnterm_proto::approvals::ActionKind::Snippet,
                &script.name,
            )
            .detail(script.kind.label())
            .text(&script.body)
        })
        .collect();
    let req = RunRequest {
        workspace: w,
        script,
        hosts,
        values: BTreeMap::new(),
        sudo: false,
        sudo_password: None,
        parallel: DEFAULT_PARALLEL,
        folder: runs::default_folder(),
        save: RunSave::PerHost(places),
    };
    let run_on = data.clone();
    crate::approvals::guard(data, items, cx, move |_, cx| {
        runs::start(&run_on, req, cx);
        true
    });
    // After this click: while the window handles it, the action is lost.
    cx.defer(|cx| cx.dispatch_action(&crate::OpenRuns));
}
