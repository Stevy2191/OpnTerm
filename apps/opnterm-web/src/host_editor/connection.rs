// SPDX-License-Identifier: GPL-3.0-or-later
//! The Basics (protocol, name and folder, address, how to sign in, sudo)
//! and the SSH agent, device type, keepalive, agent forwarding and the
//! environment.

use super::controls::{Choice, chip, number_ctl, select_ctl, switch_ctl};
use super::form::{OWN_CREDENTIAL_NAME, device_value};
use super::{Kind, Props, adder, link_of, link_value};
use crate::editors::{NewCredentialInline, NewFolderInline, choice, folder_options};
use crate::modal::{Ask, Dialog, ask_then, segments};
use leptos::prelude::*;
use opnterm_web_core::core::ids::CredentialId;
use opnterm_web_core::core::model::{Protocol, WinRmLink};
use opnterm_web_core::core::winrm_text::{HTTP_WARNING, USE_HTTP};
use opnterm_web_core::editing::{Layer, credential_choices, parse_env, sudo_above};
use opnterm_web_core::host_editor::{AGENT_FORWARDING_NEEDS_AGENT, RowId};
use opnterm_web_core::look;

pub(super) fn control(id: RowId, p: Props) -> AnyView {
    match id {
        RowId::Protocol => protocol(p).into_any(),
        RowId::NameFolder => name_folder(p),
        RowId::Address => address(p).into_any(),
        RowId::SignInAs => credential(p).into_any(),
        RowId::UseAgent => with_hint(
            switch_ctl(
                p.env,
                "Try the SSH agent first",
                Choice::new(p.form.use_agent, |e| {
                    (
                        super::controls::on_off(e.use_agent.value),
                        e.use_agent.source,
                    )
                }),
                Signal::stored(true),
                None,
            )
            .into_any(),
        ),
        RowId::SudoPassword => sudo(p).into_any(),
        RowId::DeviceType => device(p).into_any(),
        RowId::Keepalive => number_ctl(
            p.env,
            "Keep idle sessions open",
            p.form.keepalive,
            |e| (e.keepalive_secs.value.to_string(), e.keepalive_secs.source),
            "seconds",
        )
        .into_any(),
        RowId::KeepaliveMaxMisses => number_ctl(
            p.env,
            "Give up after",
            p.form.misses,
            |e| {
                (
                    e.keepalive_max_misses.value.to_string(),
                    e.keepalive_max_misses.source,
                )
            },
            "missed keepalives",
        )
        .into_any(),
        RowId::AgentForwarding => agent_forwarding(p).into_any(),
        RowId::Environment => environment(p).into_any(),
        _ => ().into_any(),
    }
}

/// A control with the note a device without an SSH agent gets.
fn with_hint(c: AnyView) -> AnyView {
    view! {
        <div class="he-stack">{c} <span class="caption">{AGENT_FORWARDING_NEEDS_AGENT}</span></div>
    }
    .into_any()
}

/// The agent forwarding switch.
fn agent_forwarding(p: Props) -> impl IntoView {
    with_hint(
        switch_ctl(
            p.env,
            "Agent forwarding",
            Choice::new(p.form.agent_fwd, |e| {
                (
                    super::controls::on_off(e.agent_forwarding.value),
                    e.agent_forwarding.source,
                )
            }),
            Signal::stored(true),
            None,
        )
        .into_any(),
    )
}

fn protocol(p: Props) -> impl IntoView {
    // The apps' protocols; the ones not in this release are shown, not
    // offered (a host made in the apps with one keeps it).
    let options = move || {
        [
            ("ssh", "SSH"),
            ("telnet", "Telnet"),
            ("winrm", "PowerShell"),
            ("rdp", "RDP"),
            ("vnc", "VNC"),
            ("serial", "Serial"),
        ]
        .into_iter()
        .map(|(v, l)| (v.to_string(), l.to_string()))
        .collect::<Vec<_>>()
    };
    view! {
        {segments(
            "Protocol",
            p.protocol,
            options,
            p.unavailable,
            Some("Not in the browser"),
            None,
        )}
        <span class="caption" class:hidden=move || p.proto.get() != Protocol::Serial>
            "Its port and line are set in the desktop app, which also opens it."
        </span>
    }
}

/// What carries a PowerShell host's sessions. HTTP is asked about each time
/// it is chosen. The port follows until edited, and also when it is the one
/// of the link before (a saved host's port counts as edited).
pub(super) fn winrm_link(p: Props) -> impl IntoView {
    let choose = move |to: WinRmLink| {
        let before = link_of(&p.winrm.get_untracked());
        let port = p.port.get_untracked();
        if !p.port_touched.get_untracked() || port.trim() == before.port().to_string() {
            p.port.set(to.port().to_string());
        }
        p.winrm.set(link_value(to).into());
    };
    let pick = Callback::new(move |v: String| {
        let to = link_of(&v);
        if to == link_of(&p.winrm.get_untracked()) {
            return;
        }
        match to {
            WinRmLink::Https => choose(to),
            WinRmLink::Http => ask_then(
                Ask::new("Use HTTP?", HTTP_WARNING, USE_HTTP, false),
                move || choose(to),
            ),
        }
    });
    let options = || {
        [("https", "HTTPS"), ("http", "HTTP")]
            .map(|(v, l)| (v.to_string(), l.to_string()))
            .to_vec()
    };
    segments("Connection", p.winrm, options, &[], None, Some(pick))
}

fn name_folder(p: Props) -> AnyView {
    let ctx = p.env.ctx;
    let folder = p.folder_id;
    match p.env.kind {
        Kind::Folder { .. } => view! {
            <div class="he-stack">
                <div class="row2">
                    <label>
                        "Name"
                        <input
                            type="text"
                            required
                            data-first="true"
                            autocomplete="off"
                            prop:value=move || p.name.get()
                            on:input=move |ev| p.name.set(event_target_value(&ev))
                        />
                    </label>
                    {choice("Inside", p.place, move || folder_options(ctx, folder))}
                </div>
                {segments(
                    "Order",
                    p.sort,
                    || vec![
                        ("custom".to_string(), "Custom".to_string()),
                        ("alpha".to_string(), "A\u{2013}Z".to_string()),
                    ],
                    &[],
                    None,
                    None,
                )}
            </div>
        }
        .into_any(),
        _ => view! {
            <div class="row2">
                <label>
                    "Name"
                    <input
                        type="text"
                        required
                        data-first="true"
                        autocomplete="off"
                        prop:value=move || p.name.get()
                        on:input=move |ev| p.name.set(event_target_value(&ev))
                    />
                </label>
                {choice("Folder", p.place, move || folder_options(ctx, None))}
            </div>
            <NewFolderInline chosen=p.place />
        }
        .into_any(),
    }
}

fn address(p: Props) -> impl IntoView {
    view! {
        <div class="row2 wide-first">
            <label>
                "Address"
                <input
                    type="text"
                    class="mono-input"
                    autocomplete="off"
                    spellcheck="false"
                    prop:value=move || p.address.get()
                    on:input=move |ev| p.address.set(event_target_value(&ev))
                />
            </label>
            <label>
                "Port"
                <input
                    type="text"
                    inputmode="numeric"
                    autocomplete="off"
                    prop:value=move || p.port.get()
                    on:input=move |ev| {
                        p.port_touched.set(true);
                        p.port.set(event_target_value(&ev));
                    }
                />
            </label>
        </div>
    }
}

/// Credential (Inherit, Saved credential, Just this host) with the
/// inherited credential's card.
fn credential(p: Props) -> impl IntoView {
    let (ctx, s, kind, inh) = (p.env.ctx, p.form, p.env.kind, p.inh);
    let own = kind.is_host();
    let modes = move || {
        let mut v = vec![
            (
                "inherit".to_string(),
                match kind {
                    Kind::Host { .. } => "Inherit from folder".to_string(),
                    Kind::Folder { .. } => "Inherit from folder".to_string(),
                    Kind::Workspace => "Ask".to_string(),
                    Kind::Many { .. } => "Leave as it is".to_string(),
                },
            ),
            ("saved".to_string(), "Saved credential".to_string()),
        ];
        if own {
            v.push(("own".to_string(), OWN_CREDENTIAL_NAME.to_string()));
        }
        v
    };
    // Follows the vault: a credential made meanwhile shows at once.
    let creds = move || ctx.with_ws_tracked(credential_choices).unwrap_or_default();
    let saved_options = move || {
        let mut v = vec![(String::new(), "Choose a credential".to_string())];
        v.extend(creds().into_iter().map(|(id, t)| (id.0.to_string(), t)));
        v
    };
    // "Admin · From folder “Lab” · user root · Password in vault": the
    // name, then where it comes from.
    let card = move || {
        let text = inh.get().map(|i| i.credential).unwrap_or_default();
        match text.split_once(" \u{b7} ") {
            Some((name, rest)) => (name.to_string(), rest.to_string()),
            None => (text, String::new()),
        }
    };
    view! {
        <div class="field-group">
            {segments("Sign in as", s.cred, modes, &[], None, None)}
            <Show when=move || !kind.is_many() && s.cred.get() == "inherit">
                <div class="inherit-card">
                    <div class="card-text">
                        <span class="card-title">{move || card().0}</span>
                        <span class="caption">{move || card().1}</span>
                    </div>
                    {move || kind.above().map(|f| view! {
                        <button
                            type="button"
                            class="ghost"
                            on:click=move |_| ctx.open(Dialog::Folder { id: Some(f), parent: None })
                        >
                            "Edit folder"
                        </button>
                    })}
                </div>
            </Show>
            <Show when=move || s.cred.get() == "saved">
                <div class="with-button">
                    {choice("Saved credential", s.saved, saved_options)}
                    <button
                        type="button"
                        class="secondary"
                        prop:disabled=move || s.saved.get().is_empty()
                        on:click=move |_| {
                            if let Some(id) = crate::editors::parse_id(&s.saved.get_untracked()) {
                                ctx.open(Dialog::Credential(Some(CredentialId(id))));
                            }
                        }
                    >
                        "Edit credential\u{2026}"
                    </button>
                </div>
                <NewCredentialInline chosen=s.saved />
            </Show>
            <Show when=move || s.cred.get() == "own">
                {segments(
                    "Signs in with",
                    s.own_kind,
                    || vec![
                        ("password".to_string(), "Password".to_string()),
                        ("ask".to_string(), "Ask each time".to_string()),
                    ],
                    &[],
                    None,
                    None,
                )}
                <div class="row2">
                    <label>
                        "Username"
                        <input
                            type="text"
                            autocomplete="off"
                            spellcheck="false"
                            prop:value=move || s.own_user.get()
                            on:input=move |ev| s.own_user.set(event_target_value(&ev))
                        />
                    </label>
                    <Show when=move || s.own_kind.get() == "password">
                        <label>
                            "Password"
                            <input
                                type="password"
                                autocomplete="new-password"
                                node_ref=s.own_pw
                                placeholder=if s.own_has_pw { "Leave empty to keep the saved password" } else { "" }
                            />
                        </label>
                    </Show>
                </div>
            </Show>
        </div>
    }
}

/// The sudo password: this one, or the one from the folder. Without any,
/// whether the login password is offered instead.
fn sudo(p: Props) -> impl IntoView {
    let (env, kind, a) = (p.env, p.env.kind, p.about);
    let folder = move || kind.above();
    // Whose it would be without one here. Host defaults hold no password.
    let above = Memo::new(move |_| {
        let at = Layer::Folder { parent: folder() };
        match kind {
            Kind::Workspace => None,
            _ => env.ctx.with_ws_tracked(|w| sudo_above(w, at)).flatten(),
        }
    });
    let own = move || a.sudo_typed.get() || a.about.with(|a| a.sudo_password.is_some());
    let choice = Choice::new(p.form.sudo, |e| {
        (
            super::controls::on_off(e.sudo_autofill.value),
            e.sudo_autofill.source,
        )
    });
    let has_password = !matches!(kind, Kind::Workspace);
    let note = move || {
        if kind.is_many() {
            return ().into_any();
        }
        if own() {
            let back = above.get().map_or("Remove", |s| env.back(s));
            return view! {
                <span class="caption he-note">
                    {env.own()}
                    <button
                        type="button"
                        class="link use-inherited"
                        on:click=move |_| {
                            a.about.update(|a| a.sudo_password = None);
                            a.clear_secrets();
                        }
                    >
                        {back}
                    </button>
                </span>
            }
            .into_any();
        }
        let from = above.get().map(|s| env.from(s)).unwrap_or_default();
        view! { <span class="caption he-note">{from}</span> }.into_any()
    };
    view! {
        <div class="he-stack">
            {has_password.then(|| view! {
                <div class="he-line">
                    {crate::about::sudo_password_field(
                        a,
                        Signal::derive(move || !kind.is_many() && above.get().is_some()),
                    )}
                    {note}
                </div>
            })}
            // A password saved here is offered: nothing more to choose.
            <Show when=move || !own()>
                <div class="he-line">
                    <span class="caption">
                        {move || match above.get() {
                            Some(_) => "Offer it when sudo asks",
                            None => "Offer the login password when sudo asks",
                        }}
                    </span>
                    {switch_ctl(env, "Offer it when sudo asks", choice, Signal::stored(true), None)}
                </div>
            </Show>
        </div>
    }
}

fn device(p: Props) -> impl IntoView {
    let kept = p.form.device_kept.get_value();
    let options = move || {
        let mut v = vec![("auto".to_string(), "Auto-detect".to_string())];
        v.extend(
            look::profile_choices()
                .into_iter()
                .map(|(id, name)| (format!("p:{id}"), name)),
        );
        if let Some(k) = &kept {
            v.push((format!("p:{k}"), format!("{k} (made in the apps)")));
        }
        v
    };
    select_ctl(
        p.env,
        "Device type",
        Choice::new(p.form.device, |e| {
            (
                device_value(&e.device_profile.value),
                e.device_profile.source,
            )
        }),
        options,
        None,
    )
}

/// NAME=value chips, and a field to add one.
fn environment(p: Props) -> impl IntoView {
    let f = p.form;
    let error = p.error;
    let chips = move || {
        f.env
            .get()
            .into_iter()
            .enumerate()
            .map(|(i, (n, v))| {
                chip(format!("{n}={v}"), true, format!("Remove {n}"), move || {
                    f.env.update(|l| {
                        if i < l.len() {
                            l.remove(i);
                        }
                    })
                })
            })
            .collect_view()
    };
    let add = Callback::new(move |text: String| match parse_env(&text) {
        Ok(kv) => {
            error.set(None);
            f.env.update(|l| l.push(kv));
            f.env_input.set(String::new());
        }
        Err(e) => error.set(Some(e.to_string())),
    });
    view! {
        <div class="he-stack">
            <div class="chips">{chips}</div>
            {adder("Environment variables", "NAME=value", "+ Variable", f.env_input, add)}
        </div>
    }
}
