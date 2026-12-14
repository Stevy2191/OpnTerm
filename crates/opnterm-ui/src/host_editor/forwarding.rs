// SPDX-License-Identifier: GPL-3.0-or-later
//! The Forwarding section: one card per port forward (Local, SOCKS or
//! Remote), "Start as a tunnel when OpnTerm opens", and agent forwarding.

use super::controls::small;
use super::*;

impl HostEditor {
    /// Starts a new forward of `kind`.
    pub(super) fn add_forward(&mut self, kind: DraftKind, cx: &mut Context<Self>) {
        let draft = ForwardDraft {
            kind,
            ..ForwardDraft::default()
        };
        let row = Self::forward_fields(&draft, &mut self._subs, cx);
        self.forwards.push(row);
        cx.notify();
    }

    pub(super) fn port_forwards_ctl(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.form.protocol != Protocol::Ssh && self.forwards.is_empty() {
            return small("Port forwarding applies to SSH hosts.", theme).into_any_element();
        }
        let mut col = div().flex().flex_col().gap(px(12.0));
        if self.form.protocol != Protocol::Ssh {
            col = col.child(error_text(
                "These forwards only run for SSH hosts. Change the protocol to SSH or remove them.",
                theme,
            ));
        }
        for (i, f) in self.forwards.iter().enumerate() {
            let mut kind = segments(theme).w(px(285.0));
            for (j, (label, k)) in [
                ("Local (-L)", DraftKind::Local),
                ("SOCKS (-D)", DraftKind::Socks),
                ("Remote (-R)", DraftKind::Remote),
            ]
            .into_iter()
            .enumerate()
            {
                kind = kind.child(
                    segment(("fwd-kind", i * 3 + j), label, f.kind == k, true, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.forwards.get_mut(i) {
                                f.kind = k;
                                if k == DraftKind::Socks {
                                    f.allow_others = false;
                                }
                            }
                            cx.notify();
                        }),
                    ),
                );
            }
            let remote = f.kind == DraftKind::Remote;
            let first = div()
                .flex()
                .flex_row()
                .items_end()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(caption("Type", theme))
                        .child(kind),
                )
                .child(div().w(px(140.0)).child(field(
                    if remote {
                        "Port on the server"
                    } else {
                        "Port on this computer"
                    },
                    f.listen_port.clone(),
                    theme,
                )))
                .child(div().flex_1())
                .child(
                    switch(("fwd-on", i), f.enabled, true, theme).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(f) = this.forwards.get_mut(i) {
                                f.enabled = !f.enabled;
                            }
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button(("fwd-remove", i), "Remove", ButtonKind::Ghost, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if i < this.forwards.len() {
                                this.forwards.remove(i);
                            }
                            cx.notify();
                        }),
                    ),
                );
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(9.0))
                .bg(theme.bg_panel)
                .border_1()
                .border_color(if f.allow_others && f.kind != DraftKind::Socks {
                    theme.warning
                } else {
                    theme.border
                })
                .child(first);
            if f.kind == DraftKind::Socks {
                let port = f.listen_port.read(cx).text().trim().to_string();
                let port = if port.is_empty() {
                    "PORT".to_string()
                } else {
                    port
                };
                card = card.child(caption(
                    format!(
                        "A SOCKS5 proxy at 127.0.0.1:{port}. Programs set to use it reach \
                         whatever the server can reach, and the server looks up the names. It \
                         only listens on this computer."
                    ),
                    theme,
                ));
            } else {
                card = card
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.0))
                            .child(div().flex_1().child(field(
                                if remote {
                                    "Destination host (as this computer sees it)"
                                } else {
                                    "Destination host (as the server sees it)"
                                },
                                f.host.clone(),
                                theme,
                            )))
                            .child(
                                div()
                                    .w(px(100.0))
                                    .child(field("Port", f.port.clone(), theme)),
                            ),
                    )
                    .child(
                        checkbox(
                            ("fwd-others", i),
                            f.allow_others,
                            true,
                            div().child("Allow other computers to connect"),
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.forwards.get_mut(i) {
                                f.allow_others = !f.allow_others;
                            }
                            cx.notify();
                        })),
                    )
                    .when(remote, |d| {
                        d.child(caption(
                            "Connections to this port on the server come back to this \
                             computer, which connects to the destination (localhost is this \
                             computer).",
                            theme,
                        ))
                    })
                    .when(f.allow_others && !remote, |d| {
                        d.child(div().text_size(px(12.0)).text_color(theme.warning).child(
                            "\u{26a0} Listens on every network this computer is on: \
                                     anyone who can reach it can use this forward, with no \
                                     sign-in (like OpenSSH\u{2019}s GatewayPorts).",
                        ))
                    })
                    .when(f.allow_others && remote, |d| {
                        d.child(div().text_size(px(12.0)).text_color(theme.warning).child(
                            "\u{26a0} Listens on every network the server is on: anyone who \
                                     can reach the server can use this forward, with no \
                                     sign-in. The server must allow it (GatewayPorts \
                                     clientspecified); otherwise it listens on the server only.",
                        ))
                    });
            }
            col = col.child(card);
        }
        col = col.child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    button("fwd-add-local", "+ Local -L", ButtonKind::Secondary, theme).on_click(
                        cx.listener(|this, _, _, cx| this.add_forward(DraftKind::Local, cx)),
                    ),
                )
                .child(
                    button(
                        "fwd-add-remote",
                        "+ Remote -R",
                        ButtonKind::Secondary,
                        theme,
                    )
                    .on_click(
                        cx.listener(|this, _, _, cx| this.add_forward(DraftKind::Remote, cx)),
                    ),
                )
                .child(
                    button("fwd-add-socks", "+ SOCKS -D", ButtonKind::Secondary, theme).on_click(
                        cx.listener(|this, _, _, cx| this.add_forward(DraftKind::Socks, cx)),
                    ),
                ),
        );
        if !self.forwards.is_empty() && self.form.protocol == Protocol::Ssh {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        checkbox(
                            "fwd-autostart",
                            self.form.settings.start_tunnels,
                            true,
                            div().child("Start as a tunnel when OpnTerm opens"),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.form.settings.start_tunnels = !this.form.settings.start_tunnels;
                            cx.notify();
                        })),
                    )
                    .child(caption(
                        "It starts once the vault is unlocked and reconnects by itself when \
                         the connection drops. Importing a host always turns this off.",
                        theme,
                    )),
            );
        }
        col.into_any_element()
    }
}
