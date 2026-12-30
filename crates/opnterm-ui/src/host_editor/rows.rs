// SPDX-License-Identifier: GPL-3.0-or-later
//! The rows of the host editor: the frame (label and help on the left, the
//! control on the right), which control each row of
//! `opnterm_core::host_editor` gets, the rows of one section, and search.

use std::fmt::Display;

use opnterm_core::host_editor::{Row, RowId};

use super::controls::{Acc, Inherited, small};
use super::*;

/// The workspace and the form's host, for resolving what is inherited.
pub(super) struct Ctx {
    pub ws: Workspace,
    pub snap: WorkspaceSnapshot,
    pub preview: Host,
    pub target: Target,
}

impl Ctx {
    /// The host's settings with `field` back to inherit, resolved.
    pub(super) fn resolved(&self, field: InheritField) -> EffectiveSettings {
        let mut h = self.preview.clone();
        clear_override(&mut h, field);
        effective(&h, &self.snap, &self.ws)
    }

    /// The form's host as it would be saved, resolved.
    pub(super) fn now(&self) -> EffectiveSettings {
        effective(&self.preview, &self.snap, &self.ws)
    }
}

impl Inherited for Ctx {
    fn inherited(&self, field: InheritField) -> EffectiveSettings {
        self.resolved(field)
    }
    fn folders(&self) -> &[Folder] {
        &self.snap.folders
    }
    fn target(&self) -> Target {
        self.target
    }
}

/// A row: its label and help on the left in a column `label_w` px wide,
/// `control` on the right.
pub(super) fn frame_with(
    row: &Row,
    control: AnyElement,
    theme: &Theme,
    label_w: f32,
) -> AnyElement {
    let control = div().flex_1().min_w_0().child(control);
    row_with(row, control, theme, label_w)
}

fn row_with(row: &Row, control: gpui::Div, theme: &Theme, label_w: f32) -> AnyElement {
    div()
        .id(SharedString::from(format!("row-{:?}", row.id)))
        .relative()
        .child(crate::settings::track_row(row.label))
        .flex()
        .flex_row()
        .items_start()
        .gap(px(16.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme.border.opacity(0.55))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .w(px(label_w))
                .flex_shrink_0()
                .pt(px(5.0))
                .child(row.label)
                .when(!row.help.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(12.0))
                            .line_height(px(17.0))
                            .text_color(theme.text_muted)
                            .child(row.help),
                    )
                }),
        )
        .child(control)
        .into_any_element()
}

/// A small text button beside a note.
pub(super) fn link(
    id: impl Into<SharedString>,
    text: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .text_size(px(12.0))
        .text_color(theme.accent)
        .cursor_pointer()
        .child(text)
}

/// A small heading over a group of rows ("SSH options") or, while
/// searching, over the rows found in a section.
pub(super) fn heading(text: &str, theme: &Theme) -> AnyElement {
    div()
        .mt(px(16.0))
        .text_size(px(11.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(text.to_uppercase())
        .into_any_element()
}

/// A wrapping row of controls.
pub(super) fn line() -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
}

impl HostEditor {
    /// The control of `row`, or `None` when the row does not apply (an SSH
    /// option on a Telnet host).
    fn control(
        &mut self,
        row: &Row,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !shows(self.target, self.form.protocol, row.id) {
            return None;
        }
        // Only when there is a console among them.
        if self.target == Target::Many
            && serial_only(row.id)
            && !ctx
                .snap
                .hosts
                .iter()
                .any(|h| self.many.contains(&h.id) && h.protocol == Protocol::Serial)
        {
            return None;
        }
        Some(match row.id {
            RowId::Protocol => self.protocol_ctl(theme, cx),
            RowId::NameFolder => self.name_folder_ctl(ctx, theme, cx),
            RowId::Address => self.address_ctl(theme),
            RowId::SerialDevice => self.serial_device_ctl(theme, cx),
            RowId::SerialLine => {
                let line = self.form.settings.serial_line.clone();
                crate::serial::line_ctl(&line, &self.serial_speed, ctx, theme, cx)
            }
            RowId::SerialAutoOpen => self.serial_auto_ctl(theme, cx),
            RowId::SignInAs => self.sign_in_ctl(ctx, theme, cx),
            RowId::UseAgent => self.use_agent_ctl(ctx, theme, cx),
            RowId::SudoPassword => self.sudo_ctl(ctx, theme, cx),
            RowId::DeviceType => self.device_ctl(ctx, theme, cx),
            RowId::Keepalive => self.keepalive_ctl(ctx, theme, cx),
            RowId::KeepaliveMaxMisses => self.misses_ctl(ctx, theme, cx),
            RowId::AgentForwarding => self.agent_forwarding_ctl(ctx, theme, cx),
            RowId::Environment => self.env_ctl(theme, cx),
            RowId::Features => self.features_ctl(theme, cx),
            RowId::ColourIcon => self.colour_icon_ctl(theme, cx),
            RowId::Tags => self.tags_ctl(theme, cx),
            RowId::ListedUnder => self.listed_under_ctl(ctx, theme, cx),
            RowId::FilesOpenIn => self.files_path.clone().into_any_element(),
            RowId::TerminalTheme => self.terminal_theme_ctl(theme, cx),
            RowId::Notes => div()
                .h(px(96.0))
                .child(self.notes.clone())
                .into_any_element(),
            RowId::Scrollback => self.scrollback_ctl(ctx, theme, cx),
            RowId::FontSize => self.font_size_ctl(ctx, theme, cx),
            RowId::Tmux => self.tmux_ctl(ctx, theme, cx),
            RowId::LogSession => self.log_ctl(ctx, theme, cx),
            RowId::CommandHistory => self.history_ctl(ctx, theme, cx),
            RowId::OnDrop => self.on_drop_ctl(ctx, theme, cx),
            RowId::OnExit => self.on_exit_ctl(ctx, theme, cx),
            RowId::SaveConfigsTo => self.save_configs_ctl(ctx, theme, cx),
            RowId::StartupSnippet => self.startup_snippet_ctl(ctx, theme, cx),
            RowId::FillSu => self.fill_su_ctl(ctx, theme, cx),
            RowId::QuickActions => self.quick_actions_ctl(theme, cx),
            RowId::Metrics => self.metrics_ctl(ctx, theme, cx),
            RowId::StatusChecks => self.status_checks_ctl(ctx, theme, cx),
            RowId::MainDisk => self.main_disk_ctl(ctx, theme, cx),
            RowId::IgnoreMounts => self.ignore_mounts_ctl(ctx, theme, cx),
            RowId::WatchPaths => self.watch_paths_ctl(theme, cx),
            RowId::ContainerAlerts => self.container_alerts_ctl(ctx, theme, cx),
            RowId::JobAlerts => self.job_alerts_ctl(ctx, theme, cx),
            RowId::PortForwards => self.port_forwards_ctl(theme, cx),
            RowId::JumpHosts => self.jump_hosts_ctl(ctx, theme, cx),
            RowId::Network => self.network_ctl(ctx, theme, cx),
            RowId::ProxyCommand => self.proxy_command_ctl(ctx, theme, cx),
            RowId::HostKey => self.host_key_ctl(ctx, theme, cx),
            RowId::LegacyAlgorithms => self.legacy_ctl(ctx, theme, cx),
            RowId::AlgorithmLists => self.algorithm_lists_ctl(ctx, theme, cx),
        })
    }

    /// The Host defaults page: the inheriting rows, under their section
    /// labels.
    pub(super) fn defaults_page(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(ctx) = self.ctx(cx) else {
            return caption("The workspace is locked.", theme).into_any_element();
        };
        let mut col = div().flex().flex_col();
        for (name, ids) in opnterm_core::settings_nav::host_defaults_sections() {
            col = col.child(heading(name, theme));
            for id in ids {
                if !opnterm_core::host_editor::applies(self.target, id) {
                    continue;
                }
                let Some(row) = opnterm_core::host_editor::rows()
                    .iter()
                    .find(|r| r.id == id)
                else {
                    continue;
                };
                if let Some(control) = self.control(row, &ctx, theme, cx) {
                    col = col.child(frame_with(row, control, theme, 230.0));
                }
            }
        }
        col = col.children(
            self.errors
                .iter()
                .map(|e| error_text(e.clone(), theme).pt(px(10.0))),
        );
        col.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .pt(px(18.0))
                .child(
                    button(
                        "defaults-save",
                        "Save Host defaults",
                        ButtonKind::Primary,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_defaults(cx);
                    })),
                )
                .child(caption(
                    "Changes also save when you leave this page.",
                    theme,
                )),
        )
        .into_any_element()
    }

    /// The rows of `section`.
    pub(super) fn section_view(
        &mut self,
        section: Section,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut col = div().flex().flex_col();
        for row in section_rows(section) {
            if let Some(control) = self.control(row, ctx, theme, cx) {
                col = col.child(self.framed(row, control, ctx, theme, cx));
            }
        }
        col.into_any_element()
    }

    /// `row` with, in a folder's editor, the hosts inside that have their
    /// own value, and for several hosts what happens to it.
    fn framed(
        &self,
        row: &'static Row,
        control: AnyElement,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id;
        let status = match self.target {
            Target::Folder if row.field.is_some() => {
                let n = self.own_inside(id, &ctx.snap);
                (n > 0).then(|| {
                    let on = self.follow.contains(&id);
                    line()
                        .child(small(BulkEdit::own_text(n), theme))
                        .child(
                            checkbox(
                                SharedString::from(format!("follow-{id:?}")),
                                on,
                                true,
                                div()
                                    .text_size(px(12.0))
                                    .child("Use the folder\u{2019}s there too"),
                                theme,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if !this.follow.remove(&id) {
                                        this.follow.insert(id);
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .into_any_element()
                })
            }
            Target::Many => {
                let l = line();
                Some(
                    if self.bulk.changes(id) {
                        let text = if self.bulk.goes_back(id) {
                            "Each host will use its folder\u{2019}s."
                        } else if id == RowId::Tags {
                            "Will be added to each host\u{2019}s tags."
                        } else {
                            "Will be changed."
                        };
                        l.child(small(text, theme).text_color(theme.accent)).child(
                            link(format!("leave-{id:?}"), "Leave as it is", theme).on_click(
                                cx.listener(move |this, _, _, cx| this.set_bulk_row(id, false, cx)),
                            ),
                        )
                    } else {
                        l.child(small("Not changed.", theme))
                            .when(row.field.is_some(), |l| {
                                l.child(
                                    link(format!("back-{id:?}"), "Use the folder\u{2019}s", theme)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.set_bulk_row(id, true, cx)
                                        })),
                                )
                            })
                    }
                    .into_any_element(),
                )
            }
            _ => None,
        };
        let col = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(6.0))
            // What the hosts have now can differ: only a change stands out.
            .child(
                div()
                    .when(self.target == Target::Many && !self.bulk.changes(id), |d| {
                        d.opacity(0.55)
                    })
                    .child(control),
            )
            .children(status);
        row_with(row, col, theme, 190.0)
    }

    /// Every row whose label or help contains `query`, under its section.
    pub(super) fn search_view(
        &mut self,
        query: &str,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hits = search(query);
        let mut col = div().flex().flex_col();
        let mut any = false;
        for section in Section::ALL {
            let mut first = true;
            for row in section_rows(section).filter(|r| hits.contains(&r.id)) {
                let Some(control) = self.control(row, ctx, theme, cx) else {
                    continue;
                };
                if first {
                    col = col.child(heading(section.label(), theme));
                    first = false;
                }
                any = true;
                col = col.child(self.framed(row, control, ctx, theme, cx));
            }
        }
        if !any {
            col = col.child(
                div()
                    .py(px(24.0))
                    .text_color(theme.text_muted)
                    .child(opnterm_core::host_editor::no_settings_match(query)),
            );
        }
        col.into_any_element()
    }

    /// A number field for an inheritable setting: empty inherits, with the
    /// inherited value as its placeholder.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn number_ctl<T: Display + 'static>(
        &mut self,
        entity: Entity<TextField>,
        acc: Acc<T>,
        placeholder: String,
        unit: &'static str,
        ctx: &Ctx,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        entity.update(cx, |f, cx| f.set_placeholder(placeholder, cx));
        let empty = entity.read(cx).text().trim().is_empty();
        let note = if ctx.target == Target::Many {
            div().into_any_element()
        } else if empty {
            let e = ctx.resolved(acc.field);
            small(from_text(&(acc.pick)(&e).source, &ctx.snap.folders), theme).into_any_element()
        } else {
            let clear = entity.clone();
            let above = (acc.pick)(&ctx.resolved(acc.field)).source;
            line()
                .gap(px(8.0))
                .child(small(ctx.own_label(), theme))
                .child(
                    use_inherited_text(acc.id, back_text(&above), theme).on_click(cx.listener(
                        move |this, _, _, cx| {
                            clear.update(cx, |f, cx| f.set_text("", cx));
                            this.test = TestState::Idle;
                            cx.notify();
                        },
                    )),
                )
                .into_any_element()
        };
        line()
            .child(div().w(px(130.0)).child(entity))
            .children((!unit.is_empty()).then(|| small(unit, theme)))
            .child(note)
            .into_any_element()
    }
}

/// The link of a text field that drops its value (the click is the
/// caller's).
pub(super) fn use_inherited_text(
    id: &'static str,
    text: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    link(format!("{id}-use-inherited"), text, theme)
}
