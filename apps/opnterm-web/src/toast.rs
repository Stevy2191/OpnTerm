// SPDX-License-Identifier: GPL-3.0-or-later
//! A short note at the bottom of the page, with an optional action ("End
//! it", "Undo"), as in the apps. A new one replaces the last.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;

/// How long a note stays.
const SHOW_FOR: Duration = Duration::from_secs(6);

type Action = Rc<dyn Fn()>;

#[derive(Clone)]
struct Shown {
    text: String,
    action: Option<(String, Action)>,
    /// Counts notes, so an older one's timer doesn't hide a newer one.
    n: u32,
}

thread_local! {
    static TOAST: Cell<Option<RwSignal<Option<Shown>, LocalStorage>>> = const { Cell::new(None) };
    static COUNT: Cell<u32> = const { Cell::new(0) };
}

/// Shows `text`, with `action` (a label and what it does) when given.
pub(crate) fn show(text: impl Into<String>, action: Option<(&str, Action)>) {
    let Some(sig) = TOAST.with(Cell::get) else {
        return;
    };
    let n = COUNT.with(|c| {
        c.set(c.get().wrapping_add(1));
        c.get()
    });
    let _ = sig.try_set(Some(Shown {
        text: text.into(),
        action: action.map(|(l, f)| (l.to_string(), f)),
        n,
    }));
    set_timeout(
        move || {
            if sig.try_get_untracked().flatten().is_some_and(|s| s.n == n) {
                let _ = sig.try_set(None);
            }
        },
        SHOW_FOR,
    );
}

/// The note, at the bottom of the page.
#[component]
pub(crate) fn Toast() -> impl IntoView {
    let shown = RwSignal::new_local(None::<Shown>);
    TOAST.with(|t| t.set(Some(shown)));
    move || {
        shown.get().map(|s| {
            let action = s.action.map(|(label, f)| {
                view! {
                    <button
                        type="button"
                        class="toast-action"
                        on:click=move |_| {
                            shown.set(None);
                            f();
                        }
                    >
                        {label}
                    </button>
                }
            });
            view! {
                <div class="toast" role="status">
                    <span>{s.text}</span>
                    {action}
                </div>
            }
        })
    }
}
