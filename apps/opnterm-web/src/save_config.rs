// SPDX-License-Identifier: GPL-3.0-or-later
//! Save config on a switch and Save configs on a folder (#161): a run of
//! the built-in script, each switch's config to where Save configs to
//! says. The page writes to SFTP destinations; for a share, or a folder on
//! a computer, each config is a download. The rules are in
//! `opnterm_core::config_targets`.

use opnterm_web_core::core::config_targets::{
    CHOOSE_NOW, FOLDER_NOTE, NO_SWITCHES, NOT_SET, RunSave, config_save_of, folder_question,
    folder_targets, host_offers_save, save_places,
};
use opnterm_web_core::core::destinations::{Destination, Place, new_destination};
use opnterm_web_core::core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_web_core::core::inherit::{folder_chain, resolve};
use opnterm_web_core::core::model::ConfigSave;
use opnterm_web_core::host_editor::Section;
use opnterm_web_core::look;
use opnterm_web_core::proto::approvals::ActionKind;
use opnterm_web_core::run::builtin::save_config_script;
use opnterm_web_core::view::WorkspaceView;

use leptos::prelude::Set;

use crate::app::Ctx;
use crate::modal::{Ask, Dialog, ask_then};

fn can_save(id: &str) -> bool {
    look::profile(id).is_some_and(|p| p.config.is_some())
}

/// Whether host `h`'s menu has Save config.
pub(crate) fn offered(w: &WorkspaceView, h: HostId) -> bool {
    let (Some(host), Some(ws)) = (w.host(h), &w.workspace) else {
        return false;
    };
    let chain = folder_chain(&w.folders, host.folder);
    let kind = resolve(host, &chain, ws, &[]).device_profile.value;
    host_offers_save(host, &kind, can_save)
}

/// Where the configs of `hosts` go, for those that say.
fn set_places(w: &WorkspaceView, hosts: &[HostId]) -> Vec<ConfigSave> {
    let Some(ws) = &w.workspace else {
        return Vec::new();
    };
    hosts
        .iter()
        .filter_map(|h| config_save_of(w.host(*h)?, ws, &w.folders))
        .collect()
}

/// Save config on one host.
pub(crate) fn save_host(ctx: Ctx, ws: WorkspaceId, h: HostId) {
    if ctx.with_workspace(ws, |w| !set_places(w, &[h]).is_empty()) == Some(true) {
        return start(ctx, ws, vec![h]);
    }
    let editor = Dialog::Host {
        id: Some(h),
        folder: None,
    };
    choose_first(ctx, ws, NOT_SET, "", editor);
}

/// Save configs on a folder: asks, then saves every switch in it and in
/// the folders inside.
pub(crate) fn save_folder(ctx: Ctx, ws: WorkspaceId, f: FolderId) {
    let Some((hosts, set)) = ctx
        .with_workspace(ws, |w| {
            let hosts = folder_targets(f, w.workspace.as_ref()?, &w.hosts, &w.folders, can_save);
            let set = !set_places(w, &hosts).is_empty();
            Some((hosts, set))
        })
        .flatten()
    else {
        return;
    };
    let editor = Dialog::Folder {
        id: Some(f),
        parent: None,
    };
    if hosts.is_empty() {
        choose_first(ctx, ws, NO_SWITCHES, FOLDER_NOTE, editor)
    } else if !set {
        choose_first(ctx, ws, NOT_SET, "", editor)
    } else {
        ask(ctx, ws, hosts)
    }
}

/// Asks, then saves the configs of `hosts` (a folder's, or Run again's).
pub(crate) fn ask(ctx: Ctx, ws: WorkspaceId, hosts: Vec<HostId>) {
    let action = if hosts.len() == 1 {
        "Save config"
    } else {
        "Save configs"
    };
    ask_then(
        Ask::new(&folder_question(hosts.len()), FOLDER_NOTE, action, false),
        move || start(ctx, ws, hosts),
    );
}

/// Says what is missing, with a button to the editor it is set in.
fn choose_first(ctx: Ctx, ws: WorkspaceId, title: &str, body: &str, editor: Dialog) {
    ask_then(Ask::new(title, body, CHOOSE_NOW, false), move || {
        crate::host_editor::open_at(Section::Terminal);
        crate::frame::open_in(ctx, ws, editor);
    });
}

/// The destinations configs may go to. A folder on a computer is not known
/// here: one that is set stands in for it, and becomes a download.
fn known(ws: WorkspaceId, w: &WorkspaceView, hosts: &[HostId]) -> Vec<Destination> {
    let mut v = w.destinations.clone();
    for s in set_places(w, hosts) {
        if !v.iter().any(|d| d.id == s.destination) {
            let name = match s.label.trim() {
                "" => "that destination",
                l => l,
            };
            let place = Place::Folder {
                path: String::new(),
            };
            v.push(Destination {
                id: s.destination,
                ..new_destination(ws, name, place)
            });
        }
    }
    v
}

fn start(ctx: Ctx, ws: WorkspaceId, hosts: Vec<HostId>) {
    let Some(places) = ctx
        .with_workspace(ws, |w| {
            let of: Vec<_> = hosts.iter().filter_map(|h| w.host(*h)).collect();
            Some(save_places(
                &of,
                w.workspace.as_ref()?,
                &w.folders,
                &known(ws, w, &hosts),
            ))
        })
        .flatten()
    else {
        return;
    };
    let script = save_config_script(ws);
    // A rule may hold it until someone approves (#110).
    let items = hosts
        .iter()
        .map(|h| {
            crate::approvals::Item::new(ws, *h, ActionKind::Snippet, &script.name)
                .text(&script.body)
        })
        .collect();
    leptos::task::spawn_local(async move {
        match crate::approvals::gate(ctx, items).await {
            Ok(ids) => crate::approvals::ran(ctx, ids),
            Err(why) => return ctx.note.set(Some(why)),
        }
        crate::runs::start_built_in(ctx, ws, script, hosts, RunSave::PerHost(places));
    });
}
