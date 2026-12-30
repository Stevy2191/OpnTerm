// SPDX-License-Identifier: GPL-3.0-or-later
//! Several hosts in one editor: it opens empty, and only the rows that are
//! changed are saved, to each host.

use super::controls::Env;
use super::{Form, Kind, Props, editor_body, inheritance};
use crate::about::AboutForm;
use crate::app::Ctx;
use crate::editors::{gone, locked};
use crate::modal::{Dialog, Parts, modal};
use leptos::prelude::*;
use opnterm_web_core::core::bulk_edit::BulkEdit;
use opnterm_web_core::core::model::{HostSettings, Inheritable};
use opnterm_web_core::edit::Change;
use opnterm_web_core::editing::{Layer, check_jumps};
use opnterm_web_core::host_editor::{RowId, Section};
use std::rc::Rc;

/// The signal of a row that is one choice ("inherit": not set) or one text
/// field (empty: not set).
fn signal(id: RowId, f: Form) -> Option<(RwSignal<String>, &'static str)> {
    use RowId::*;
    Some(match id {
        SignInAs => (f.cred, "inherit"),
        JumpHosts => (f.jump, "inherit"),
        DeviceType => (f.device, "inherit"),
        Tmux => (f.tmux, "inherit"),
        StartupSnippet => (f.startup, "inherit"),
        SaveConfigsTo => (f.configs, "inherit"),
        CommandHistory => (f.history, "inherit"),
        LogSession => (f.log, "inherit"),
        OnDrop => (f.on_drop, "inherit"),
        OnExit => (f.on_exit, "inherit"),
        FillSu => (f.su, "inherit"),
        UseAgent => (f.use_agent, "inherit"),
        Network => (f.network, "inherit"),
        ProxyCommand => (f.proxy_mode, "inherit"),
        AgentForwarding => (f.agent_fwd, "inherit"),
        Metrics => (f.metrics, "inherit"),
        StatusChecks => (f.status, "inherit"),
        ContainerAlerts => (f.container_alerts, "inherit"),
        JobAlerts => (f.job_alerts, "inherit"),
        LegacyAlgorithms | AlgorithmLists => (f.algorithms, "inherit"),
        SudoPassword => (f.sudo, "inherit"),
        Scrollback => (f.scrollback, ""),
        FontSize => (f.font_size, ""),
        Keepalive => (f.keepalive, ""),
        KeepaliveMaxMisses => (f.misses, ""),
        MainDisk => (f.main_mount, ""),
        _ => return None,
    })
}

/// Whether row `id` was given a value.
pub(super) fn given(id: RowId, p: Props) -> bool {
    let (f, a) = (p.form, p.about);
    let set = signal(id, f).is_some_and(|(s, unset)| s.with(|v| v.trim() != unset));
    set || match id {
        RowId::SudoPassword => a.sudo_typed.get(),
        RowId::JumpHosts => a.about.with(|a| !a.then_through.is_empty()),
        RowId::ColourIcon => a
            .about
            .with(|a| a.look != HostSettings::default().about.look),
        RowId::Tags => a.about.with(|a| !a.tags.is_empty()) || a.tag.with(|t| !t.trim().is_empty()),
        RowId::FilesOpenIn => a.files_path.with(|t| !t.trim().is_empty()),
        RowId::TerminalTheme => a.about.with(|a| a.terminal_theme.is_some()),
        RowId::IgnoreMounts => f.ignore.with(|i| *i != Inheritable::Inherit),
        _ => false,
    }
}

/// Row `id` leaves each host as it is.
pub(super) fn leave(id: RowId, p: Props) {
    let (f, a) = (p.form, p.about);
    p.back.update(|b| b.retain(|r| *r != id));
    if let Some((s, unset)) = signal(id, f) {
        s.set(unset.into());
    }
    match id {
        RowId::SudoPassword => a.clear_secrets(),
        RowId::JumpHosts => a.about.update(|a| a.then_through.clear()),
        RowId::ColourIcon => a
            .about
            .update(|a| a.look = HostSettings::default().about.look),
        RowId::Tags => {
            a.tag.set(String::new());
            a.about.update(|a| a.tags.clear());
        }
        RowId::FilesOpenIn => a.files_path.set(String::new()),
        RowId::TerminalTheme => a.about.update(|a| a.terminal_theme = None),
        RowId::IgnoreMounts => f.ignore.set(Inheritable::Inherit),
        _ => {}
    }
}

/// The hosts chosen in the list, edited together.
#[component]
pub(crate) fn ManyEditor() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = Dialog::Chosen;
    let Some((ws, ids)) = ctx.chosen.get_untracked() else {
        return gone(me, "hosts");
    };
    let hosts = move || {
        ctx.with_workspace(ws, |w| {
            w.hosts
                .iter()
                .filter(|h| ids.contains(&h.id))
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    let Some(found) = untrack(&hosts) else {
        return locked(me);
    };
    if found.is_empty() {
        return gone(me, "hosts");
    }
    // What they inherit shows only where they all inherit the same.
    let folder = found[0]
        .folder
        .filter(|f| found.iter().all(|h| h.folder == Some(*f)));
    let title = BulkEdit::title(found.len());
    let names: Vec<String> = found.iter().map(|h| h.name.clone()).collect();
    let subtitle = names.join(", ");
    let unset = HostSettings::default();
    let settings = Form::new(&unset);
    let about = AboutForm::new(&unset.about);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let section = RwSignal::new(Section::Basics);
    let layer = Signal::stored(Layer::Folder { parent: folder });
    let env = Env::new(ctx, Kind::Many { folder }, layer, settings);
    let props = Props::bare(
        env,
        settings,
        about,
        inheritance(ctx, layer, settings),
        error,
    );
    let has_first = Signal::derive(move || settings.jump.with(|j| j != "inherit" && j != "direct"));
    let props = Props { has_first, ..props };
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let mut s = match settings.build(&HostSettings::default(), ws) {
            Ok(s) => s,
            Err(e) => return error.set(Some(e)),
        };
        s.about = about.build();
        let mut edit = BulkEdit::following(props.back.get_untracked());
        edit.settings = s;
        let changed = match edit.apply(&untrack(&hosts).unwrap_or_default()) {
            Ok(c) => c,
            Err(e) => return error.set(Some(e)),
        };
        if edit.changes(RowId::JumpHosts)
            && let Some(Err(e)) = ctx.with_workspace(ws, |w| check_jumps(w, &changed))
        {
            return error.set(Some(e));
        }
        if changed.is_empty() {
            return ctx.close(me);
        }
        saving.set(true);
        let changes = changed
            .into_iter()
            .map(|h| Change::Host(Box::new(h)))
            .collect();
        ctx.change_all(changes, move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    about.clear_secrets();
                    ctx.close(me);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
            }
        });
    };
    let body = view! { <div class="he-body">{editor_body(props, section, false)}</div> };
    modal(Parts {
        title: Signal::stored(title),
        subtitle: Some(Signal::stored(subtitle)),
        tabs: None,
        actions: None,
        width: 900,
        class: "host-editor",
        body: body.into_any(),
        error: Some(error),
        left: None,
        save: Some((
            Signal::derive(move || {
                if saving.get() {
                    "Saving\u{2026}"
                } else {
                    "Save"
                }
                .to_string()
            }),
            saving.into(),
        )),
        on_save: Rc::new(save),
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}
