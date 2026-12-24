// SPDX-License-Identifier: GPL-3.0-or-later
//! The rows of the editor: the frame (label and help on the left, the
//! control on the right), what a folder's hosts and several hosts add to
//! it, and the sections with search over them.

use super::{Kind, Props};
use leptos::prelude::*;
use opnterm_web_core::core::bulk_edit::BulkEdit;
use opnterm_web_core::core::model::Protocol;
use opnterm_web_core::editing::hosts_inside;
use opnterm_web_core::host_editor::{
    Row, RowId, Section, Target, applies, rows, search, section_rows, serial_only, shows,
};

/// Whether the browser's editor shows the row `id`: a serial port is on
/// the computer the desktop app runs on.
fn here(target: Target, protocol: Protocol, id: RowId) -> bool {
    !serial_only(id) && shows(target, protocol, id)
}

/// Whether `section` has a row for this host.
pub(super) fn has_rows(target: Target, protocol: Protocol, section: Section) -> bool {
    section_rows(section).any(|r| here(target, protocol, r.id))
}

/// Under a folder's row: the hosts inside that have their own value, and
/// whether they follow the folder from now on.
fn own_inside(id: RowId, p: Props) -> impl IntoView {
    let count = Memo::new(move |_| {
        let Some(f) = p.folder_id else { return 0 };
        p.env
            .ctx
            .with_ws_tracked(|w| {
                hosts_inside(w, f)
                    .iter()
                    .filter(|h| BulkEdit::has_own(id, &h.settings))
                    .count()
            })
            .unwrap_or(0)
    });
    view! {
        <Show when=move || count.get() != 0>
            <div class="he-line he-inside">
                <span class="caption">{move || BulkEdit::own_text(count.get())}</span>
                <label class="check">
                    <input
                        type="checkbox"
                        prop:checked=move || p.back.with(|b| b.contains(&id))
                        on:change=move |_| p.back.update(|b| {
                            if b.contains(&id) {
                                b.retain(|r| *r != id);
                            } else {
                                b.push(id);
                            }
                        })
                    />
                    "Use the folder\u{2019}s there too"
                </label>
            </div>
        </Show>
    }
}

/// Under a row of several hosts: what happens to it.
fn what_changes(row: &'static Row, p: Props) -> impl IntoView {
    let id = row.id;
    let given = move || super::many::given(id, p);
    let back = move || p.back.with(|b| b.contains(&id));
    let text = move || {
        if given() {
            if id == RowId::Tags {
                "Will be added to each host\u{2019}s tags."
            } else {
                "Will be changed."
            }
        } else if back() {
            "Each host will use its folder\u{2019}s."
        } else {
            "Not changed."
        }
    };
    let changes = move || given() || back();
    view! {
        <span class="caption he-note" class:he-changes=changes>
            {text}
            <Show when=changes>
                <button type="button" class="link" on:click=move |_| super::many::leave(id, p)>
                    "Leave as it is"
                </button>
            </Show>
            <Show when=move || !changes() && row.field.is_some()>
                <button
                    type="button"
                    class="link"
                    on:click=move |_| p.back.update(|b| b.push(id))
                >
                    "Use the folder\u{2019}s"
                </button>
            </Show>
        </span>
    }
}

/// One row: label and help, then the control.
fn frame(
    row: &'static Row,
    p: Props,
    shown: impl Fn() -> bool + Send + Sync + 'static,
) -> impl IntoView {
    let nocap = matches!(row.id, RowId::Protocol | RowId::SignInAs);
    let help = row.help;
    let many = p.env.kind.is_many();
    // What the hosts have now can differ: only a change stands out.
    let dim = move || many && !super::many::given(row.id, p);
    view! {
        <div class="he-row" id=format!("row-{:?}", row.id) class:hidden=move || !shown()>
            <div class="he-label">
                <span class="he-name">{row.label}</span>
                {(!help.is_empty()).then(|| view! { <span class="caption he-help">{help}</span> })}
            </div>
            <div class="he-ctl" class:nocap=nocap>
                <div class="he-value" class:dim=dim>{super::control(row.id, p)}</div>
                {matches!(p.env.kind, Kind::Folder { .. }).then(|| own_inside(row.id, p))}
                {many.then(|| what_changes(row, p))}
            </div>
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
    let target = p.env.kind.target();
    let proto = p.proto;
    let shown = move |row: &'static Row| {
        move || {
            here(target, proto.get(), row.id)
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
                .filter(|r| r.section == s && applies(target, r.id) && !serial_only(r.id))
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
