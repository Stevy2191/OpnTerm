// SPDX-License-Identifier: GPL-3.0-or-later
//! WireGuard networks in the app: how a connection to a host gets its
//! [`Dialer`], and Settings > Networks.

use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, prelude::*, px,
};
use opnterm_connect::{Dialer, NetworkStatus, shared_manager};
use opnterm_core::files::bytes_text;
use opnterm_core::ids::{NetworkId, WorkspaceId};
use opnterm_core::network::{Network, UseNetwork};
use opnterm_state::account::ago_text;
use opnterm_state::networks::{USE_CHOICES, delete_text, network_users};
use opnterm_state::{AppData, ConnectPlan};

use crate::dialogs::ConfirmDialog;
use crate::modal::ModalLayer;
use crate::network_dialogs::{AddDeviceDialog, AddNetworkDialog};
use crate::offload::spawn_async;
use crate::theme::Theme;
use crate::widgets::{ButtonKind, button, caption, disabled, error_text, segment, segments};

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
            for listed in w.networks {
                out = out.child(self.card(i, w.id, listed, cx, &theme));
                i += 1;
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
