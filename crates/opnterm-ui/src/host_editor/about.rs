// SPDX-License-Identifier: GPL-3.0-or-later
//! The host editor's Look & features section (#103): the buttons on the
//! host's card (Features), colour and icon, tags, the host it is listed
//! under, Files open in, terminal theme and notes; and the jump hosts after
//! the first (Routing).

use opnterm_core::about::{Colour, Feature, HostHas, Icon, clean_tags};
use opnterm_core::main_layout::HostAction;
use opnterm_core::secret::Secret;

use super::*;
use crate::device_icons::{colour_of, host_icon};

impl HostEditor {
    /// Adds what the tag field holds (Enter, or Save).
    pub(super) fn take_tag_input(&mut self, cx: &mut Context<Self>) {
        let typed = self.tag_input.read(cx).text().to_string();
        if typed.trim().is_empty() {
            return;
        }
        let about = &mut self.form.settings.about;
        about.tags = clean_tags(
            about
                .tags
                .iter()
                .map(String::as_str)
                .chain(typed.split(',')),
        );
        self.tag_input.update(cx, |f, cx| f.set_text("", cx));
        cx.notify();
    }

    /// The About tab's fields into the form, at Save.
    pub(super) fn collect_about(&mut self, cx: &App) {
        let typed = self.tag_input.read(cx).text().to_string();
        let about = &mut self.form.settings.about;
        about.tags = clean_tags(
            about
                .tags
                .iter()
                .map(String::as_str)
                .chain(typed.split(',')),
        );
        self.form.settings.about.notes = self.notes.read(cx).text().trim_end().to_string();
        let path = self.files_path.read(cx).text().trim().to_string();
        self.form.settings.about.files_path = (!path.is_empty() && path != "~").then_some(path);
        let sudo = self.sudo.read(cx).text().to_string();
        if !sudo.is_empty() {
            self.form.settings.about.sudo_password = Some(Secret::from(sudo));
        }
    }

    /// The buttons on the host's card as the page 1 icon chips: lit ones
    /// show, dashed ones are hidden, a click turns one on or off, and one
    /// that was set goes back to Automatic.
    pub(super) fn features_ctl(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let about = self.form.settings.about.clone();
        let has = HostHas {
            protocol: self.form.protocol,
            tmux: matches!(self.form.settings.tmux, Inheritable::Value(true)),
            forwards: !self.form.settings.forwards.is_empty(),
        };
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(8.0));
        let mut reset = Vec::new();
        for f in Feature::ALL {
            let possible = f.possible(self.form.protocol);
            let on = about.features.shows(f, has) && possible;
            let set = about.features.get(f).is_some();
            let color = if on { theme.accent } else { theme.text_muted };
            let action = match f {
                Feature::Terminal => HostAction::Terminal,
                Feature::Files => HostAction::Files,
                Feature::Tmux => HostAction::Tmux,
                Feature::Tunnels => HostAction::Tunnels,
                Feature::Services => HostAction::Services,
                Feature::Docker => HostAction::Docker,
                Feature::Metrics => HostAction::Metrics,
            };
            let chip = div()
                .id(SharedString::from(format!("feature-{}", f.key())))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .h(px(36.0))
                .px(px(12.0))
                .rounded(px(9.0))
                .text_color(color)
                .border_1()
                .when(on, |d| d.border_color(theme.accent).bg(theme.accent_soft))
                .when(!on, |d| d.border_dashed().border_color(theme.border))
                .child(crate::icons::icon(
                    crate::icons::host_action(action),
                    14.0,
                    color,
                ))
                .child(f.title());
            chips = chips.child(if possible {
                chip.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.form.settings.about.features.set(f, Some(!on));
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                crate::widgets::disabled(chip)
                    .tooltip(tooltip("Not over Telnet"))
                    .into_any_element()
            });
            if set && possible {
                reset.push(f);
            }
        }
        let mut col = div().flex().flex_col().gap(px(8.0)).child(chips);
        if !reset.is_empty() {
            let mut links = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(10.0));
            links = links.child(caption("Set here:", theme));
            for f in reset {
                links = links.child(
                    div()
                        .id(SharedString::from(format!("feature-reset-{}", f.key())))
                        .text_size(px(12.0))
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .child(format!("{}: Automatic", f.title()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.form.settings.about.features.set(f, None);
                            cx.notify();
                        })),
                );
            }
            col = col.child(links);
        }
        col.into_any_element()
    }

    pub(super) fn colour_icon_ctl(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let about = self.form.settings.about.clone();
        let mut swatches = div().flex().flex_row().items_center().gap(px(8.0));
        let chosen = about.look.colour();
        swatches = swatches.child(
            div()
                .id("colour-none")
                .size(px(22.0))
                .rounded_full()
                .border_1()
                .border_color(if chosen.is_none() {
                    theme.accent
                } else {
                    theme.border
                })
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .cursor_pointer()
                .child("\u{2205}")
                .tooltip(tooltip("No colour"))
                .on_click(cx.listener(|this, _, _, cx| this.set_look(None, None, false, cx))),
        );
        for c in Colour::ALL {
            let on = chosen == Some(c);
            swatches = swatches.child(
                div()
                    .id(SharedString::from(format!("colour-{}", c.key())))
                    .size(px(22.0))
                    .rounded_full()
                    .bg(colour_of(c))
                    .when(on, |d| d.border_2().border_color(theme.text))
                    .cursor_pointer()
                    .tooltip(tooltip(c.title()))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set_look(Some(c), None, false, cx)),
                    ),
            );
        }
        let icon_now = about.look.icon();
        let mut icon_items = vec![DropdownItem::new(
            "No icon (initials)",
            icon_now.is_none(),
            cx.listener(|this, _, _, cx| {
                this.set_look(None, None, true, cx);
                this.set_dropdown(None, cx);
            }),
        )];
        for i in Icon::ALL {
            icon_items.push(DropdownItem::new(
                i.title(),
                icon_now == Some(i),
                cx.listener(move |this, _, _, cx| {
                    this.set_look(None, Some(i), true, cx);
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        let icon_dd = dropdown(
            "host-icon",
            icon_now.map_or("Icon: initials", Icon::title),
            self.open_dropdown == Some("host-icon"),
            true,
            icon_items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("host-icon"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        );
        let preview_colour = chosen.map_or(theme.text_muted, colour_of);
        super::rows::line()
            .child(swatches)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .children(icon_now.map(|i| host_icon(i, preview_colour, 18.0)))
                    .child(div().w(px(190.0)).child(icon_dd)),
            )
            .into_any_element()
    }

    /// Tags: chips with a x and a field (Enter adds).
    pub(super) fn tags_ctl(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut list = super::controls::chips();
        for (i, t) in self.form.settings.about.tags.iter().enumerate() {
            let tag = t.clone();
            list = list.child(super::controls::chip(
                format!("tag-x-{i}"),
                t.clone(),
                false,
                theme,
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.about.tags.retain(|x| *x != tag);
                    cx.notify();
                }),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(list)
            .child(div().w(px(260.0)).child(self.tag_input.clone()))
            .into_any_element()
    }

    /// Listed under another host (nesting).
    pub(super) fn listed_under_ctl(
        &mut self,
        ctx: &super::rows::Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snap = &ctx.snap;
        let about = self.form.settings.about.clone();
        let me = self.base.as_ref().map(|h| h.id);
        let below_me = |h: &Host| {
            // Hosts listed under this one (at any depth) can't be its parent.
            let mut cur = h.settings.about.parent;
            let mut steps = 0;
            while let Some(p) = cur {
                if Some(p) == me {
                    return true;
                }
                steps += 1;
                if steps > 16 {
                    return true;
                }
                cur = snap
                    .hosts
                    .iter()
                    .find(|x| x.id == p)
                    .and_then(|x| x.settings.about.parent);
            }
            false
        };
        let mut parents: Vec<&Host> = snap
            .hosts
            .iter()
            .filter(|h| Some(h.id) != me && !below_me(h))
            .collect();
        parents.sort_by_key(|h| h.name.to_lowercase());
        let parent_name = about
            .parent
            .map(|p| {
                snap.hosts
                    .iter()
                    .find(|h| h.id == p)
                    .map_or_else(|| "a deleted host".to_string(), |h| h.name.clone())
            })
            .unwrap_or_else(|| "Its folder".to_string());
        let mut parent_items = vec![DropdownItem::new(
            "Its folder",
            about.parent.is_none(),
            cx.listener(|this, _, _, cx| {
                this.form.settings.about.parent = None;
                this.set_dropdown(None, cx);
            }),
        )];
        for h in parents {
            let id = h.id;
            parent_items.push(DropdownItem::new(
                h.name.clone(),
                about.parent == Some(id),
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.about.parent = Some(id);
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        div()
            .w(px(260.0))
            .child(dropdown(
                "host-parent",
                parent_name,
                self.open_dropdown == Some("host-parent"),
                true,
                parent_items,
                cx.listener(|this, _, _, cx| this.set_dropdown(Some("host-parent"), cx)),
                move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
                },
                theme,
            ))
            .into_any_element()
    }

    /// The terminal's theme on this host (#112).
    pub(super) fn terminal_theme_ctl(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choices = crate::settings::every_choice(&crate::settings::UserSkins::get(cx));
        let current = self.form.settings.about.terminal_theme.clone();
        let term_name = current.as_deref().map_or_else(
            || "The app\u{2019}s".to_string(),
            |k| {
                choices
                    .iter()
                    .find(|(_, c)| c.key() == k)
                    .map_or_else(|| k.to_string(), |(l, _)| l.clone())
            },
        );
        let mut term_items = vec![DropdownItem::new(
            "The app\u{2019}s",
            current.is_none(),
            cx.listener(|this, _, _, cx| {
                this.form.settings.about.terminal_theme = None;
                this.set_dropdown(None, cx);
            }),
        )];
        for (label, c) in choices {
            let key = c.key();
            term_items.push(DropdownItem::new(
                label,
                current.as_deref() == Some(key.as_str()),
                cx.listener(move |this, _, _, cx| {
                    this.form.settings.about.terminal_theme = Some(key.clone());
                    this.set_dropdown(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        super::rows::line()
            .child(div().w(px(230.0)).child(dropdown(
                "host-terminal-theme",
                term_name,
                self.open_dropdown == Some("host-terminal-theme"),
                true,
                term_items,
                cx.listener(|this, _, _, cx| this.set_dropdown(Some("host-terminal-theme"), cx)),
                move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
                },
                theme,
            )))
            .children(
                current
                    .is_none()
                    .then(|| super::controls::small("from Settings \u{203a} Terminal", theme)),
            )
            .into_any_element()
    }

    /// Sets the colour (`colour`, unless `icon_only`) or the icon.
    fn set_look(
        &mut self,
        colour: Option<Colour>,
        icon: Option<Icon>,
        icon_only: bool,
        cx: &mut Context<Self>,
    ) {
        let look = &mut self.form.settings.about.look;
        let (c, i) = if icon_only {
            (look.colour(), icon)
        } else {
            (colour, look.icon())
        };
        *look = opnterm_core::about::Look::new(c, i);
        cx.notify();
    }

    /// The jump hosts after the first (Advanced tab, under Connect through).
    pub(super) fn then_through(
        &mut self,
        snap: &WorkspaceSnapshot,
        has_first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let list = self.form.settings.about.then_through.clone();
        if !has_first && list.is_empty() {
            return None;
        }
        let me = self.base.as_ref().map(|h| h.id);
        let name_of = |id: HostId| {
            snap.hosts
                .iter()
                .find(|h| h.id == id)
                .map_or_else(|| "a deleted host".to_string(), |h| h.name.clone())
        };
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(caption("Then through (in order, after the first):", theme));
        for (i, id) in list.iter().enumerate() {
            let id = *id;
            out = out.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(240.0)).child(name_of(id)))
                    .child(
                        button(("then-remove", i), "Remove", ButtonKind::Secondary, theme)
                            .h(px(26.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.form.settings.about.then_through.retain(|x| *x != id);
                                this.test = TestState::Idle;
                                cx.notify();
                            })),
                    ),
            );
        }
        let mut hosts: Vec<&Host> = snap
            .hosts
            .iter()
            .filter(|h| h.protocol == Protocol::Ssh && Some(h.id) != me && !list.contains(&h.id))
            .collect();
        hosts.sort_by_key(|h| h.name.to_lowercase());
        let items = hosts
            .into_iter()
            .map(|h| {
                let id = h.id;
                DropdownItem::new(
                    h.name.clone(),
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.form.settings.about.then_through.push(id);
                        this.test = TestState::Idle;
                        this.set_dropdown(None, cx);
                    }),
                )
            })
            .collect::<Vec<_>>();
        let weak = cx.weak_entity();
        let enabled = has_first && !items.is_empty();
        out = out.child(div().w(px(320.0)).child(dropdown(
            "then-add",
            "Add a jump host after it\u{2026}",
            self.open_dropdown == Some("then-add"),
            enabled,
            items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("then-add"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        )));
        Some(out.into_any_element())
    }
}
