// SPDX-License-Identifier: GPL-3.0-or-later
//! The Terminal section: scrollback and font size, tmux, logging, command
//! history, what happens when the connection drops or the shell exits, the
//! startup snippet, Fill sudo and su, and the quick actions.

use opnterm_core::destinations::config_name_example;
use opnterm_core::inherit::Source;
use opnterm_core::model::{ConfigSave, OnDrop, OnExit, QuickAction};

use super::controls::{acc, chip, chips, note, seg_ctl, select_ctl, switch_ctl};
use super::rows::{Ctx, line};
use super::*;

impl HostEditor {
    pub(super) fn scrollback_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(Scrollback, scrollback);
        let hint = (a.pick)(&ctx.resolved(a.field)).value.to_string();
        self.number_ctl(self.scrollback.clone(), a, hint, "lines", ctx, theme, cx)
    }

    pub(super) fn font_size_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(FontSize, font_size);
        let e = ctx.resolved(a.field);
        let inherited = (a.pick)(&e);
        let hint = if inherited.source == Source::App {
            "Skin default".to_string()
        } else {
            format!("{} pt", inherited.value)
        };
        self.number_ctl(self.font_size.clone(), a, hint, "pt", ctx, theme, cx)
    }

    pub(super) fn tmux_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.tmux.clone();
        switch_ctl(acc!(Tmux, tmux), &cur, true, ctx, theme, cx)
    }

    pub(super) fn log_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.log_session.clone();
        switch_ctl(acc!(LogSession, log_session), &cur, true, ctx, theme, cx)
    }

    pub(super) fn history_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.command_history.clone();
        switch_ctl(
            acc!(CommandHistory, command_history),
            &cur,
            true,
            ctx,
            theme,
            cx,
        )
    }

    pub(super) fn on_drop_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.on_drop.clone();
        seg_ctl(
            acc!(OnDrop, on_drop),
            &cur,
            vec![
                ("Show Reconnect".to_string(), OnDrop::ShowReconnect),
                ("Reconnect on its own".to_string(), OnDrop::Reconnect),
            ],
            true,
            ctx,
            theme,
            cx,
        )
    }

    pub(super) fn on_exit_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.on_exit.clone();
        seg_ctl(
            acc!(OnExit, on_exit),
            &cur,
            vec![
                ("Close the tab".to_string(), OnExit::CloseTab),
                (
                    "Keep the tab (Enter reconnects)".to_string(),
                    OnExit::KeepTab,
                ),
            ],
            true,
            ctx,
            theme,
            cx,
        )
    }

    /// Save configs to (#161): a backup destination, the folder in it and
    /// the file name.
    pub(super) fn save_configs_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(ConfigSave, config_save);
        let above = (a.pick)(&ctx.resolved(a.field)).clone();
        let known = crate::destinations::listed(self.data.read(cx), self.workspace, cx);
        let cur = self.form.settings.config_save.clone();
        let name_of = |c: &ConfigSave| match known.iter().find(|d| d.id == c.destination) {
            Some(d) => d.name.clone(),
            None => format!("{} (on another computer)", c.label),
        };
        let shown = match (&cur, &above.value) {
            (Inheritable::Value(Some(c)), _) => name_of(c),
            (Inheritable::Inherit, Some(c)) if ctx.target != Target::Many => name_of(c),
            (Inheritable::Inherit, _) if ctx.target == Target::Many => "Leave as it is".into(),
            _ => "Nowhere".into(),
        };
        let chosen = match &cur {
            Inheritable::Value(Some(c)) => Some(c.destination),
            _ => None,
        };
        let id = a.id;
        let mut items = vec![DropdownItem::new(
            "Nowhere",
            matches!(cur, Inheritable::Value(None)),
            cx.listener(|this, _, _, cx| {
                this.form.settings.config_save = Inheritable::Value(None);
                this.edited();
                this.set_dd(None, cx);
            }),
        )];
        for d in &known {
            let (dest, label, from) = (d.id, d.name.clone(), above.value.clone());
            items.push(DropdownItem::new(
                d.name.clone(),
                chosen == Some(d.id),
                cx.listener(move |this, _, _, cx| {
                    // What it had above is the place to start from.
                    let (folder, name) = from.as_ref().map_or_else(
                        || (String::new(), DEFAULT_CONFIG_NAME.to_string()),
                        |c| (c.folder.clone(), c.name.clone()),
                    );
                    for (field, text) in [(&this.config_folder, folder), (&this.config_name, name)]
                    {
                        if field.read(cx).text().trim().is_empty() {
                            field.clone().update(cx, |f, cx| f.set_text(&text, cx));
                        }
                    }
                    this.form.settings.config_save = Inheritable::Value(Some(ConfigSave {
                        destination: dest,
                        label: label.clone(),
                        folder: this.config_folder.read(cx).text().to_string(),
                        name: this.config_name.read(cx).text().to_string(),
                    }));
                    this.edited();
                    this.set_dd(None, cx);
                }),
            ));
        }
        if ctx.target != Target::Many {
            items.push(DropdownItem::new(
                back_text(&above.source),
                matches!(cur, Inheritable::Inherit),
                cx.listener(|this, _, _, cx| {
                    this.form.settings.config_save = Inheritable::Inherit;
                    this.edited();
                    this.set_dd(None, cx);
                }),
            ));
        }
        let weak = cx.weak_entity();
        let dd = dropdown(
            id,
            shown,
            self.open_dropdown == Some(id),
            true,
            items,
            cx.listener(move |this, _, _, cx| this.set_dd(Some(id), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dd(None, cx));
            },
            theme,
        );
        let mut col = div().flex().flex_col().gap(px(8.0)).child(
            line()
                .child(div().w(px(230.0)).child(dd))
                .child(note(a, &cur, ctx, theme, cx)),
        );
        if known.is_empty() {
            col = col.child(caption(
                "Add a backup destination first, in Settings > Destinations.",
                theme,
            ));
        }
        match (&cur, &above.value) {
            (Inheritable::Value(Some(_)), _) => {
                let folder = check_config_folder(self.config_folder.read(cx).text()).err();
                let name = config_name_example(self.config_name.read(cx).text());
                col = col
                    .child(field("Folder in it", self.config_folder.clone(), theme))
                    .children(folder.map(|e| error_text(e, theme)))
                    .child(field("File name", self.config_name.clone(), theme))
                    .child(match name {
                        Ok(n) => caption(format!("For example {n}"), theme),
                        Err(e) => error_text(e, theme),
                    });
            }
            (Inheritable::Inherit, Some(c)) if ctx.target != Target::Many => {
                let folder = match c.folder.as_str() {
                    "" => String::new(),
                    f => format!("{f}/"),
                };
                col = col.child(caption(format!("{folder}{}", c.name), theme));
            }
            _ => {}
        }
        col.into_any_element()
    }

    pub(super) fn startup_snippet_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let host = ctx.preview.id;
        let mut snippets: Vec<_> = ctx
            .snap
            .snippets
            .iter()
            .filter(|s| s.hosts.is_empty() || s.hosts.contains(&host))
            .collect();
        snippets.sort_by_key(|s| s.name.to_lowercase());
        let mut options = vec![("None".to_string(), None)];
        options.extend(snippets.into_iter().map(|s| (s.name.clone(), Some(s.id))));
        let cur = self.form.settings.startup_snippet.clone();
        select_ctl(
            acc!(StartupSnippet, startup_snippet),
            &cur,
            self.open_dropdown,
            options,
            ctx,
            theme,
            cx,
        )
    }

    pub(super) fn fill_su_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.su_autofill.clone();
        switch_ctl(acc!(SuAutofill, su_autofill), &cur, true, ctx, theme, cx)
    }

    /// One-click command buttons for this host (host only).
    pub(super) fn quick_actions_ctl(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = chips();
        for (i, QuickAction { label, command }) in
            self.form.settings.quick_actions.iter().enumerate()
        {
            list = list.child(chip(
                format!("action-x-{i}"),
                format!("\u{26a1} {label}  {command}"),
                false,
                theme,
                cx.listener(move |this, _, _, cx| {
                    if i < this.form.settings.quick_actions.len() {
                        this.form.settings.quick_actions.remove(i);
                    }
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
                    .child(div().w(px(120.0)).child(self.action_label.clone()))
                    .child(div().w(px(220.0)).child(self.action_command.clone()))
                    .child(
                        button("action-add", "+ Action", ButtonKind::Secondary, theme).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.take_list_input(super::ListInput::Action, cx)
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}
