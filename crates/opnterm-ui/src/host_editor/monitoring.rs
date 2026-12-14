// SPDX-License-Identifier: GPL-3.0-or-later
//! The Monitoring section: metrics, status checks, the main disk, ignored
//! mounts, watched paths and the container and job alerts.

use super::controls::{Inherited, acc, chip, chips, note, small, switch_ctl};
use super::rows::{Ctx, line};
use super::*;
use crate::widgets::DropdownItem;

/// The intervals a status check can run at, in seconds.
const STATUS_SECS: [u32; 5] = [30, 60, 300, 900, 3600];

fn interval_label(secs: u32) -> String {
    match secs {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h", s / 3600),
    }
}

impl HostEditor {
    pub(super) fn metrics_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.metrics.clone();
        let enabled = self.form.protocol == Protocol::Ssh;
        let sw = switch_ctl(acc!(Metrics, metrics), &cur, enabled, ctx, theme, cx);
        if enabled {
            sw
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(sw)
                .child(small(
                    "Metrics apply to SSH hosts; this host gets up/down only.",
                    theme,
                ))
                .into_any_element()
        }
    }

    /// Status checks: on or off, and how often.
    pub(super) fn status_checks_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(StatusCheckSecs, status_check_secs);
        let cur = self.form.settings.status_check_secs.clone();
        let inherited = (a.pick)(&ctx.resolved(a.field)).value;
        let now = match &cur {
            Inheritable::Value(v) => *v,
            Inheritable::Inherit => inherited,
        };
        let sw = switch(a.id, now.is_some(), true, theme).on_click(cx.listener(
            move |this, _, _, cx| {
                // On again keeps the interval it had, or 60 s.
                let secs = if now.is_some() {
                    None
                } else {
                    Some(inherited.unwrap_or(60))
                };
                this.form.settings.status_check_secs = Inheritable::Value(secs);
                this.test = TestState::Idle;
                cx.notify();
            },
        ));
        let mut options: Vec<u32> = STATUS_SECS.to_vec();
        if let Some(n) = now
            && !options.contains(&n)
        {
            options.push(n);
            options.sort_unstable();
        }
        let items = options
            .iter()
            .map(|&secs| {
                DropdownItem::new(
                    interval_label(secs),
                    now == Some(secs),
                    cx.listener(move |this, _, _, cx| {
                        this.form.settings.status_check_secs = Inheritable::Value(Some(secs));
                        this.set_dropdown(None, cx);
                    }),
                )
            })
            .collect();
        let weak = cx.weak_entity();
        let interval = dropdown(
            "status-secs",
            now.map_or("every ...".to_string(), interval_label),
            self.open_dropdown == Some("status-secs"),
            now.is_some(),
            items,
            cx.listener(|this, _, _, cx| this.set_dropdown(Some("status-secs"), cx)),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.set_dropdown(None, cx));
            },
            theme,
        );
        line()
            .child(sw)
            .child(small(if now.is_some() { "every" } else { "off" }, theme))
            .children(now.is_some().then(|| div().w(px(110.0)).child(interval)))
            .child(note(a, &cur, ctx, theme, cx))
            .into_any_element()
    }

    pub(super) fn main_disk_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(MainMount, main_mount);
        let e = ctx.resolved(a.field);
        let hint = match &(a.pick)(&e).value {
            Some(m) => m.clone(),
            None => "/ or the fullest mount".to_string(),
        };
        self.main_mount
            .update(cx, |f, cx| f.set_placeholder(hint, cx));
        let empty = self.main_mount.read(cx).text().trim().is_empty();
        let own = !matches!(self.form.settings.main_mount, Inheritable::Inherit) || !empty;
        let note: AnyElement = if own {
            let clear = self.main_mount.clone();
            line()
                .gap(px(8.0))
                .child(small(ctx.own_label(), theme))
                .child(
                    div()
                        .id("main_mount-use-inherited")
                        .text_size(px(12.0))
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .child("Use inherited")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            clear.update(cx, |f, cx| f.set_text("", cx));
                            this.form.settings.main_mount = Inheritable::Inherit;
                            this.test = TestState::Idle;
                            cx.notify();
                        })),
                )
                .into_any_element()
        } else {
            small(from_text(&(a.pick)(&e).source, &ctx.snap.folders), theme).into_any_element()
        };
        line()
            .child(div().w(px(240.0)).child(self.main_mount.clone()))
            .child(note)
            .into_any_element()
    }

    /// Mounts and filesystem types that are never counted or alerted on.
    pub(super) fn ignore_mounts_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = acc!(IgnoreMounts, ignore_mounts);
        let cur = self.form.settings.ignore_mounts.clone();
        let list = match &cur {
            Inheritable::Value(v) => v.clone(),
            Inheritable::Inherit => (a.pick)(&ctx.resolved(a.field)).value.clone(),
        };
        let mut shown = chips();
        for (i, m) in list.iter().enumerate() {
            let list = list.clone();
            shown = shown.child(chip(
                format!("ignore-x-{i}"),
                m.clone(),
                true,
                theme,
                cx.listener(move |this, _, _, cx| {
                    let mut l = list.clone();
                    if i < l.len() {
                        l.remove(i);
                    }
                    this.form.settings.ignore_mounts = Inheritable::Value(l);
                    this.test = TestState::Idle;
                    cx.notify();
                }),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(shown)
            .child(
                line()
                    .child(div().w(px(220.0)).child(self.ignore_input.clone()))
                    .child(
                        button(
                            "ignore-add",
                            "+ Mount or filesystem type",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.take_list_input(super::ListInput::Ignore, cx)
                        })),
                    ),
            )
            .child(note(a, &cur, ctx, theme, cx))
            .into_any_element()
    }

    /// Paths watched besides the mounts (host only).
    pub(super) fn watch_paths_ctl(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut shown = chips();
        for (i, p) in self.form.settings.watch_paths.iter().enumerate() {
            shown = shown.child(chip(
                format!("watch-x-{i}"),
                p.clone(),
                true,
                theme,
                cx.listener(move |this, _, _, cx| {
                    if i < this.form.settings.watch_paths.len() {
                        this.form.settings.watch_paths.remove(i);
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
            .child(shown)
            .child(
                line()
                    .child(div().w(px(220.0)).child(self.watch_input.clone()))
                    .child(
                        button("watch-add", "+ Path", ButtonKind::Secondary, theme).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.take_list_input(super::ListInput::Watch, cx)
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn container_alerts_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.container_alerts.clone();
        switch_ctl(
            acc!(ContainerAlerts, container_alerts),
            &cur,
            true,
            ctx,
            theme,
            cx,
        )
    }

    pub(super) fn job_alerts_ctl(
        &mut self,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = self.form.settings.job_alerts.clone();
        switch_ctl(acc!(JobAlerts, job_alerts), &cur, true, ctx, theme, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::interval_label;

    #[test]
    fn intervals_read_as_seconds_minutes_and_hours() {
        let all: Vec<String> = super::STATUS_SECS
            .iter()
            .map(|s| interval_label(*s))
            .collect();
        assert_eq!(all, ["30 s", "1 min", "5 min", "15 min", "1 h"]);
    }
}
