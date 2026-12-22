// SPDX-License-Identifier: GPL-3.0-or-later
//! The Forwarding section: the host's port forwards, each with its own
//! on/off, the tunnels the server keeps for it, and agent forwarding.

use super::Props;
use leptos::prelude::*;
use opnterm_web_core::core::model::Protocol;
use opnterm_web_core::host_editor::RowId;

pub(super) fn control(id: RowId, p: Props) -> AnyView {
    match id {
        RowId::PortForwards => port_forwards(p).into_any(),
        RowId::AgentForwardingMirror => super::connection::agent_forwarding(p).into_any(),
        _ => ().into_any(),
    }
}

fn port_forwards(p: Props) -> impl IntoView {
    let f = p.form;
    let list = move || {
        f.forwards
            .get()
            .into_iter()
            .enumerate()
            .map(|(i, fw)| {
                let name = fw.describe();
                let aria = format!("Forward {name}");
                let others = fw.listens_for_others();
                let on = fw.enabled;
                view! {
                    <div class="he-forward" class:off=!on>
                        <input
                            type="checkbox"
                            role="switch"
                            class="switch"
                            aria-label=aria
                            prop:checked=on
                            on:change=move |_| f.forwards.update(|l| {
                                if let Some(x) = l.get_mut(i) {
                                    x.enabled = !x.enabled;
                                }
                            })
                        />
                        <span class="mono he-forward-name">{name}</span>
                        {others.then(|| view! {
                            <span class="pill warn">"Listens on every network"</span>
                        })}
                        <button
                            type="button"
                            class="ghost"
                            on:click=move |_| f.forwards.update(|l| {
                                if i < l.len() {
                                    l.remove(i);
                                }
                            })
                        >
                            "Remove"
                        </button>
                    </div>
                }
            })
            .collect_view()
    };
    let note = move || {
        let n = f.forwards.with(Vec::len);
        match n {
            0 => "This host has no port forwards for the apps.".to_string(),
            1 => "1 port forward for the apps. Turn it off to keep it without starting it."
                .to_string(),
            n => format!(
                "{n} port forwards for the apps. Turn one off to keep it without starting it."
            ),
        }
    };
    let tunnels = match (p.existing, p.proto.get_untracked()) {
        (true, Protocol::Ssh) => view! { <crate::tunnels::HostTunnels host=p.host_id /> }.into_any(),
        (true, _) => view! { <p class="caption">"Tunnels go through SSH hosts only."</p> }.into_any(),
        (false, _) => view! {
            <p class="caption">"Save the host first; then tunnels on the server can be added here."</p>
        }
        .into_any(),
    };
    view! {
        <div class="he-stack">
            <p class="caption">
                "Port forwards start in the apps when a terminal tab to this host connects. A web \
                 page can\u{2019}t listen on a port, so here a tunnel on the OpnTerm server stands \
                 in for one."
            </p>
            <div class="he-forwards">{list}</div>
            <p class="muted">{note}</p>
            {tunnels}
        </div>
    }
}
