// SPDX-License-Identifier: GPL-3.0-or-later
//! Dialogs in the apps' look: a panel over the window with a title and a
//! subtitle, tabs under them, the body, and a footer with the secondary
//! action on the left and Cancel / Save on the right. Esc closes the top
//! one; Enter saves (the panel is a form).
//!
//! Editors open as a stack (`Ctx::dialogs`, the newest on top), as in the
//! apps: the host editor's "Edit folder" opens folder settings over it.
//! Confirmations ([`ask`]) are the apps' confirm dialog, over everything,
//! instead of the browser's.

use crate::app::Ctx;
use leptos::prelude::*;
use opnterm_web_core::core::ids::{
    CredentialId, DestinationId, FolderId, HostId, SnippetId, WorkspaceId,
};
use opnterm_web_core::proto::sharing::READ_ONLY;
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::JsCast;

/// An open dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Dialog {
    /// The host editor: a host, or a new one in `folder`.
    Host {
        id: Option<HostId>,
        folder: Option<FolderId>,
    },
    /// The hosts chosen in the list (`Ctx::chosen`), edited together.
    Chosen,
    /// Folder settings: a folder, or a new one in `parent`.
    Folder {
        id: Option<FolderId>,
        parent: Option<FolderId>,
    },
    /// Install this credential's public key on a host (the Credentials page).
    InstallKey(CredentialId),
    /// The credential editor: a credential, or a new one.
    Credential(Option<CredentialId>),
    /// The snippet editor: a snippet, or a new one.
    Snippet(Option<SnippetId>),
    /// The backup destination editor: a destination, or a new one (#21).
    Destination(Option<DestinationId>),
    /// Members… of a workspace (#131).
    Members(WorkspaceId),
    /// Share host… (#131).
    ShareHost(WorkspaceId, HostId),
    /// Rename… from a host's or folder's menu, Rename… in Workspace
    /// settings, and Add workspace….
    Rename(Renaming),
    /// Duplicate…: the host editor with a copy of this host.
    Duplicate(HostId),
    /// Save as host… from a quick-connect tab: the host editor with that
    /// host, saved under the same id so the tab keeps working.
    SaveQuick(HostId),
    /// The command palette (Ctrl+K).
    Palette,
    /// Import SSH config…, into the workspace or a folder of it.
    ImportSsh(Option<FolderId>),
    /// Import… (an `.opnterm` file), into the workspace or a folder of it.
    Import(Option<FolderId>),
    /// Export workspace….
    Export,
    /// Back up OpnTerm….
    Backup,
    /// Restore from backup….
    Restore,
    /// Add as host… from the Discovery tab (the device is in
    /// `Disc::adding`).
    AddDevice,
    /// Add switch… or Edit… in the Discovery tab's Map (the switch is in
    /// `Disc::editing`).
    Switch,
}

impl Dialog {
    /// The workspace it is there to change (`shown`: the one on the page).
    /// Editors that also show something, such as a login, are not named:
    /// saving in them is refused.
    fn changes(self, shown: Option<WorkspaceId>) -> Option<WorkspaceId> {
        match self {
            Dialog::Host { .. }
            | Dialog::Chosen
            | Dialog::Folder { .. }
            | Dialog::Duplicate(_)
            | Dialog::SaveQuick(_)
            | Dialog::Import(_)
            | Dialog::ImportSsh(_)
            | Dialog::AddDevice => shown,
            Dialog::Rename(
                Renaming::Host(ws, _) | Renaming::Folder(ws, _) | Renaming::Workspace(ws),
            ) => Some(ws),
            _ => None,
        }
    }
}

/// What the name dialog names: Rename… renames, Add workspace… makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Renaming {
    Host(WorkspaceId, HostId),
    Folder(WorkspaceId, FolderId),
    Workspace(WorkspaceId),
    /// A session tab, on this page only.
    Tab(u32),
    /// A new workspace of this account (#96); it syncs like any other.
    NewWorkspace,
}

/// A question with a yes and a no, as the apps' confirm dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ask {
    pub(crate) title: String,
    pub(crate) body: String,
    /// The yes button's label ("Delete").
    pub(crate) action: String,
    /// The yes button is red (it destroys something).
    pub(crate) danger: bool,
    /// The no button's label (default "Cancel").
    pub(crate) no: Option<String>,
    /// Offer "Don't ask again" ([`ask_remembering`]).
    pub(crate) remember: bool,
    /// A second way to say yes ("Load theirs"), before the yes button.
    pub(crate) other: Option<String>,
    /// Yes takes a click: Enter says no (it may open while someone types).
    pub(crate) careful: bool,
}

impl Ask {
    /// A question written as "Title?\n\nWhat happens." (the first
    /// paragraph is the title, the rest the body).
    pub(crate) fn text(text: &str, action: &str, danger: bool) -> Ask {
        let (title, body) = text.split_once("\n\n").unwrap_or((text, ""));
        Ask::new(title, body, action, danger)
    }

    pub(crate) fn new(title: &str, body: &str, action: &str, danger: bool) -> Ask {
        Ask {
            title: title.to_string(),
            body: body.to_string(),
            action: action.to_string(),
            danger,
            no: None,
            remember: false,
            other: None,
            careful: false,
        }
    }

    pub(crate) fn careful(mut self) -> Ask {
        self.careful = true;
        self
    }

    /// Offers `label` too ([`ask_three`]).
    pub(crate) fn other(mut self, label: &str) -> Ask {
        self.other = Some(label.to_string());
        self
    }

    /// The no button says `label` (an answer, not a way out).
    pub(crate) fn no(mut self, label: &str) -> Ask {
        self.no = Some(label.to_string());
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Yes,
    /// [`Ask::other`].
    Other,
    No,
}

/// The open question and where its answer goes.
#[derive(Clone, Copy)]
struct Asker {
    shown: RwSignal<Option<Ask>>,
    /// "Don't ask again" is ticked.
    remembered: RwSignal<bool>,
    reply: StoredValue<Option<futures::channel::oneshot::Sender<Answer>>, LocalStorage>,
}

thread_local! {
    static ASKER: Cell<Option<Asker>> = const { Cell::new(None) };
}

/// Whether a question is open.
pub(crate) fn is_open() -> bool {
    asker().is_some_and(|a| a.shown.with_untracked(Option::is_some))
}

fn asker() -> Option<Asker> {
    ASKER.with(Cell::get)
}

/// Asks `q` in the apps' confirm dialog; true when the person said yes.
/// A question asked while another is open answers that one "no".
pub(crate) async fn ask(q: Ask) -> bool {
    ask_three(q).await == Answer::Yes
}

/// [`ask`] for a question with a second way to say yes.
pub(crate) async fn ask_three(q: Ask) -> Answer {
    let Some(a) = asker() else { return Answer::No };
    let (tx, rx) = futures::channel::oneshot::channel();
    if let Some(old) = a.reply.try_update_value(|r| r.replace(tx)).flatten() {
        let _ = old.send(Answer::No);
    }
    let _ = a.shown.try_set(Some(q));
    rx.await.unwrap_or(Answer::No)
}

/// Asks `q` with "Don't ask again": the answer, and whether it was ticked.
pub(crate) async fn ask_remembering(mut q: Ask) -> (bool, bool) {
    q.remember = true;
    if let Some(a) = asker() {
        let _ = a.remembered.try_set(false);
    }
    let yes = ask(q).await;
    let remembered = asker().is_some_and(|a| a.remembered.try_get_untracked() == Some(true));
    (yes, remembered)
}

/// Asks `q`, then runs `then` if the answer was yes.
pub(crate) fn ask_then(q: Ask, then: impl FnOnce() + 'static) {
    leptos::task::spawn_local(async move {
        if ask(q).await {
            then();
        }
    });
}

fn answer(what: Answer) {
    let Some(a) = asker() else { return };
    let _ = a.shown.try_set(None);
    if let Some(tx) = a.reply.try_update_value(Option::take).flatten() {
        let _ = tx.send(what);
    }
}

/// Whether a question is open.
pub(crate) fn asking() -> bool {
    asker().is_some_and(|a| a.shown.try_get_untracked().flatten().is_some())
}

/// Closes an open question ("no"), on lock and sign-out.
pub(crate) fn dismiss_question() {
    if asking() {
        answer(Answer::No);
    }
}

impl Ctx {
    /// Opens `d` over the dialogs already open (an open one comes to the top).
    /// One that changes something the person's role does not allow says so
    /// instead.
    pub(crate) fn open(&self, d: Dialog) {
        self.menu.set(None);
        if let Some(ws) = d.changes(self.workspace.get_untracked())
            && !self.can_edit(ws)
        {
            return crate::toast::show(READ_ONLY, None);
        }
        self.dialogs.update(|s| {
            s.retain(|x| *x != d);
            s.push(d);
        });
    }

    /// Closes dialog `d` (and nothing else).
    pub(crate) fn close(&self, d: Dialog) {
        self.dialogs.update(|s| s.retain(|x| *x != d));
    }
}

/// A segmented control in the apps' look, with its caption: one button
/// per `(value, label)`; `off` lists values shown but not available (with
/// `note` as their tooltip). A click sets `value`, or calls `pick` instead.
pub(crate) fn segments(
    caption: &'static str,
    value: RwSignal<String>,
    options: impl Fn() -> Vec<(String, String)> + Send + Sync + 'static,
    off: &'static [&'static str],
    note: Option<&'static str>,
    pick: Option<Callback<String>>,
) -> impl IntoView {
    view! {
        <div class="field">
            <span class="caption">{caption}</span>
            <div class="segments" role="radiogroup" aria-label=caption>
                {move || {
                    let current = value.get();
                    options()
                        .into_iter()
                        .map(|(v, label)| {
                            let on = v == current;
                            let disabled = off.contains(&v.as_str());
                            view! {
                                <button
                                    type="button"
                                    class="segment"
                                    class:current=on
                                    role="radio"
                                    aria-checked=on.to_string()
                                    disabled=disabled
                                    title=disabled.then_some(note).flatten()
                                    on:click=move |_| match pick {
                                        Some(p) => p.run(v.clone()),
                                        None => value.set(v.clone()),
                                    }
                                >
                                    {label}
                                </button>
                            }
                        })
                        .collect_view()
                }}
            </div>
        </div>
    }
}

/// What a dialog is made of.
pub(crate) struct Parts {
    pub(crate) title: Signal<String>,
    pub(crate) subtitle: Option<Signal<String>>,
    /// The tab labels and the shown tab (the body shows its panels by it).
    pub(crate) tabs: Option<(&'static [&'static str], RwSignal<usize>)>,
    /// Beside the title, on the right (the credentials' New credential).
    pub(crate) actions: Option<AnyView>,
    /// The panel's width in pixels (the apps' sizes: 640, 560, 520, 420).
    pub(crate) width: u32,
    /// A class for the panel ("host-editor").
    pub(crate) class: &'static str,
    pub(crate) body: AnyView,
    pub(crate) error: Option<RwSignal<Option<String>>>,
    /// The secondary action, on the footer's left (Delete…).
    pub(crate) left: Option<AnyView>,
    /// The primary button's label and whether it is busy; `None` gives a
    /// Done button that closes.
    pub(crate) save: Option<(Signal<String>, Signal<bool>)>,
    /// Called by Save and Enter.
    pub(crate) on_save: Rc<dyn Fn()>,
    /// Called by Cancel, Done and Esc.
    pub(crate) on_close: Rc<dyn Fn()>,
    /// The body keeps a fixed height, so switching tabs does not move the
    /// dialog (the host editor).
    pub(crate) fixed: bool,
}

/// The dialog's panel over a dimmed window.
pub(crate) fn modal(p: Parts) -> impl IntoView {
    let panel: NodeRef<leptos::html::Form> = NodeRef::new();
    // The first field gets the keyboard, as in the apps.
    Effect::new(move |_| {
        if let Some(form) = panel.get() {
            focus_first(&form);
        }
    });
    let Parts {
        title,
        subtitle,
        tabs,
        actions,
        width,
        class,
        body,
        error,
        left,
        save,
        on_save,
        on_close,
        fixed,
    } = p;
    let close = on_close.clone();
    let tab_bar = tabs.map(|(labels, shown)| {
        view! {
            <div class="modal-tabs" role="tablist">
                {labels
                    .iter()
                    .enumerate()
                    .map(|(i, label)| {
                        view! {
                            <button
                                type="button"
                                role="tab"
                                class="modal-tab"
                                class:current=move || shown.get() == i
                                aria-selected=move || (shown.get() == i).to_string()
                                on:click=move |_| shown.set(i)
                            >
                                {*label}
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
        }
    });
    let footer_right = match save {
        Some((label, busy)) => {
            let cancel = on_close.clone();
            view! {
                <button type="button" class="secondary" on:click=move |_| cancel()>"Cancel"</button>
                <button type="submit" class="primary" disabled=move || busy.get()>{move || label.get()}</button>
            }
            .into_any()
        }
        None => {
            let done = on_close.clone();
            view! { <button type="button" class="secondary" on:click=move |_| done()>"Done"</button> }
                .into_any()
        }
    };
    view! {
        <div class="overlay modal-backdrop" on:mousedown=move |ev: web_sys::MouseEvent| {
            // A click on the dimmed window, not the panel, does nothing (as
            // in the apps), and does not take the focus away.
            if ev.target() == ev.current_target() {
                ev.prevent_default();
            }
        }>
            <form
                class=format!("modal {class}")
                role="dialog"
                aria-modal="true"
                tabindex="-1"
                node_ref=panel
                style:width=format!("{width}px")
                on:submit=move |ev| {
                    ev.prevent_default();
                    on_save();
                }
                on:keydown=move |ev: web_sys::KeyboardEvent| {
                    if ev.key() == "Escape" {
                        ev.prevent_default();
                        ev.stop_propagation();
                        close();
                    }
                }
            >
                <div class="modal-head">
                    <span class="modal-title">{move || title.get()}</span>
                    {subtitle.map(|s| view! { <span class="modal-subtitle">{move || s.get()}</span> })}
                    {actions}
                </div>
                {tab_bar}
                <div class="modal-body" class:fixed=fixed>{body}</div>
                {error.map(|e| view! {
                    <Show when=move || e.get().is_some()>
                        <div class="modal-errors">
                            <p class="err" role="alert">{move || e.get()}</p>
                        </div>
                    </Show>
                })}
                <div class="modal-foot">
                    {left}
                    <span class="spacer"></span>
                    {footer_right}
                </div>
            </form>
        </div>
    }
}

/// Puts the keyboard in the first field of `root` (else in the panel, so
/// Esc still reaches it).
fn focus_first(root: &web_sys::HtmlFormElement) {
    // A dialog can name its first field (`data-first`), when a search box or
    // a nav comes before it.
    let pick = root
        .query_selector(".modal-body [data-first]")
        .ok()
        .flatten()
        .or_else(|| {
            root.query_selector(
                ".modal-body input:not([type=hidden]):not([disabled]), .modal-body select, \
                 .modal-body textarea",
            )
            .ok()
            .flatten()
        })
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
    let _ = match pick {
        Some(el) => el.focus(),
        None => root.focus(),
    };
}

/// The open dialogs, newest on top, and the open question over them.
#[component]
pub(crate) fn Dialogs() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let shown = RwSignal::new(None::<Ask>);
    let remembered = RwSignal::new(false);
    ASKER.with(|a| {
        a.set(Some(Asker {
            shown,
            remembered,
            reply: StoredValue::new_local(None),
        }))
    });
    // Esc with the keyboard outside every dialog (a dialog just closed):
    // the top one closes.
    window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() != "Escape" || ev.default_prevented() {
            return;
        }
        if shown.get_untracked().is_some() {
            answer(Answer::No);
        } else if ctx.two_factor_open.get_untracked() {
            // Two-factor set-up, over Settings.
            ctx.two_factor_open.set(false);
        } else if let Some(top) = ctx.dialogs.get_untracked().last().copied() {
            ctx.close(top);
        }
    });
    view! {
        <For
            each=move || ctx.dialogs.get()
            key=|d| *d
            children=move |d| crate::editors::dialog_view(d)
        />
        {move || shown.get().map(|q| question(q, remembered))}
    }
}

/// The apps' confirm dialog: the question, Cancel and the action.
fn question(q: Ask, remembered: RwSignal<bool>) -> impl IntoView {
    let yes: NodeRef<leptos::html::Button> = NodeRef::new();
    let no: NodeRef<leptos::html::Button> = NodeRef::new();
    let careful = q.careful;
    Effect::new(move |_| {
        if let Some(b) = if careful { no.get() } else { yes.get() } {
            let _ = b.focus();
        }
    });
    view! {
        <div class="overlay modal-backdrop confirm-backdrop">
            <form
                class="modal confirm"
                role="alertdialog"
                aria-modal="true"
                on:submit=move |ev| {
                    ev.prevent_default();
                    answer(Answer::Yes);
                }
                on:keydown=move |ev: web_sys::KeyboardEvent| {
                    if ev.key() == "Escape" {
                        ev.prevent_default();
                        ev.stop_propagation();
                        answer(Answer::No);
                    }
                }
            >
                <div class="confirm-text">
                    <span class="modal-title">{q.title}</span>
                    {(!q.body.is_empty()).then(|| view! { <p class="confirm-body">{q.body}</p> })}
                    {q.remember.then(|| view! {
                        <label class="check confirm-remember">
                            <input
                                type="checkbox"
                                prop:checked=move || remembered.get()
                                on:change=move |ev| remembered.set(event_target_checked(&ev))
                            />
                            "Don’t ask again"
                        </label>
                    })}
                </div>
                <div class="modal-foot">
                    <span class="spacer"></span>
                    <button type="button" class="secondary confirm-no" node_ref=no on:click=move |_| answer(Answer::No)>
                        {q.no.unwrap_or_else(|| "Cancel".to_string())}
                    </button>
                    {q.other.map(|label| view! {
                        <button
                            type="button"
                            class="secondary confirm-other"
                            on:click=move |_| answer(Answer::Other)
                        >
                            {label}
                        </button>
                    })}
                    <button
                        type="submit"
                        class=if q.danger { "confirm-yes danger-solid" } else { "confirm-yes primary" }
                        node_ref=yes
                    >
                        {q.action}
                    </button>
                </div>
            </form>
        </div>
    }
}
