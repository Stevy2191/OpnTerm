// SPDX-License-Identifier: GPL-3.0-or-later
//! The Terminal section: scrollback and font size, tmux, logging, command
//! history, what happens when the connection drops or the shell exits, the
//! startup snippet, Fill sudo and su, and the quick actions.

use opnterm_core::inherit::Source;
use opnterm_core::model::{OnDrop, OnExit, QuickAction};

use super::controls::{acc, chip, chips, seg_ctl, select_ctl, switch_ctl};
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
        let hint = format!("{} lines", (a.pick)(&ctx.resolved(a.field)).value);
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
