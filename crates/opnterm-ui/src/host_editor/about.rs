// SPDX-License-Identifier: GPL-3.0-or-later
//! The host editor's About tab (#103): tags, colour and icon, the host it
//! is listed under, Features and notes; and, in the other tabs, the sudo
//! password, the jump hosts after the first, and Connect from Automatic.

use opnterm_core::about::{Colour, Feature, HostHas, Icon, clean_tags};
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

    pub(super) fn about_tab(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, snap)) = self.workspace(cx) else {
            return div().child("The workspace is locked.").into_any_element();
        };
        let snap = snap.clone();
        let about = self.form.settings.about.clone();

        // Tags: chips with ×, and a field (Enter adds).
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, t) in about.tags.iter().enumerate() {
            let tag = t.clone();
            chips = chips.child(
                div()
                    .id(("tag", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .h(px(24.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg_input)
                    .text_size(px(12.0))
                    .child(t.clone())
                    .child(
                        div()
                            .id(("tag-x", i))
                            .cursor_pointer()
                            .text_color(theme.text_muted)
                            .child("\u{d7}")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.form.settings.about.tags.retain(|x| *x != tag);
                                cx.notify();
                            })),
                    ),
            );
        }
        let tags = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(caption("Tags", theme))
            .child(chips)
            .child(div().w(px(320.0)).child(self.tag_input.clone()));

        // Colour: none, then the set.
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

        // Icon.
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
            icon_now.map_or("No icon (initials)", Icon::title),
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
        let look = div()
            .flex()
            .flex_row()
            .gap(px(24.0))
            .items_end()
            .child(field("Colour", swatches, theme))
            .child(
                div().w(px(240.0)).child(field(
                    "Icon",
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .children(icon_now.map(|i| host_icon(i, preview_colour, 18.0)))
                        .child(div().flex_1().child(icon_dd)),
                    theme,
                )),
            );

        // Listed under another host (nesting).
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
        let parent_dd = dropdown(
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
        );
        let parent = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(caption("Listed under", theme))
            .child(div().w(px(320.0)).child(parent_dd))
            .child(caption(
                "Put it under a host instead of straight in its folder, e.g. virtual machines \
                 under their hypervisor.",
                theme,
            ));

        // Features.
        let has = HostHas {
            protocol: self.form.protocol,
            tmux: matches!(self.form.settings.tmux, Inheritable::Value(true)),
            forwards: !self.form.settings.forwards.is_empty(),
        };
        let mut features = div().flex().flex_col().gap(px(6.0)).child(caption(
            "Features: what the host offers. Each shows as a pill on its row in the sidebar, \
             with its action; off hides them.",
            theme,
        ));
        for f in Feature::ALL {
            let possible = f.possible(self.form.protocol);
            let on = about.features.shows(f, has);
            let set = about.features.get(f).is_some();
            features = features.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        switch(
                            SharedString::from(format!("feature-{}", f.key())),
                            on,
                            possible,
                            theme,
                        )
                        .when(possible, |s| {
                            s.on_click(cx.listener(move |this, _, _, cx| {
                                this.form.settings.about.features.set(f, Some(!on));
                                cx.notify();
                            }))
                        }),
                    )
                    .child(div().w(px(90.0)).child(f.title()))
                    .child(caption(
                        {
                            let state = if !possible {
                                "not over Telnet"
                            } else if set {
                                "set here"
                            } else {
                                "automatic"
                            };
                            match f.note() {
                                Some(n) if possible => format!("{state}, {n}"),
                                _ => state.to_string(),
                            }
                        },
                        theme,
                    ))
                    .when(set, |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("feature-reset-{}", f.key())))
                                .text_size(px(12.0))
                                .text_color(theme.accent)
                                .cursor_pointer()
                                .child("Automatic")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.form.settings.about.features.set(f, None);
                                    cx.notify();
                                })),
                        )
                    }),
            );
        }

        // The terminal's theme on this host (#112).
        let choices = crate::settings::every_choice(&crate::settings::UserSkins::get(cx));
        let current = about.terminal_theme.clone();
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
        let term_dd = dropdown(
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
        );
        let terminal_theme = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(caption("Terminal theme", theme))
            .child(div().w(px(320.0)).child(term_dd))
            .child(caption(
                "This host\u{2019}s terminals use these colours, e.g. red for production. \
                 The app\u{2019}s: Settings > Terminal.",
                theme,
            ));

        let notes = field("Notes", div().h(px(120.0)).child(self.notes.clone()), theme);
        let files_path = field(
            "Files open in",
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(self.files_path.clone())
                .child(caption(
                    "The folder Files shows first on this host, e.g. /var/log. Empty: the home folder.",
                    theme,
                )),
            theme,
        );

        div()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(tags)
            .child(look)
            .child(parent)
            .child(features)
            .child(files_path)
            .child(terminal_theme)
            .child(notes)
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

    /// The sudo password row, under the credential (General tab).
    pub(super) fn sudo_row(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.form.protocol != Protocol::Ssh {
            return None;
        }
        let set = self.form.settings.about.sudo_password.is_some();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(caption("Sudo password", theme))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().w(px(320.0)).child(self.sudo.clone()))
                        .when(set, |d| {
                            d.child(
                                button("sudo-clear", "Remove", ButtonKind::Secondary, theme)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.form.settings.about.sudo_password = None;
                                        this.sudo.update(cx, |f, cx| f.set_text("", cx));
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .child(caption(
                    "Typed into sudo prompts when \u{201c}Fill the sudo password\u{201d} is on \
                     (Terminal tab), for a host that signs in with a key. Empty: the login \
                     password.",
                    theme,
                ))
                .into_any_element(),
        )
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

    /// Connect from Automatic, under Server sessions when they are on.
    pub(super) fn automatic_row(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let on = self.form.settings.about.automatic;
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(
                switch("connect-auto", on, true, theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.form.settings.about.automatic = !on;
                        cx.notify();
                    },
                )),
            )
            .child(div().flex().flex_col().child("Automatic").child(caption(
                "Connect from this computer when it reaches the host (or its first jump \
                         host) within 1.5 s; only otherwise run the session on the server.",
                theme,
            )))
            .into_any_element()
    }
}
