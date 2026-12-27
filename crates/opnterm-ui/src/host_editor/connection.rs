// SPDX-License-Identifier: GPL-3.0-or-later
//! The Basics (protocol, name and folder, address and port, how the host
//! signs in, the sudo password) and the device type and SSH options.

use opnterm_core::model::WinRmLink;
use opnterm_core::winrm_text::{HTTP_WARNING, USE_HTTP};
use opnterm_state::{device_choices_in, device_label_in, inherited_credential_card};

use super::controls::{acc, chip, chips, select_ctl, small, switch_ctl};
use super::rows::{Ctx, line};
use super::*;

impl HostEditor {
    pub(super) fn protocol_ctl(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let coming = theme.strings.get("coming_later", false).to_string();
        let mut picker = segments(theme).w(px(430.0));
        for p in [
            Protocol::Ssh,
            Protocol::Telnet,
            Protocol::WinRm,
            Protocol::Rdp,
            Protocol::Vnc,
            Protocol::Serial,
        ] {
            let enabled = p.available_in_this_release();
            let seg = segment(
                SharedString::from(format!("proto-{}", protocol_name(p))),
                protocol_name(p),
                self.form.protocol == p,
                enabled,
                theme,
            );
            picker = picker.child(if enabled {
                seg.on_click(cx.listener(move |this, _, _, cx| {
                    this.sync_form(cx);
                    this.form.set_protocol(p);
                    if p == Protocol::Serial {
                        this.ports = opnterm_serial::list();
                    }
                    if !sections_for(this.target, p).contains(&this.section) {
                        this.section = Section::Basics;
                    }
                    let port = this.form.port.clone();
                    this.port.update(cx, |f, cx| f.set_text(&port, cx));
                    cx.notify();
                }))
            } else {
                seg.tooltip(tooltip(coming.clone()))
            });
        }
        picker.into_any_element()
    }

    pub(super) fn name_folder_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ws, snap) = (&ctx.ws, &ctx.snap);
        let folder_value = folder_path(snap, &ws.name, self.form.folder);
        let mut folder_items = vec![DropdownItem::new(
            ws.name.clone(),
            self.form.folder.is_none(),
            cx.listener(|this, _, _, cx| {
                this.form.folder = None;
                this.set_dropdown(None, cx);
            }),
        )];
        // A folder can't go inside itself.
        let inside = self
            .folder
            .as_ref()
            .map(|f| opnterm_state::subtree(snap, f.id).0)
            .unwrap_or_default();
        for (id, path) in folder_choices(snap)
            .into_iter()
            .filter(|(id, _)| !inside.contains(id))
        {
            folder_items.push(DropdownItem::new(
                format!("{} \u{203a} {path}", ws.name),
                self.form.folder == Some(id),
                cx.listener(move |this, _, _, cx| {
                    this.form.folder = Some(id);
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        folder_items.push(DropdownItem::new(
            match self.form.folder {
                Some(_) => format!("+ New folder in \u{201c}{folder_value}\u{201d}\u{2026}"),
                None => "+ New folder\u{2026}".to_string(),
            },
            false,
            cx.listener(|this, _, _, cx| this.create_folder(cx)),
        ));
        let weak = cx.weak_entity();
        let folder_dd = dropdown(
            "folder",
            folder_value,
            self.open_dropdown == Some("folder"),
            true,
            folder_items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("folder"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        );
        line()
            .flex_nowrap()
            .child(div().flex_1().min_w(px(120.0)).child(self.name.clone()))
            .child(div().w(px(190.0)).child(folder_dd))
            .into_any_element()
    }

    /// What carries a PowerShell host's sessions; its port follows.
    fn winrm_link(&mut self, link: WinRmLink, cx: &mut Context<Self>) {
        self.sync_form(cx);
        self.form.set_winrm_link(link);
        let port = self.form.port.clone();
        self.port.update(cx, |f, cx| f.set_text(&port, cx));
        cx.notify();
    }

    /// HTTP is asked about each time it is chosen.
    fn choose_winrm_link(&mut self, link: WinRmLink, cx: &mut Context<Self>) {
        if link == self.form.settings.winrm {
            return;
        }
        if link == WinRmLink::Https {
            return self.winrm_link(link, cx);
        }
        let this = cx.weak_entity();
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                "Use HTTP?",
                HTTP_WARNING,
                USE_HTTP,
                move |cx| {
                    this.update(cx, |e, cx| e.winrm_link(link, cx))
                        .map_err(|_| "The host editor is closed.".to_string())
                },
                cx,
            )
            .safe()
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    pub(super) fn winrm_link_ctl(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut picker = segments(theme).w(px(160.0));
        for (link, name) in [(WinRmLink::Https, "HTTPS"), (WinRmLink::Http, "HTTP")] {
            let on = self.form.settings.winrm == link;
            picker = picker.child(
                segment(SharedString::from(name), name, on, true, theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_winrm_link(link, cx))),
            );
        }
        picker.into_any_element()
    }

    /// Which port a serial host means: any adapter, one of those plugged in
    /// now, or the one it was saved with.
    pub(super) fn serial_device_ctl(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use opnterm_core::serial::SerialDevice;
        let now = self.form.settings.serial_device.clone();
        let mut choices = vec![(
            "Any USB serial adapter (the first one plugged in)".to_string(),
            SerialDevice::AnyUsb,
        )];
        for p in &self.ports {
            choices.push(match &p.usb {
                Some(u) => (
                    format!(
                        "{} \u{b7} this adapter",
                        SerialDevice::Adapter(u.clone()).text()
                    ),
                    SerialDevice::Adapter(u.clone()),
                ),
                None => (p.path.clone(), SerialDevice::Path(p.path.clone())),
            });
        }
        if !choices.iter().any(|(_, d)| *d == now) {
            choices.push((format!("{} \u{b7} not plugged in", now.text()), now.clone()));
        }
        let shown = choices
            .iter()
            .find(|(_, d)| *d == now)
            .map(|(t, _)| t.clone())
            .unwrap_or_default();
        let items = choices
            .into_iter()
            .map(|(label, d)| {
                DropdownItem::new(
                    label,
                    d == now,
                    cx.listener(move |this, _, _, cx| {
                        this.form.settings.serial_device = d.clone();
                        this.set_dropdown(None, cx);
                    }),
                )
            })
            .collect();
        let weak = cx.weak_entity();
        let dd = dropdown(
            "serial-device",
            shown,
            self.open_dropdown == Some("serial-device"),
            true,
            items,
            cx.listener(|this, _, _, cx| {
                // What was plugged in since the editor opened.
                this.ports = opnterm_serial::list();
                this.set_dropdown(Some("serial-device"), cx);
            }),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        );
        let mut col = div().flex().flex_col().gap(px(8.0)).child(dd);
        if self.ports.is_empty() {
            col = col.child(caption(crate::serial::NO_ADAPTERS, theme));
        }
        col.into_any_element()
    }

    pub(super) fn serial_auto_ctl(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.form.settings.serial_auto_open;
        line()
            .child(switch("serial-auto", on, true, theme).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.form.settings.serial_auto_open = !on;
                    cx.notify();
                },
            )))
            .into_any_element()
    }

    pub(super) fn address_ctl(&mut self, _theme: &Theme) -> AnyElement {
        line()
            .flex_nowrap()
            .child(div().flex_1().min_w(px(120.0)).child(self.address.clone()))
            .child(div().w(px(90.0)).child(self.port.clone()))
            .into_any_element()
    }

    /// "Sign in as": the folder's credential, a saved one, or one for this
    /// host alone.
    pub(super) fn sign_in_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ws, snap) = (&ctx.ws, &ctx.snap);
        let mode = CredentialMode::of(&self.form.settings.credential);
        let mut modes = segments(theme).max_w_full();
        for m in CredentialMode::ALL
            .into_iter()
            .filter(|m| ctx.target == Target::Host || *m != CredentialMode::JustThisHost)
        {
            modes = modes.child(
                segment(
                    SharedString::from(format!("cred-{m:?}")),
                    match m {
                        CredentialMode::Inherit if ctx.target == Target::Many => "Leave as it is",
                        CredentialMode::Inherit if ctx.target == Target::Defaults => "Ask",
                        m => m.label(),
                    },
                    mode == m,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_credential_mode(m, cx))),
            );
        }
        let body: AnyElement = match mode {
            CredentialMode::Inherit if ctx.target == Target::Many => div().into_any_element(),
            CredentialMode::Inherit => {
                let card = inherited_credential_card(&ctx.preview, snap, ws);
                let folder = card.folder;
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(9.0))
                    .bg(theme.bg_panel)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(card.title),
                            )
                            .child(caption(card.detail, theme)),
                    )
                    .children(folder.map(|f| {
                        button("edit-folder", "Edit folder", ButtonKind::Ghost, theme)
                            .text_size(px(12.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                HostEditor::show_folder(
                                    this.data.clone(),
                                    this.modals.clone(),
                                    this.workspace,
                                    f,
                                    cx,
                                );
                            }))
                    }))
                    .into_any_element()
            }
            CredentialMode::Saved => {
                let current = match &self.form.settings.credential {
                    CredentialChoice::Saved(id) => Some(*id),
                    _ => None,
                };
                let value = current
                    .and_then(|id| snap.credentials.iter().find(|c| c.id == id))
                    .map_or("Choose a credential".to_string(), |c| c.name.clone());
                let items = snap
                    .credentials
                    .iter()
                    .map(|c| {
                        let id = c.id;
                        DropdownItem::new(
                            format!("{} \u{b7} {}", c.name, opnterm_state::signs_in_with(c)),
                            current == Some(id),
                            cx.listener(move |this, _, _, cx| {
                                this.form.settings.credential = CredentialChoice::Saved(id);
                                this.set_dropdown(None, cx);
                            }),
                        )
                    })
                    .collect();
                let weak = cx.weak_entity();
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(dropdown(
                        "saved-cred",
                        value,
                        self.open_dropdown == Some("saved-cred"),
                        !snap.credentials.is_empty(),
                        items,
                        cx.listener(|this, _, _, cx| this.set_dropdown(Some("saved-cred"), cx)),
                        move |_, cx| {
                            let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
                        },
                        theme,
                    )))
                    .child(
                        button(
                            "manage-creds",
                            format!("{}\u{2026}", theme.strings.get("credentials", false)),
                            ButtonKind::Secondary,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let (data, modals, w) =
                                (this.data.clone(), this.modals.clone(), this.workspace);
                            let view =
                                cx.new(|cx| CredentialsDialog::new(data, modals.clone(), w, cx));
                            this.modals.update(cx, |m, cx| m.show(view, cx));
                        })),
                    )
                    .into_any_element()
            }
            CredentialMode::JustThisHost => {
                let mut kinds = segments(theme).w(px(300.0));
                for k in [SignInKind::Password, SignInKind::AskEveryTime] {
                    kinds = kinds.child(
                        segment(
                            SharedString::from(format!("own-{k:?}")),
                            k.label(),
                            self.own_sign_in == k,
                            true,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.own_sign_in = k;
                            cx.notify();
                        })),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(kinds)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.0))
                            .child(div().flex_1().child(field(
                                "Username",
                                self.own_user.clone(),
                                theme,
                            )))
                            .when(self.own_sign_in == SignInKind::Password, |d| {
                                d.child(div().flex_1().child(field(
                                    "Password",
                                    self.own_password.clone(),
                                    theme,
                                )))
                            }),
                    )
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(modes)
            .child(body)
            .into_any_element()
    }

    /// "Try the SSH agent first".
    pub(super) fn use_agent_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.use_agent.clone();
        switch_ctl(acc!(UseAgent, use_agent), &cur, true, ctx, theme, cx)
    }

    /// The sudo password: this one, or the one from the folder. Without
    /// any, whether the login password is offered instead.
    pub(super) fn sudo_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let own = self.form.settings.about.sudo_password.is_some()
            || !self.sudo.read(cx).text().is_empty();
        // Whose it would be without one here.
        let mut without = ctx.preview.clone();
        without.settings.about.sudo_password = None;
        let chain = opnterm_core::inherit::folder_chain(&ctx.snap.folders, without.folder);
        let above = opnterm_core::inherit::sudo_password_source(&without, &chain);
        let mut col = div().flex().flex_col().gap(px(8.0));
        // Host defaults hold no password: only the switch.
        if ctx.target != Target::Defaults {
            let hint = match (self.form.settings.about.sudo_password.is_some(), &above) {
                (true, _) => "Saved. Type to replace it.",
                (false, Some(_)) if ctx.target != Target::Many => {
                    "From the folder. Type to change."
                }
                _ => "Sudo password",
            };
            self.sudo
                .update(cx, |f, cx| f.set_placeholder(hint.to_string(), cx));
            let note = match (&above, own) {
                _ if ctx.target == Target::Many => None,
                (_, true) => Some(
                    line()
                        .gap(px(8.0))
                        .child(small(ctx.target.own_text(), theme))
                        .child(
                            super::rows::link(
                                "sudo-clear",
                                match &above {
                                    Some(s) => back_text(s),
                                    None => "Remove",
                                },
                                theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.form.settings.about.sudo_password = None;
                                this.sudo.update(cx, |f, cx| f.set_text("", cx));
                                cx.notify();
                            })),
                        )
                        .into_any_element(),
                ),
                (Some(s), false) => {
                    Some(small(from_text(s, &ctx.snap.folders), theme).into_any_element())
                }
                (None, false) => None,
            };
            col = col.child(
                line()
                    .child(div().w(px(260.0)).child(self.sudo.clone()))
                    .children(note),
            );
        }
        // A password saved here is offered: nothing more to choose.
        if !own {
            let text = match above {
                Some(_) => "Offer it when sudo asks",
                None => "Offer the login password when sudo asks",
            };
            let cur = self.form.settings.sudo_autofill.clone();
            let sw = switch_ctl(
                acc!(SudoAutofill, sudo_autofill),
                &cur,
                true,
                ctx,
                theme,
                cx,
            );
            col = col.child(line().child(small(text, theme)).child(sw));
        }
        col.into_any_element()
    }

    pub(super) fn device_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let profiles = crate::Profiles::lib(cx);
        let options: Vec<_> = device_choices_in(&profiles)
            .into_iter()
            .map(|d| (device_label_in(&profiles, &d), d))
            .collect();
        let cur = self.form.settings.device_profile.clone();
        select_ctl(
            acc!(DeviceProfile, device_profile),
            &cur,
            self.open_dropdown,
            options,
            ctx,
            theme,
            cx,
        )
    }

    pub(super) fn keepalive_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(Keepalive, keepalive_secs);
        let hint = format!("{}", (a.pick)(&ctx.resolved(a.field)).value);
        self.number_ctl(self.keepalive.clone(), a, hint, "seconds", ctx, theme, cx)
    }

    pub(super) fn misses_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(KeepaliveMaxMisses, keepalive_max_misses);
        let hint = format!("{}", (a.pick)(&ctx.resolved(a.field)).value);
        self.number_ctl(
            self.keepalive_misses.clone(),
            a,
            hint,
            "missed keepalives",
            ctx,
            theme,
            cx,
        )
    }

    /// Agent forwarding.
    pub(super) fn agent_forwarding_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.agent_forwarding.clone();
        switch_ctl(
            acc!(AgentForwarding, agent_forwarding),
            &cur,
            true,
            ctx,
            theme,
            cx,
        )
    }

    /// Environment variables sent when the session starts (host only).
    pub(super) fn env_ctl(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut list = chips();
        for (i, (name, value)) in self.form.settings.env.iter().enumerate() {
            list = list.child(chip(
                format!("env-x-{i}"),
                format!("{name}={value}"),
                true,
                theme,
                cx.listener(move |this, _, _, cx| {
                    if i < this.form.settings.env.len() {
                        this.form.settings.env.remove(i);
                    }
                    this.test = TestState::Idle;
                    cx.notify();
                }),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(list)
            .child(
                line()
                    .child(div().w(px(260.0)).child(self.env_input.clone()))
                    .child(
                        button("env-add", "+ Variable", ButtonKind::Secondary, theme).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.take_list_input(super::ListInput::Env, cx)
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}
