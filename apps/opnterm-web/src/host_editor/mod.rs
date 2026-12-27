// SPDX-License-Identifier: GPL-3.0-or-later
//! The host editor: a modal with a section nav on the left (Basics, then
//! "More settings"), search over every row, and each row's label and help
//! beside its control.
//! The rows, their order and their words come from
//! `opnterm_core::host_editor`, as on the desktop and the phone.
//!
//! A folder, the workspace's Host defaults and several hosts at once use
//! the same rows (`Target` says which apply).
//!
//! Test connection is not offered: the server has no route that tests a
//! host without opening a session (see `Props`'s doc in the report).

mod connection;
pub(crate) mod controls;
pub(crate) mod form;
mod forwarding;
mod look;
mod many;
mod monitoring;
mod routing;
mod rows;
mod security;
mod terminal;

use crate::app::{Ctx, Sel};
use crate::editors::{
    delete_button, errors_text, gone, locked, parse_id, place, protocol_of, protocol_value,
};
use crate::modal::{Ask, Dialog, Parts, ask_then, modal};
use crate::text::delete_text;
use controls::Env;
pub(crate) use form::Form;
use leptos::prelude::*;
pub(crate) use many::ManyEditor;
use opnterm_web_core::core::about::HostHas;
use opnterm_web_core::core::forms::HostForm;
use opnterm_web_core::core::ids::{FolderId, HostId};
use opnterm_web_core::core::model::{Protocol, WinRmLink};
use opnterm_web_core::core::order::OrderKey;
use opnterm_web_core::edit::Change;
use opnterm_web_core::editing::{Inherited, Layer, check_jump, inherited, next_order_key};
use opnterm_web_core::host_editor::{MORE_SETTINGS, RowId, Section, Target, sections};
use opnterm_web_core::sync::server_text;
use std::rc::Rc;

/// Which layer a settings form edits.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// A host: it can have a login of its own; `folder` is where it is.
    Host {
        folder: Signal<Option<FolderId>>,
    },
    /// A folder inside `parent`.
    Folder {
        parent: Signal<Option<FolderId>>,
    },
    Workspace,
    /// Several hosts, in `folder` when they share one.
    Many {
        folder: Option<FolderId>,
    },
}

impl Kind {
    pub fn is_host(self) -> bool {
        matches!(self, Kind::Host { .. })
    }

    pub fn is_many(self) -> bool {
        matches!(self, Kind::Many { .. })
    }

    pub fn target(self) -> Target {
        match self {
            Kind::Host { .. } => Target::Host,
            Kind::Folder { .. } => Target::Folder,
            Kind::Workspace => Target::Defaults,
            Kind::Many { .. } => Target::Many,
        }
    }

    /// The folder whose settings this one inherits (for "Edit folder").
    pub fn above(self) -> Option<FolderId> {
        match self {
            Kind::Host { folder } => folder.get(),
            Kind::Folder { parent } => parent.get(),
            Kind::Workspace => None,
            Kind::Many { folder } => folder,
        }
    }
}

/// What a row's control needs: the form, the About form, the host's own
/// fields (a folder's name and place use the same ones) and what is
/// inherited.
#[derive(Clone, Copy)]
pub(crate) struct Props {
    pub env: Env,
    pub form: Form,
    pub about: crate::about::AboutForm,
    pub name: RwSignal<String>,
    pub address: RwSignal<String>,
    pub port: RwSignal<String>,
    pub port_touched: RwSignal<bool>,
    pub protocol: RwSignal<String>,
    /// The host's folder, or the folder's parent ("" is the top).
    pub place: RwSignal<String>,
    /// "custom" or "alpha" (a folder's order).
    pub sort: RwSignal<String>,
    /// The host being edited (a new host has an id too).
    pub host_id: HostId,
    /// The folder being edited, which cannot go inside itself.
    pub folder_id: Option<FolderId>,
    /// Protocols shown but not offered.
    pub unavailable: &'static [&'static str],
    pub proto: Signal<Protocol>,
    /// "https" or "http" (a PowerShell host).
    pub winrm: RwSignal<String>,
    pub has: Signal<HostHas>,
    pub has_first: Signal<bool>,
    /// Saved: the host exists, so tunnels on the server can be added.
    pub existing: bool,
    pub error: RwSignal<Option<String>>,
    /// What each setting inherits, as words (the credential's card).
    pub inh: Memo<Option<Inherited>>,
    /// A folder: the rows its hosts follow from now on. Several hosts: the
    /// rows put back to their folder's.
    pub back: RwSignal<Vec<RowId>>,
}

impl Props {
    /// The form of a folder or of the workspace's Host defaults, which
    /// have no address, protocol or About of their own.
    pub fn bare(
        env: Env,
        form: Form,
        about: crate::about::AboutForm,
        inh: Memo<Option<Inherited>>,
        error: RwSignal<Option<String>>,
    ) -> Self {
        Props {
            env,
            form,
            about,
            name: RwSignal::new(String::new()),
            address: RwSignal::new(String::new()),
            port: RwSignal::new(String::new()),
            port_touched: RwSignal::new(false),
            protocol: RwSignal::new("ssh".into()),
            place: RwSignal::new(String::new()),
            sort: RwSignal::new("custom".into()),
            host_id: HostId(uuid::Uuid::nil()),
            folder_id: None,
            unavailable: &[],
            proto: Signal::stored(Protocol::Ssh),
            winrm: RwSignal::new(link_value(WinRmLink::default()).into()),
            has: Signal::stored(HostHas {
                protocol: Protocol::Ssh,
                tmux: false,
                forwards: false,
            }),
            has_first: Signal::stored(false),
            existing: false,
            error,
            inh,
            back: RwSignal::new(Vec::new()),
        }
    }
}

/// What a layer inherits, as words, following the vault (a credential or
/// folder edited over the editor shows at once).
pub(crate) fn inheritance(ctx: Ctx, layer: Signal<Layer>) -> Memo<Option<Inherited>> {
    Memo::new(move |_| {
        let at = layer.get();
        ctx.with_ws_tracked(|w| inherited(w, at))
    })
}

/// A text field that adds what was typed to a list on Enter or its button
/// (Enter does not save the dialog here).
pub(crate) fn adder(
    label: &'static str,
    placeholder: &'static str,
    button: &'static str,
    input: RwSignal<String>,
    on_add: Callback<String>,
) -> impl IntoView {
    view! {
        <div class="inline-row">
            <label class="bare">
                <span class="sr-only">{label}</span>
                <input
                    type="text"
                    class="mono-input"
                    autocomplete="off"
                    spellcheck="false"
                    placeholder=placeholder
                    prop:value=move || input.get()
                    on:input=move |ev| input.set(event_target_value(&ev))
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        if ev.key() == "Enter" {
                            ev.prevent_default();
                            on_add.run(input.get_untracked());
                        }
                    }
                />
            </label>
            <button
                type="button"
                class="secondary"
                on:click=move |_| on_add.run(input.get_untracked())
            >
                {button}
            </button>
        </div>
    }
}

thread_local! {
    static OPEN_AT: std::cell::Cell<Section> = const { std::cell::Cell::new(Section::Basics) };
}

/// The next editor opens at `section`.
pub(crate) fn open_at(section: Section) {
    OPEN_AT.with(|s| s.set(section));
}

/// The section an editor opens at.
pub(crate) fn first_section() -> Section {
    OPEN_AT.with(|s| s.replace(Section::Basics))
}

pub(crate) fn link_value(l: WinRmLink) -> &'static str {
    match l {
        WinRmLink::Https => "https",
        WinRmLink::Http => "http",
    }
}

pub(crate) fn link_of(s: &str) -> WinRmLink {
    match s {
        "http" => WinRmLink::Http,
        _ => WinRmLink::Https,
    }
}

/// The control of one row.
pub(crate) fn control(id: RowId, p: Props) -> AnyView {
    use RowId::*;
    match id {
        Protocol | NameFolder | Address | SignInAs | UseAgent | SudoPassword | DeviceType
        | Keepalive | KeepaliveMaxMisses | AgentForwarding | Environment => {
            connection::control(id, p)
        }
        Features | ColourIcon | Tags | ListedUnder | FilesOpenIn | TerminalTheme | Notes => {
            look::control(id, p)
        }
        Scrollback | FontSize | Tmux | LogSession | CommandHistory | OnDrop | OnExit
        | StartupSnippet | SaveConfigsTo | FillSu | QuickActions => terminal::control(id, p),
        Metrics | StatusChecks | MainDisk | IgnoreMounts | WatchPaths | ContainerAlerts
        | JobAlerts => monitoring::control(id, p),
        PortForwards => forwarding::control(id, p),
        JumpHosts | Network | ProxyCommand => routing::control(id, p),
        HostKey | LegacyAlgorithms | AlgorithmLists => security::control(id, p),
        // The desktop app's: never shown here.
        SerialDevice | SerialLine | SerialAutoOpen => ().into_any(),
        WinRmLink => connection::winrm_link(p).into_any(),
    }
}

/// The section nav with search over every row, and the rows beside it.
/// `strip`: the nav is a row of tabs above the rows (the workspace's Host
/// defaults, which sit inside Settings), not a column.
pub(crate) fn editor_body(p: Props, section: RwSignal<Section>, strip: bool) -> impl IntoView {
    let query = RwSignal::new(String::new());
    let target = p.env.kind.target();
    let shown = sections(target);
    let nav = shown
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            // Basics stands alone; the rest is for when it is needed.
            let heading = (i == 1 && !strip).then(
                || view! { <span class="he-more" role="presentation">{MORE_SETTINGS}</span> },
            );
            view! {
                {heading}
                <button
                    type="button"
                    role="tab"
                    class="modal-tab he-nav-item"
                    class:hidden=move || !rows::has_rows(target, p.proto.get(), s)
                    class:current=move || {
                        section.get() == s && query.with(|q| q.trim().is_empty())
                    }
                    aria-selected=move || (section.get() == s).to_string()
                    on:click=move |_| {
                        query.set(String::new());
                        section.set(s);
                    }
                >
                    {s.label()}
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="he-wrap" class:strip=strip>
            <nav class="he-nav" role="tablist" aria-label="Sections">
                <input
                    type="search"
                    class="he-search"
                    placeholder="Search settings"
                    aria-label="Search settings"
                    autocomplete="off"
                    prop:value=move || query.get()
                    on:input=move |ev| query.set(event_target_value(&ev))
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        // Enter in the search box does not save the dialog.
                        if ev.key() == "Enter" {
                            ev.prevent_default();
                        }
                    }
                />
                {nav}
                {(!strip).then(|| view! {
                    <p class="caption he-about">
                        {match p.env.kind {
                            Kind::Folder { .. } => "The hosts inside use these, unless they have \
                                                    their own.",
                            Kind::Many { .. } => "Only what you change is saved, to each of these \
                                                  hosts.",
                            _ => "A value from the folder follows it. Change it to give this \
                                  host its own.",
                        }}
                    </p>
                })}
            </nav>
            <div class="he-pane">{rows::content(p, section, query)}</div>
        </div>
    }
}

#[component]
pub(crate) fn HostEditor(
    id: Option<HostId>,
    folder: Option<FolderId>,
    /// Duplicate…: a new host copying this one.
    #[prop(optional)]
    copy: Option<HostId>,
    /// Save as host…: a quick-connect host, saved under its own id.
    #[prop(optional)]
    quick: Option<HostId>,
) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = match (copy, quick) {
        (Some(of), _) => Dialog::Duplicate(of),
        (None, Some(q)) => Dialog::SaveQuick(q),
        (None, None) => Dialog::Host { id, folder },
    };
    let quick_host = quick.and_then(|q| {
        ctx.quick
            .with_untracked(|m| m.get(&q).map(opnterm_web_core::core::quick::saved_form))
    });
    if quick.is_some() && quick_host.is_none() {
        return gone(me, "host");
    }
    let Some((ws, base, copied)) = ctx.with_ws(|w| {
        (
            w.id(),
            id.and_then(|i| w.host(i).cloned()),
            copy.and_then(|c| opnterm_web_core::import::duplicate(w, c)),
        )
    }) else {
        return locked(me);
    };
    if (id.is_some() && base.is_none()) || (copy.is_some() && copied.is_none()) {
        return gone(me, "host");
    }
    let form = match (&base, copied, &quick_host) {
        (_, Some(f), _) => f,
        (Some(b), None, _) => HostForm::from_host(b),
        (None, None, Some(q)) => HostForm::from_host(q),
        (None, None, None) => HostForm::new_in(folder),
    };
    let host_id = base
        .as_ref()
        .or(quick_host.as_ref())
        .map_or_else(HostId::new, |b| b.id);
    let name = RwSignal::new(form.name.clone());
    let address = RwSignal::new(form.address.clone());
    let port = RwSignal::new(form.port.clone());
    let port_touched = RwSignal::new(form.port_touched);
    let winrm = RwSignal::new(link_value(form.settings.winrm).to_string());
    let protocol = RwSignal::new(protocol_value(form.protocol).to_string());
    let in_folder = RwSignal::new(form.folder.map(|f| f.0.to_string()).unwrap_or_default());
    let settings = Form::new(&form.settings);
    let about = crate::about::AboutForm::new(&form.settings.about);
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let section = RwSignal::new(first_section());
    let folder_now = Signal::derive(move || parse_id(&in_folder.get()).map(FolderId));
    let layer = Signal::derive(move || Layer::Host {
        id: host_id,
        folder: folder_now.get(),
    });
    let kind = Kind::Host { folder: folder_now };
    let env = Env::new(ctx, kind, layer);
    let inh = inheritance(ctx, layer);
    let mine = protocol_value(form.protocol);
    let unavailable: &'static [&'static str] = match mine {
        "rdp" => &["vnc", "serial"],
        "vnc" => &["rdp", "serial"],
        "serial" => &["rdp", "vnc"],
        _ => &["rdp", "vnc", "serial"],
    };
    // The port follows the protocol until it is edited (not when the
    // editor opens: an existing host keeps what it has).
    Effect::new(move |prev: Option<String>| {
        let now = protocol.get();
        if prev.as_ref().is_some_and(|p| *p != now) && !port_touched.get_untracked() {
            let p = protocol_of(&now);
            let default = match p {
                Protocol::WinRm => Some(link_of(&winrm.get_untracked()).port()),
                p => p.default_port(),
            };
            port.set(default.map(|p| p.to_string()).unwrap_or_default());
        }
        now
    });
    let base_settings = form.settings.clone();
    let save_base = base.clone();
    // The same machine already in another workspace (#89): shown once on
    // Save, which then needs "Add anyway".
    let dup = RwSignal::new(None::<Vec<opnterm_web_core::core::same_machine::Elsewhere>>);
    let dup_ok = RwSignal::new(false);
    let save = move || {
        if saving.get_untracked() {
            return;
        }
        error.set(None);
        let mut s = match settings.build(&base_settings, ws) {
            Ok(s) => s,
            Err(e) => return error.set(Some(e)),
        };
        s.about = about.build();
        s.winrm = link_of(&winrm.get_untracked());
        let f = HostForm {
            name: name.get_untracked(),
            address: address.get_untracked(),
            port: port.get_untracked(),
            protocol: protocol_of(&protocol.get_untracked()),
            folder: parse_id(&in_folder.get_untracked()).map(FolderId),
            settings: s,
            port_touched: port_touched.get_untracked(),
        };
        if let Some(e) = ctx.with_ws(|w| f.sign_in_error(&w.credentials)).flatten() {
            return error.set(Some(e.message().into()));
        }
        let mut host = match f.to_host(save_base.as_ref(), ws) {
            Ok(h) => h,
            Err(errs) => return error.set(Some(errors_text(&errs, |e| e.message()))),
        };
        host.id = host_id;
        if save_base.as_ref().is_none_or(|b| b.folder != host.folder) {
            host.order_key = ctx
                .with_ws(|w| next_order_key(w, host.folder, false))
                .unwrap_or_else(OrderKey::first);
        }
        if let Some(Err(e)) = ctx.with_ws(|w| check_jump(w, &host)) {
            return error.set(Some(e));
        }
        if save_base.is_none() && !dup_ok.get_untracked() {
            let found = ctx
                .with_vault(|v| opnterm_web_core::view::same_machine_elsewhere(v, ws, &host))
                .unwrap_or_default();
            if !found.is_empty() {
                section.set(Section::Basics);
                return dup.set(Some(found));
            }
        }
        saving.set(true);
        ctx.change(Change::Host(Box::new(host)), move |r| {
            let _ = saving.try_set(false);
            match r {
                Ok(()) => {
                    settings.clear_secrets();
                    about.clear_secrets();
                    ctx.selected.set(Some(Sel::Host(host_id)));
                    ctx.close(me);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!("Not saved: {e}.")));
                }
            }
        });
    };
    let save: Rc<dyn Fn()> = Rc::new(save);
    let add_anyway = StoredValue::new_local(save.clone());
    let dup_note = move || {
        dup.get().map(|found| {
            let text = opnterm_web_core::core::same_machine::elsewhere_text(&found);
            let first = found[0].clone();
            view! {
                <div class="dup-note" role="alert">
                    <p>{text}</p>
                    <span class="actions">
                        <button
                            type="button"
                            class="secondary"
                            on:click=move |_| {
                                ctx.close(me);
                                ctx.workspace.set(Some(first.workspace));
                                ctx.selected.set(Some(Sel::Host(first.host)));
                                ctx.side_open.set(true);
                            }
                        >
                            "Open it"
                        </button>
                        <button
                            type="button"
                            class="secondary"
                            on:click=move |_| {
                                dup_ok.set(true);
                                dup.set(None);
                                add_anyway.with_value(|f| f());
                            }
                        >
                            "Add anyway"
                        </button>
                    </span>
                </div>
            }
        })
    };
    let left = base.as_ref().map(|b| {
        let n = b.name.clone();
        delete_button(move || {
            ask_then(
                Ask::new("Delete host?", &delete_text("host", &n), "Delete", true),
                move || {
                    ctx.change(Change::Delete(ws, host_id.0), move |r| match r {
                        Ok(()) => ctx.close(me),
                        Err(e) => {
                            let _ = error.try_set(Some(format!("Not deleted: {e}.")));
                        }
                    })
                },
            )
        })
    });
    let existing = base.is_some();
    let title = base.as_ref().map_or_else(
        || crate::look::word_now("new_host").to_string(),
        |b| b.name.clone(),
    );
    let subtitle = Signal::derive(move || {
        let at = place(ctx, folder_now.get());
        if existing {
            let p = protocol_of(&protocol.get());
            let who = ctx
                .with_vault(|v| v.last_changed_by(ws, host_id.0).map(server_text))
                .flatten()
                .map(|w| format!(" \u{b7} last changed by {w}"))
                .unwrap_or_default();
            format!(
                "{} \u{b7} {at}{who}",
                opnterm_web_core::view::protocol_label(p)
            )
        } else {
            format!("in {at}")
        }
    });
    let forwards = form.settings.forwards.len();
    // For the Features row (#103).
    let proto = Signal::derive(move || protocol_of(&protocol.get()));
    let has = Signal::derive(move || opnterm_web_core::core::about::HostHas {
        protocol: proto.get(),
        tmux: match settings.tmux.get().as_str() {
            "on" => true,
            "off" => false,
            _ => env.eff(|e| e.tmux.value).unwrap_or(false),
        },
        forwards: forwards > 0,
    });
    let has_first = Signal::derive(move || match settings.jump.get().as_str() {
        "direct" => false,
        "inherit" => env.eff(|e| e.jump_host.value.is_some()).unwrap_or(false),
        _ => true,
    });
    let props = Props {
        env,
        form: settings,
        about,
        name,
        address,
        port,
        port_touched,
        protocol,
        place: in_folder,
        sort: RwSignal::new("custom".into()),
        host_id,
        folder_id: None,
        unavailable,
        proto,
        winrm,
        has,
        has_first,
        existing,
        error,
        inh,
        back: RwSignal::new(Vec::new()),
    };
    let body = view! {
        <div class="he-body">
            {dup_note}
            {editor_body(props, section, false)}
        </div>
    };
    modal(Parts {
        title: Signal::derive(move || title.clone()),
        subtitle: Some(subtitle),
        tabs: None,
        actions: None,
        width: 900,
        class: "host-editor",
        body: body.into_any(),
        error: Some(error),
        left,
        save: Some((
            Signal::derive(move || {
                if saving.get() {
                    "Saving\u{2026}".to_string()
                } else {
                    "Save".to_string()
                }
            }),
            saving.into(),
        )),
        on_save: save,
        on_close: Rc::new(move || ctx.close(me)),
        fixed: false,
    })
    .into_any()
}
