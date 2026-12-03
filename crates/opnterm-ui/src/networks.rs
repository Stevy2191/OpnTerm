// SPDX-License-Identifier: GPL-3.0-or-later
//! WireGuard networks in the app: how a connection to a host gets its
//! [`Dialer`], and Settings > Networks.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, prelude::*, px,
};
use opnterm_connect::{Dialer, NetworkStatus, TestStep, shared_manager, test_network};
use opnterm_core::files::bytes_text;
use opnterm_core::ids::{NetworkId, WorkspaceId};
use opnterm_core::model::Inheritable;
use opnterm_core::network::{Network, UseNetwork};
use opnterm_state::account::ago_text;
use opnterm_state::host_draft::effective;
use opnterm_state::networks::{USE_CHOICES, delete_text, network_choices, network_users};
use opnterm_state::{AppData, ConnectPlan};

use crate::dialogs::ConfirmDialog;
use crate::modal::ModalLayer;
use crate::network_dialogs::{AddDeviceDialog, AddNetworkDialog};
use crate::offload::spawn_async;
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, button, caption, disabled, dropdown, error_text, segment, segments,
};

/// How `plan`'s first connection is made: directly, or through its
/// network with this device's key (read from the vault now, never kept
/// in the plan).
pub fn dialer(data: &AppData, plan: &ConnectPlan) -> Dialer {
    match plan.network() {
        None => Dialer::Direct,
        Some(network) => {
            let key = data
                .network_key(plan.host.workspace, network.id)
                .ok()
                .flatten();
            Dialer::network(network.clone(), key)
        }
    }
}

/// How often the section redraws, for the status and "last handshake".
const REFRESH: Duration = Duration::from_secs(1);

/// The colour of a network's status dot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Up,
    Busy,
    Stopped,
    Failed,
}

/// A network's status in words, and its dot. `now`: the time to count
/// "last handshake" from.
pub fn status_text(status: &NetworkStatus, now: SystemTime) -> (Tone, String) {
    let secs = |t: SystemTime| {
        t.duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    };
    match status {
        NetworkStatus::Stopped => (Tone::Stopped, "Stopped".into()),
        NetworkStatus::Handshaking => (Tone::Busy, "Connecting\u{2026}".into()),
        NetworkStatus::Up(stats) => {
            let handshake = match stats.last_handshake {
                Some(t) => format!("last handshake {}", ago_text(secs(now), secs(t))),
                None => "no handshake yet".into(),
            };
            (
                Tone::Up,
                format!(
                    "Up \u{b7} {handshake} \u{b7} {} in, {} out",
                    bytes_text(stats.bytes_in),
                    bytes_text(stats.bytes_out)
                ),
            )
        }
        NetworkStatus::Failed(why) => (Tone::Failed, format!("Failed: {why}")),
    }
}

/// One network as the section lists it.
struct Listed {
    network: Network,
    /// This device has a key for it.
    has_key: bool,
    /// "2 hosts and 1 folder", if anything names it.
    used_by: Option<String>,
}

/// Settings > Networks: each unlocked workspace's networks, their status,
/// and "Use this network".
pub struct NetworksPane {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    error: Option<String>,
    /// The networks this device has a key for. Read from the vault when the
    /// data changes, not on every redraw.
    keys: HashSet<NetworkId>,
    _refresh: Task<()>,
    _data: Subscription,
    /// Networks whose "Add this device" sheet opened by itself already
    /// (once each while Settings is open, so "Later" sticks).
    offered: HashSet<NetworkId>,
    /// Test runs, by network.
    tests: HashMap<NetworkId, TestRun>,
    /// The host each network's Test also connects to.
    test_hosts: HashMap<NetworkId, TestHost>,
    /// The network whose "Also connect to" menu is open.
    menu: Option<NetworkId>,
}

/// A host for the Test to connect to.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TestHost {
    name: String,
    address: String,
    port: u16,
}

/// A Test run and its steps so far.
#[derive(Default)]
struct TestRun {
    steps: Vec<TestStep>,
    running: bool,
}

/// The workspace's hosts that reach `network`'s hosts through it (by
/// their effective setting), by name.
fn hosts_using(d: &AppData, ws: WorkspaceId, network: NetworkId) -> Vec<TestHost> {
    let (Some(snap), Some(w)) = (d.snapshot(ws), d.workspaces().iter().find(|w| w.id == ws)) else {
        return Vec::new();
    };
    let mut out: Vec<TestHost> = snap
        .hosts
        .iter()
        .filter(|h| effective(h, snap, w).network.value == Some(network))
        .map(|h| TestHost {
            name: h.name.clone(),
            address: h.address.clone(),
            port: h.port.or(h.protocol.default_port()).unwrap_or(22),
        })
        .collect();
    out.sort_by_key(|h| h.name.to_lowercase());
    out
}

/// The networks of unlocked workspaces that this device has a key for.
fn keys_of(d: &AppData) -> HashSet<NetworkId> {
    d.workspaces()
        .iter()
        .flat_map(|w| {
            d.networks(w.id)
                .iter()
                .filter(|n| matches!(d.network_key(w.id, n.id), Ok(Some(_))))
                .map(|n| n.id)
                .collect::<Vec<_>>()
        })
        .collect()
}

impl NetworksPane {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let refresh = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let keys = keys_of(data.read(cx));
        let observed = cx.observe(&data, |this, data, cx| {
            this.keys = keys_of(data.read(cx));
            cx.notify();
        });
        NetworksPane {
            data,
            modals,
            error: None,
            keys,
            _refresh: refresh,
            _data: observed,
            offered: HashSet::new(),
            tests: HashMap::new(),
            test_hosts: HashMap::new(),
            menu: None,
        }
    }

    fn set_use(&mut self, mut network: Network, use_when: UseNetwork, cx: &mut Context<Self>) {
        network.use_when = use_when;
        self.error = self
            .data
            .update(cx, |d, cx| {
                let r = d.save_network(&network);
                cx.notify();
                r
            })
            .err()
            .map(|e| format!("Could not save: {e}"));
        cx.notify();
    }

    fn add_network(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        let (data, modals) = (self.data.clone(), self.modals.clone());
        let view = cx.new(|cx| AddNetworkDialog::new(data, modals, ws, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn show_device(&mut self, ws: WorkspaceId, id: NetworkId, cx: &mut Context<Self>) {
        self.offered.insert(id);
        let data = self.data.clone();
        let view = cx.new(|cx| AddDeviceDialog::new(data, ws, id, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Sets the network every host of `ws` uses unless a folder or the
    /// host sets its own.
    fn set_default(&mut self, ws: WorkspaceId, id: Option<NetworkId>, cx: &mut Context<Self>) {
        let saved = self.data.update(cx, |d, cx| {
            let Some(mut defaults) = d
                .workspaces()
                .iter()
                .find(|w| w.id == ws)
                .map(|w| w.defaults.clone())
            else {
                return Ok(());
            };
            defaults.network = match id {
                Some(id) => Inheritable::Value(Some(id)),
                None => Inheritable::Inherit,
            };
            let r = d.save_workspace_defaults(ws, &defaults);
            cx.notify();
            r
        });
        self.error = saved.err().map(|e| format!("Could not save: {e}"));
        cx.notify();
    }

    /// `k`: a number unique to this workspace in the section, for ids.
    fn workspace_default(
        &self,
        k: usize,
        ws: WorkspaceId,
        current: Option<NetworkId>,
        networks: &[Network],
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let mut choice = segments(theme);
        for (j, (label, id)) in network_choices(networks).into_iter().enumerate() {
            choice = choice.child(
                segment(
                    ("network-default", k * 1000 + j),
                    label,
                    current == id,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_default(ws, id, cx))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .py(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(16.0))
                    .child(div().flex_shrink_0().child("Hosts in this workspace use"))
                    .child(choice),
            )
            .child(caption(
                "Unless a folder or the host sets its own Network (in the host editor\u{2019}s \
                 advanced settings).",
                theme,
            ))
    }

    /// Runs the Test for `network`, showing each step as it ends.
    fn test(&mut self, ws: WorkspaceId, network: Network, cx: &mut Context<Self>) {
        let id = network.id;
        if self.tests.get(&id).is_some_and(|t| t.running) {
            return;
        }
        let key = self.data.read(cx).network_key(ws, id).ok().flatten();
        let host = self.test_hosts.get(&id).cloned();
        self.tests.insert(
            id,
            TestRun {
                steps: Vec::new(),
                running: true,
            },
        );
        let (tx, rx) = async_channel::unbounded();
        let done = spawn_async(cx, async move {
            let target = host.as_ref().map(|h| (h.address.as_str(), h.port));
            test_network(&shared_manager(), &network, key.as_ref(), target, |step| {
                let _ = tx.try_send(step);
            })
            .await;
        });
        cx.spawn(async move |this, cx| {
            while let Ok(step) = rx.recv().await {
                let pushed = this.update(cx, |v, cx| {
                    if let Some(t) = v.tests.get_mut(&id) {
                        t.steps.push(step);
                    }
                    cx.notify();
                });
                if pushed.is_err() {
                    return;
                }
            }
            let _ = done.recv().await;
            let _ = this.update(cx, |v, cx| {
                if let Some(t) = v.tests.get_mut(&id) {
                    t.running = false;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// "Test" with the host it also connects to, and the steps so far.
    fn test_row(
        &self,
        i: usize,
        ws: WorkspaceId,
        n: &Network,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let id = n.id;
        let run = self.tests.get(&id);
        let running = run.is_some_and(|t| t.running);
        let chosen = self.test_hosts.get(&id);
        let open = self.menu == Some(id);
        // The hosts are worked out only while the menu is open.
        let mut items = vec![DropdownItem::new(
            "No host (handshake only)",
            chosen.is_none(),
            cx.listener(move |this, _, _, cx| {
                this.test_hosts.remove(&id);
                this.menu = None;
                cx.notify();
            }),
        )];
        if open {
            for h in hosts_using(self.data.read(cx), ws, id) {
                let selected = chosen == Some(&h);
                let label = format!("{} ({}:{})", h.name, h.address, h.port);
                items.push(DropdownItem::new(
                    label,
                    selected,
                    cx.listener(move |this, _, _, cx| {
                        this.test_hosts.insert(id, h.clone());
                        this.menu = None;
                        cx.notify();
                    }),
                ));
            }
        }
        let value = chosen.map_or("No host (handshake only)".to_string(), |h| {
            format!("Also connect to {}", h.name)
        });
        let weak = cx.weak_entity();
        let menu = dropdown(
            format!("network-test-host-{i}"),
            value,
            open,
            !running,
            items,
            cx.listener(move |this, _, _, cx| {
                this.menu = if this.menu == Some(id) {
                    None
                } else {
                    Some(id)
                };
                cx.notify();
            }),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this.menu == Some(id) {
                        this.menu = None;
                        cx.notify();
                    }
                });
            },
            theme,
        );
        let button = button(
            ("network-test", i),
            if running { "Testing\u{2026}" } else { "Test" },
            ButtonKind::Secondary,
            theme,
        )
        .h(px(30.0));
        let network = n.clone();
        let button = if running {
            disabled(button)
        } else {
            button.on_click(cx.listener(move |this, _, _, cx| this.test(ws, network.clone(), cx)))
        };
        let mut steps = div().flex().flex_col().gap(px(2.0));
        for step in run.map(|r| r.steps.as_slice()).unwrap_or_default() {
            let (mark, text, color) = match &step.result {
                Ok(t) => ("\u{2713}", format!("{}: {t}", step.what), theme.success),
                Err(e) => ("\u{2717}", format!("{}: {e}", step.what), theme.danger),
            };
            steps = steps.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.0))
                    .child(div().text_color(color).child(mark))
                    .child(caption(text, theme)),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(button)
                    .child(div().w(px(320.0)).child(menu)),
            )
            .child(steps)
    }

    fn stop(&mut self, id: NetworkId, cx: &mut Context<Self>) {
        let _ = spawn_async(cx, async move { shared_manager().stop(id).await });
        cx.notify();
    }

    fn confirm_delete(&mut self, ws: WorkspaceId, network: Network, cx: &mut Context<Self>) {
        let (body, data) = {
            let d = self.data.read(cx);
            let defaults = d
                .workspaces()
                .iter()
                .find(|w| w.id == ws)
                .map(|w| &w.defaults.network);
            let users = d
                .snapshot(ws)
                .map(|s| network_users(s, defaults, network.id))
                .unwrap_or_default();
            (delete_text(&network.name, users), self.data.clone())
        };
        let id = network.id;
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Delete the network \u{201c}{}\u{201d}?", network.name),
                body,
                "Delete",
                move |cx| {
                    let _ = spawn_async(cx, async move { shared_manager().stop(id).await });
                    data.update(cx, |d, cx| {
                        let r = d.delete_network(ws, id);
                        cx.notify();
                        r
                    })
                    .map_err(|e| e.to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn card(
        &self,
        i: usize,
        ws: WorkspaceId,
        listed: Listed,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let Listed {
            network: n,
            has_key,
            used_by,
        } = listed;
        let n = &n;
        let status = shared_manager().status(n.id).borrow().clone();
        let (tone, text) = status_text(&status, SystemTime::now());
        let color = match tone {
            Tone::Up => theme.success,
            Tone::Busy => theme.warning,
            Tone::Stopped => theme.text_muted,
            Tone::Failed => theme.danger,
        };
        let running = matches!(status, NetworkStatus::Up(_) | NetworkStatus::Handshaking);

        let mut choices = segments(theme);
        for (j, (choice, label, _)) in USE_CHOICES.into_iter().enumerate() {
            let network = n.clone();
            choices = choices.child(
                segment(
                    ("network-use", i * 2 + j),
                    label,
                    n.use_when == choice,
                    true,
                    theme,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.set_use(network.clone(), choice, cx)),
                ),
            );
        }
        let explain = USE_CHOICES
            .iter()
            .find(|(c, _, _)| *c == n.use_when)
            .map_or("", |(_, _, e)| e);

        let mut actions = div().flex().gap(px(8.0));
        let id = n.id;
        actions = actions.child(
            button(
                ("network-device", i),
                if has_key {
                    "This device\u{2026}"
                } else {
                    "Add this device\u{2026}"
                },
                ButtonKind::Secondary,
                theme,
            )
            .h(px(28.0))
            .on_click(cx.listener(move |this, _, _, cx| this.show_device(ws, id, cx))),
        );
        if running {
            let id = n.id;
            actions = actions.child(
                button(("network-stop", i), "Stop", ButtonKind::Secondary, theme)
                    .h(px(28.0))
                    .on_click(cx.listener(move |this, _, _, cx| this.stop(id, cx))),
            );
        }
        let network = n.clone();
        actions = actions.child(
            button(
                ("network-delete", i),
                "Delete\u{2026}",
                ButtonKind::Secondary,
                theme,
            )
            .h(px(28.0))
            .on_click(
                cx.listener(move |this, _, _, cx| this.confirm_delete(ws, network.clone(), cx)),
            ),
        );

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .py(px(12.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().size(px(9.0)).rounded_full().flex_shrink_0().bg(color))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(n.name.clone()),
                    )
                    .child(caption(n.peer.endpoint.clone(), theme))
                    .child(div().flex_1())
                    .child(actions),
            )
            .child(caption(text, theme).when(tone == Tone::Failed, |d| d.text_color(color)))
            .children((!has_key).then(|| {
                caption(
                    "This device has no key for this network yet, so hosts set to it cannot \
                     connect from here.",
                    theme,
                )
                .text_color(theme.warning)
            }))
            .children(used_by.map(|u| caption(format!("Used by {u}."), theme)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(16.0))
                    .child(div().flex_shrink_0().child("Use this network"))
                    .child(choices),
            )
            .child(caption(explain.to_string(), theme))
            .child(self.test_row(i, ws, n, cx, theme))
    }
}

impl Render for NetworksPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        // What each workspace shows, read first: the cards need `cx`.
        struct Shown {
            id: WorkspaceId,
            name: String,
            locked: bool,
            networks: Vec<Listed>,
            /// The workspace's own default (`Inherit`: none).
            default: Option<NetworkId>,
        }
        let shown: Vec<Shown> = {
            let d = self.data.read(cx);
            d.workspaces()
                .iter()
                .map(|w| {
                    let networks = d
                        .networks(w.id)
                        .iter()
                        .map(|n| {
                            let has_key = self.keys.contains(&n.id);
                            let users = d
                                .snapshot(w.id)
                                .map(|s| network_users(s, Some(&w.defaults.network), n.id))
                                .unwrap_or_default();
                            Listed {
                                network: n.clone(),
                                has_key,
                                used_by: users.text(),
                            }
                        })
                        .collect();
                    Shown {
                        id: w.id,
                        name: w.name.clone(),
                        locked: !d.is_unlocked(w.id),
                        networks,
                        default: w.defaults.network.value().copied().flatten(),
                    }
                })
                .collect()
        };
        // A network synced from another device, with no key here yet: its
        // "Add this device" sheet opens by itself, once.
        let keyless = shown.iter().find_map(|w| {
            w.networks
                .iter()
                .find(|l| !l.has_key && !self.offered.contains(&l.network.id))
                .map(|l| (w.id, l.network.id))
        });
        if let Some((ws, id)) = keyless {
            self.offered.insert(id);
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |v, cx| v.show_device(ws, id, cx));
            })
            .detach();
        }
        let first_unlocked = shown.iter().find(|w| !w.locked).map(|w| w.id);
        let many = shown.len() > 1;
        let mut out = div().flex().flex_col().child(caption(
            "Reach hosts on your home or work network while away, through your own WireGuard \
             router. Each device has its own key, which never leaves it.",
            &theme,
        ));
        let add = button(
            "network-add",
            "Add network\u{2026}",
            ButtonKind::Primary,
            &theme,
        )
        .h(px(30.0));
        out = out.child(div().flex().py(px(10.0)).child(match first_unlocked {
            Some(ws) => add.on_click(cx.listener(move |this, _, _, cx| this.add_network(ws, cx))),
            None => disabled(add),
        }));
        let mut i = 0;
        for w in shown {
            if many {
                out = out.child(
                    div()
                        .pt(px(16.0))
                        .pb(px(2.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(w.name.clone()),
                );
            }
            if w.locked {
                out = out.child(caption("Locked: unlock it to see its networks.", &theme));
                continue;
            }
            if w.networks.is_empty() {
                out = out.child(caption("No networks yet.", &theme).py(px(6.0)));
            }
            let has_networks = !w.networks.is_empty();
            let choices: Vec<Network> = w.networks.iter().map(|l| l.network.clone()).collect();
            for listed in w.networks {
                out = out.child(self.card(i, w.id, listed, cx, &theme));
                i += 1;
            }
            if has_networks {
                out = out.child(self.workspace_default(i, w.id, w.default, &choices, cx, &theme));
            }
        }
        out.children(
            self.error
                .clone()
                .map(|e| error_text(e, &theme).pt(px(8.0))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_connect::network::TunnelStats;

    #[test]
    fn status_in_words() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert_eq!(
            status_text(&NetworkStatus::Stopped, now),
            (Tone::Stopped, "Stopped".into())
        );
        let up = NetworkStatus::Up(TunnelStats {
            last_handshake: Some(now - Duration::from_secs(150)),
            bytes_in: 2_500_000,
            bytes_out: 900,
        });
        assert_eq!(
            status_text(&up, now),
            (
                Tone::Up,
                "Up \u{b7} last handshake 2 min ago \u{b7} 2.5 MB in, 900 bytes out".into()
            )
        );
        assert_eq!(
            status_text(&NetworkStatus::Failed("No handshake".into()), now).1,
            "Failed: No handshake"
        );
    }
}
