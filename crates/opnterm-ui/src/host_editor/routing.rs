// SPDX-License-Identifier: GPL-3.0-or-later
//! The Routing section: where SSH opens from, the jump hosts in order, the
//! WireGuard network, the proxy command and server sessions.

use opnterm_core::model::{Route, ServerSessions};
use opnterm_state::networks::{network_choices, network_outcome};

use super::controls::{acc, note, select_ctl, small};
use super::rows::{Ctx, line};
use super::*;

impl HostEditor {
    /// "Open SSH from": Automatic, This device or Through a server. Only a
    /// server workspace has a server to go through.
    pub(super) fn open_ssh_from_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let server = ctx.server_workspace();
        let a = acc!(Route, route);
        let cur = self.form.settings.route.clone();
        let route = match &cur {
            Inheritable::Value(r) => *r,
            Inheritable::Inherit => (a.pick)(&ctx.resolved(a.field)).value,
        };
        let automatic = self.form.settings.about.automatic;
        let selected = if automatic {
            0
        } else if route == Route::ViaServer {
            2
        } else {
            1
        };
        let needs_server = theme.strings.get("needs_server", false).to_string();
        let mut track = segments(theme).max_w_full();
        for (i, label) in ["Automatic", "This device", "Through a server"]
            .into_iter()
            .enumerate()
        {
            let seg = segment(("open-ssh-from", i), label, selected == i, server, theme);
            track = track.child(if server {
                seg.on_click(cx.listener(move |this, _, _, cx| {
                    let s = &mut this.form.settings;
                    s.about.automatic = i == 0;
                    match i {
                        1 => s.route = Inheritable::Value(Route::Direct),
                        2 => s.route = Inheritable::Value(Route::ViaServer),
                        _ => {}
                    }
                    this.test = TestState::Idle;
                    cx.notify();
                }))
            } else {
                seg.tooltip(tooltip(needs_server.clone()))
            });
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(track)
            .child(if server {
                note(a, &cur, ctx, theme, cx)
            } else {
                small(format!("({needs_server})"), theme).into_any_element()
            })
            .into_any_element()
    }

    /// Jump hosts: the first one, then the ones after it.
    pub(super) fn jump_hosts_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ws, snap) = (&ctx.ws, &ctx.snap);
        let preview = &ctx.preview;
        let me = preview.id;
        let a = acc!(JumpHost, jump_host);
        let ie = ctx.resolved(a.field);
        let name_of = |id: Option<HostId>| -> String {
            match id {
                Some(id) if id != me => snap
                    .hosts
                    .iter()
                    .find(|h| h.id == id)
                    .map_or_else(|| "a deleted host".to_string(), |h| h.name.clone()),
                _ => "Direct connection".to_string(),
            }
        };
        let cur = self.form.settings.jump_host.clone();
        let value = match &cur {
            Inheritable::Inherit => name_of(ie.jump_host.value),
            Inheritable::Value(None) => "Direct connection".to_string(),
            Inheritable::Value(Some(id)) => name_of(Some(*id)),
        };
        let mut items = vec![DropdownItem::new(
            "Direct connection",
            cur == Inheritable::Value(None),
            cx.listener(|this, _, _, cx| {
                this.form.settings.jump_host = Inheritable::Value(None);
                this.test = TestState::Idle;
                this.set_dropdown(None, cx);
            }),
        )];
        let mut hosts: Vec<&Host> = snap
            .hosts
            .iter()
            .filter(|h| h.protocol == Protocol::Ssh && h.id != me)
            .collect();
        hosts.sort_by_key(|h| h.name.to_lowercase());
        for h in hosts {
            let id = h.id;
            items.push(DropdownItem::new(
                h.name.clone(),
                cur == Inheritable::Value(Some(id)),
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.jump_host = Inheritable::Value(Some(id));
                    this.test = TestState::Idle;
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        items.push(DropdownItem::new(
            "Use inherited",
            cur == Inheritable::Inherit,
            cx.listener(|this, _, _, cx| {
                this.form.settings.jump_host = Inheritable::Inherit;
                this.test = TestState::Idle;
                this.set_dropdown(None, cx);
            }),
        ));
        let weak = cx.weak_entity();
        let dd = dropdown(
            "jump-host",
            value,
            self.open_dropdown == Some("jump-host"),
            true,
            items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("jump-host"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        );
        let has_first = match &cur {
            Inheritable::Value(v) => v.is_some(),
            Inheritable::Inherit => ie.jump_host.value.is_some_and(|id| id != me),
        };
        let then = self.then_through(snap, has_first, theme, cx);
        let outcome = match jump_preview(preview, snap, ws) {
            Ok(v) if v.is_empty() => caption("Connects directly.", theme),
            Ok(v) => caption(format!("Connects through {}.", v.join(", then ")), theme),
            Err(e) => error_text(format!("Cannot connect this way: {e}."), theme),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                line()
                    .child(div().w(px(230.0)).child(dd))
                    .child(note(a, &cur, ctx, theme, cx)),
            )
            .children(then)
            .child(outcome)
            .into_any_element()
    }

    /// The WireGuard network the connection goes through.
    pub(super) fn network_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snap = &ctx.snap;
        let options: Vec<_> = network_choices(&snap.networks);
        let cur = self.form.settings.network.clone();
        let dd = select_ctl(
            acc!(Network, network),
            &cur,
            self.open_dropdown,
            options,
            ctx,
            theme,
            cx,
        );
        let outcome = network_outcome(&ctx.now(), &snap.networks);
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(dd)
            .child(caption(outcome, theme))
            .into_any_element()
    }

    /// A command on this computer that carries the connection.
    pub(super) fn proxy_command_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ws, snap) = (&ctx.ws, &ctx.snap);
        let a = acc!(ProxyCommand, proxy_command);
        let ie = ctx.resolved(a.field);
        let inherited = match &ie.proxy_command.value {
            Some(c) => c.clone(),
            None => "none".to_string(),
        };
        let mut modes = segments(theme).w(px(300.0));
        for (j, (label, mode)) in [
            ("Use inherited", ProxyMode::Inherit),
            ("None", ProxyMode::Off),
            ("Command", ProxyMode::Command),
        ]
        .into_iter()
        .enumerate()
        {
            modes = modes.child(
                segment(
                    ("proxy-mode", j),
                    label,
                    self.proxy_mode == mode,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.proxy_mode = mode;
                    this.test = TestState::Idle;
                    cx.notify();
                })),
            );
        }
        // A host reached through a jump host does not use its own command.
        let through_jump = jump_preview(&ctx.preview, snap, ws).is_ok_and(|v| !v.is_empty());
        let mut col = div().flex().flex_col().gap(px(6.0)).child(modes);
        col = match self.proxy_mode {
            ProxyMode::Inherit => col.child(small(
                format!(
                    "{inherited}, {}",
                    from_text(&ie.proxy_command.source, &snap.folders)
                ),
                theme,
            )),
            ProxyMode::Off => col,
            ProxyMode::Command => col.child(self.proxy_command.clone()).child(caption(
                "%h is the address, %p the port and %r the user name. A command runs only \
                     after you approve it on this computer.",
                theme,
            )),
        };
        let uses_one = match self.proxy_mode {
            ProxyMode::Inherit => ie.proxy_command.value.is_some(),
            ProxyMode::Off => false,
            ProxyMode::Command => true,
        };
        if uses_one && through_jump {
            col = col.child(caption(
                "Not used while this host connects through a jump host: the first jump host \
                 uses its own proxy command instead.",
                theme,
            ));
        }
        col.into_any_element()
    }

    /// Server sessions (server workspaces only). Handing the server more
    /// than before asks first.
    pub(super) fn server_sessions_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(ServerSessions, server_sessions);
        let inherited = (a.pick)(&ctx.resolved(a.field)).value;
        let cur = self.form.settings.server_sessions.clone();
        let now = match &cur {
            Inheritable::Inherit => inherited,
            Inheritable::Value(v) => *v,
        };
        let mut items: Vec<DropdownItem> = [
            ServerSessions::Off,
            ServerSessions::PerSession,
            ServerSessions::Stored,
        ]
        .into_iter()
        .map(|v| {
            DropdownItem::new(
                v.label(),
                cur == Inheritable::Value(v),
                cx.listener(move |this, _, _, cx| {
                    this.set_dropdown(None, cx);
                    this.choose_server_sessions(Inheritable::Value(v), inherited, cx)
                }),
            )
        })
        .collect();
        items.push(DropdownItem::new(
            "Use inherited",
            cur == Inheritable::Inherit,
            cx.listener(move |this, _, _, cx| {
                this.set_dropdown(None, cx);
                this.choose_server_sessions(Inheritable::Inherit, inherited, cx)
            }),
        ));
        let weak = cx.weak_entity();
        let dd = dropdown(
            "server_sessions",
            now.label(),
            self.open_dropdown == Some("server_sessions"),
            true,
            items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("server_sessions"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        );
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                line()
                    .child(div().w(px(230.0)).child(dd))
                    .child(note(a, &cur, ctx, theme, cx)),
            )
            .child(caption(now.explanation(), theme))
            .into_any_element()
    }

    /// Sets the server-sessions choice; one that hands the server more than
    /// before asks first.
    fn choose_server_sessions(
        &mut self,
        value: Inheritable<ServerSessions>,
        inherited: ServerSessions,
        cx: &mut Context<Self>,
    ) {
        let before = match &self.form.settings.server_sessions {
            Inheritable::Inherit => inherited,
            Inheritable::Value(v) => *v,
        };
        let after = match &value {
            Inheritable::Inherit => inherited,
            Inheritable::Value(v) => *v,
        };
        let more = after.hands_over_more(before);
        let Some((title, body, action)) = after.confirmation(false).filter(|_| more) else {
            self.form.settings.server_sessions = value;
            cx.notify();
            return;
        };
        let editor = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                title,
                body,
                action,
                move |cx| {
                    let value = value.clone();
                    let _ = editor.update(cx, |this, cx| {
                        this.form.settings.server_sessions = value;
                        cx.notify();
                    });
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }
}
