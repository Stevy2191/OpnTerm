// SPDX-License-Identifier: GPL-3.0-or-later
//! The rows of the editor: the frame (label and help on the left, the
//! control on the right), which rows a host, a folder and the workspace's
//! Host defaults get, and the sections with search over them.

use super::{Kind, Props};
use leptos::prelude::*;
use opnterm_web_core::core::model::Protocol;
use opnterm_web_core::host_editor::{Row, RowId, Section, row_applies, rows, search};

/// Rows only a host has (a folder and the workspace's Host defaults do
/// not).
fn host_only(id: RowId) -> bool {
    matches!(
        id,
        RowId::Protocol
            | RowId::Address
            | RowId::Environment
            | RowId::Features
            | RowId::Tags
            | RowId::ListedUnder
            | RowId::FilesOpenIn
            | RowId::TerminalTheme
            | RowId::Notes
            | RowId::FillSudo
            | RowId::QuickActions
            | RowId::WatchPaths
            | RowId::PortForwards
            | RowId::AgentForwardingMirror
            | RowId::HostKey
    )
}

/// Whether `id` is a row of this kind of editor.
pub(super) fn applies(kind: Kind, id: RowId) -> bool {
    // A serial port is on the computer the desktop app runs on.
    if matches!(
        id,
        RowId::SerialDevice | RowId::SerialLine | RowId::SerialAutoOpen
    ) {
        return false;
    }
    match kind {
        Kind::Host { .. } => true,
        // A folder is named and placed, and has a colour and icon of its own.
        Kind::Folder { .. } => !host_only(id),
        Kind::Workspace => !host_only(id) && !matches!(id, RowId::NameFolder | RowId::ColourIcon),
    }
}

/// Rows that are only for SSH hosts.
pub(super) fn ssh_only(id: RowId) -> bool {
    matches!(
        id,
        RowId::SudoPassword
            | RowId::UseAgent
            | RowId::Keepalive
            | RowId::KeepaliveMaxMisses
            | RowId::AgentForwarding
            | RowId::AgentForwardingMirror
            | RowId::Environment
            | RowId::LegacyAlgorithms
            | RowId::AlgorithmLists
    )
}

/// The sections that have a row for this kind of editor.
pub(crate) fn sections(kind: Kind) -> Vec<Section> {
    Section::ALL
        .into_iter()
        .filter(|s| {
            rows()
                .iter()
                .any(|r| r.section == *s && applies(kind, r.id))
        })
        .collect()
}

/// One row: label and help, then the control.
fn frame(
    row: &'static Row,
    p: Props,
    shown: impl Fn() -> bool + Send + Sync + 'static,
) -> impl IntoView {
    let nocap = matches!(row.id, RowId::Protocol | RowId::SignInAs);
    let help = row.help;
    view! {
        <div class="he-row" id=format!("row-{:?}", row.id) class:hidden=move || !shown()>
            <div class="he-label">
                <span class="he-name">{row.label}</span>
                {(!help.is_empty()).then(|| view! { <span class="caption he-help">{help}</span> })}
            </div>
            <div class="he-ctl" class:nocap=nocap>{super::control(row.id, p)}</div>
        </div>
    }
}

/// Every section with its rows. With a search, the rows that match show
/// under their section's name; otherwise the current section's rows do.
pub(crate) fn content(
    p: Props,
    section: RwSignal<Section>,
    query: RwSignal<String>,
) -> impl IntoView {
    let hits = Memo::new(move |_| search(&query.get()));
    let searching = move || !query.with(|q| q.trim().is_empty());
    let kind = p.env.kind;
    let proto = p.proto;
    let shown = move |row: &'static Row| {
        move || {
            applies(kind, row.id)
                && (!ssh_only(row.id) || proto.get() == Protocol::Ssh)
                && (proto.get() != Protocol::Serial || row_applies(row.id, Protocol::Serial))
                && if searching() {
                    hits.with(|h| h.contains(&row.id))
                } else {
                    section.get() == row.section
                }
        }
    };
    let any = move || rows().iter().any(|r| shown(r)());
    let groups = Section::ALL
        .into_iter()
        .map(|s| {
            let mine: Vec<&'static Row> = rows()
                .iter()
                .filter(|r| r.section == s && applies(kind, r.id))
                .collect();
            let group_shown = {
                let mine = mine.clone();
                move || mine.iter().any(|r| shown(r)())
            };
            view! {
                <section class="he-section" class:hidden=move || !group_shown()>
                    <h3 class="he-head" class:hidden=move || !searching()>{s.label()}</h3>
                    {mine.into_iter().map(|r| frame(r, p, shown(r))).collect_view()}
                </section>
            }
        })
        .collect_view();
    view! {
        {groups}
        <p class="muted he-none" class:hidden=move || any()>
            {move || opnterm_web_core::host_editor::no_settings_match(&query.get())}
        </p>
    }
}
