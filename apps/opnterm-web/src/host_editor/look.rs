// SPDX-License-Identifier: GPL-3.0-or-later
//! The Look & features section: the buttons on the host's card, colour and
//! icon, tags, where it is listed, Files, the terminal theme and notes.

use super::Props;
use crate::about;
use leptos::prelude::*;
use opnterm_web_core::host_editor::RowId;

pub(super) fn control(id: RowId, p: Props) -> AnyView {
    let f = p.about;
    match id {
        RowId::Features => {
            view! { <div class="he-stack">{about::features_row(f, p.proto, p.has)}</div> }
                .into_any()
        }
        RowId::ColourIcon => about::look_picker(
            Signal::derive(move || f.about.with(|a| a.look.clone())),
            Callback::new(move |l| f.about.update(|a| a.look = l)),
        )
        .into_any(),
        RowId::Tags => about::tags_row(f).into_any(),
        RowId::ListedUnder => about::listed_under_row(p.env.ctx, f, p.host_id).into_any(),
        RowId::FilesOpenIn => about::files_row(f).into_any(),
        RowId::TerminalTheme => about::terminal_theme_row(f).into_any(),
        RowId::Notes => about::notes_row(f).into_any(),
        _ => ().into_any(),
    }
}
