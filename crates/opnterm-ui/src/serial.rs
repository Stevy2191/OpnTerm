// SPDX-License-Identifier: GPL-3.0-or-later
//! The serial console's views (mockup `Serial.dc.html`): the bar over a
//! serial tab, the card shown when an adapter is plugged in, the list of
//! ports to open one from, and the line's settings for the editors.

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use opnterm_core::model::Inheritable;
use opnterm_core::serial::{
    DataBits, EnterSends, FlowControl, Parity, PortInfo, SPEEDS, SerialLine, StopBits, parse_speed,
};

use crate::dialogs::Dismissed;
use crate::host_editor::controls::{Editing, Inherited, acc, note, small};
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, dropdown, error_text,
    modal_footer, modal_panel, segment, segments, switch,
};

/// What the bar over a serial tab asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SerialBarEvent {
    Break,
    Speed(u32),
    Close,
    Open,
}

/// The bar over a serial tab: how the line is set, Send Break, the speed,
/// and closing or opening the port.
pub struct SerialBar {
    pub line: SerialLine,
    /// The port in use, or the last one.
    pub port: String,
    pub open: bool,
    menu: bool,
}

impl EventEmitter<SerialBarEvent> for SerialBar {}

impl SerialBar {
    pub fn new(line: SerialLine) -> Self {
        SerialBar {
            line,
            port: String::new(),
            open: false,
            menu: false,
        }
    }
}

impl Render for SerialBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let mut speeds = SPEEDS.to_vec();
        if !speeds.contains(&self.line.speed) {
            speeds.insert(0, self.line.speed);
        }
        let items = speeds
            .into_iter()
            .map(|s| {
                DropdownItem::new(
                    s.to_string(),
                    s == self.line.speed,
                    cx.listener(move |this, _, _, cx| {
                        this.menu = false;
                        cx.emit(SerialBarEvent::Speed(s));
                        cx.notify();
                    }),
                )
            })
            .collect();
        let weak = cx.weak_entity();
        let speed = dropdown(
            "serial-speed",
            self.line.speed.to_string(),
            self.menu,
            self.open,
            items,
            cx.listener(|this, _, _, cx| {
                this.menu = !this.menu;
                cx.notify();
            }),
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.menu = false;
                    cx.notify();
                });
            },
            &theme,
        );
        let text = if self.port.is_empty() {
            self.line.text()
        } else {
            format!("{} \u{b7} {}", self.port, self.line.text())
        };
        let small_button = |id: &'static str, label: &'static str, kind| {
            button(id, label, kind, &theme)
                .h(px(26.0))
                .text_size(px(12.0))
        };
        div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.0))
            .w_full()
            .h(px(38.0))
            .px(px(12.0))
            .bg(theme.bg_panel)
            .border_b_1()
            .border_color(theme.border)
            .font_family(theme.ui_font.clone())
            .text_size(px(12.0))
            .text_color(theme.text)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(theme.text_muted)
                    .child(text),
            )
            .when(self.open, |d| {
                d.child(
                    small_button("serial-break", "Send Break", ButtonKind::Secondary)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SerialBarEvent::Break))),
                )
                .child(caption("Speed", &theme))
                .child(div().w(px(104.0)).child(speed))
                .child(
                    small_button("serial-close", "Close port", ButtonKind::Secondary)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SerialBarEvent::Close))),
                )
            })
            .when(!self.open, |d| {
                d.child(
                    small_button("serial-open", "Open port", ButtonKind::Primary)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SerialBarEvent::Open))),
                )
            })
    }
}

/// What the user chose on the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SerialCardEvent {
    /// Open it now, and by itself from now on when `always`.
    Open {
        always: bool,
    },
    Settings,
    Ignore,
}

/// "Serial adapter plugged in".
pub struct SerialCard {
    pub port: PortInfo,
    /// The saved host it would open.
    host: Option<String>,
    speed: u32,
    always: bool,
}

impl EventEmitter<SerialCardEvent> for SerialCard {}

impl SerialCard {
    pub fn new(port: PortInfo, host: Option<String>, speed: u32) -> Self {
        SerialCard {
            port,
            host,
            speed,
            always: false,
        }
    }
}

impl Render for SerialCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let open = match &self.host {
            Some(name) => format!("Open {name}"),
            None => format!("Open console ({})", self.speed),
        };
        div()
            .absolute()
            .right(px(16.0))
            // Above the status bar and a closed tab's Reconnect bar.
            .bottom(px(84.0))
            .w(px(400.0))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(14.0))
            .rounded(px(12.0))
            .bg(theme.bg_panel)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .font_family(theme.ui_font.clone())
            .text_size(px(13.0))
            .text_color(theme.text)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Serial adapter plugged in"),
                    )
                    .child(caption(self.port.text(), &theme)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        button("serial-card-open", open, ButtonKind::Primary, &theme)
                            .min_w_0()
                            .overflow_hidden()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.emit(SerialCardEvent::Open {
                                    always: this.always,
                                })
                            })),
                    )
                    .child(
                        button(
                            "serial-card-settings",
                            "Settings\u{2026}",
                            ButtonKind::Secondary,
                            &theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SerialCardEvent::Settings))),
                    )
                    .child(
                        button(
                            "serial-card-ignore",
                            "Ignore",
                            ButtonKind::Secondary,
                            &theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SerialCardEvent::Ignore))),
                    ),
            )
            .child(
                checkbox(
                    "serial-card-always",
                    self.always,
                    true,
                    div().child("Always open this adapter automatically"),
                    &theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.always = !this.always;
                    cx.notify();
                })),
            )
    }
}

/// Said where no port is there to pick.
pub const NO_ADAPTERS: &str = "No serial adapters found. Plug in the console cable. If it still \
     does not show, it may need its maker\u{2019}s driver (some Prolific PL2303 cables do).";

/// What the port list asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenPort {
    pub port: PortInfo,
    pub speed: u32,
}

/// "Open serial console": the ports of this computer, and the speed.
pub struct SerialPorts {
    ports: Vec<PortInfo>,
    speed: u32,
    other: Entity<TextField>,
    error: Option<String>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<Dismissed> for SerialPorts {}
impl EventEmitter<OpenPort> for SerialPorts {}

impl Focusable for SerialPorts {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SerialPorts {
    pub fn new(ports: Vec<PortInfo>, cx: &mut Context<Self>) -> Self {
        let other = cx.new(|cx| TextField::new("", cx).placeholder("Other"));
        let sub = cx.subscribe(&other, |this: &mut Self, _, ev, cx| match ev {
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            _ => {
                this.error = None;
                cx.notify();
            }
        });
        SerialPorts {
            ports,
            speed: SerialLine::default().speed,
            other,
            error: None,
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }

    /// The ports changed while the list is up.
    pub fn set_ports(&mut self, ports: Vec<PortInfo>, cx: &mut Context<Self>) {
        if self.ports != ports {
            self.ports = ports;
            cx.notify();
        }
    }

    fn pick(&mut self, port: PortInfo, cx: &mut Context<Self>) {
        let typed = self.other.read(cx).text().trim().to_string();
        let speed = if typed.is_empty() {
            Ok(self.speed)
        } else {
            parse_speed(&typed)
        };
        match speed {
            Ok(speed) => {
                cx.emit(OpenPort { port, speed });
                cx.emit(Dismissed);
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
}

impl Render for SerialPorts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let typed = !self.other.read(cx).text().trim().is_empty();
        let mut speeds = segments(&theme);
        for s in SPEEDS {
            speeds = speeds.child(
                segment(
                    SharedString::from(format!("serial-ports-{s}")),
                    s.to_string(),
                    !typed && self.speed == s,
                    true,
                    &theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.speed = s;
                    this.other.update(cx, |f, cx| f.set_text("", cx));
                    cx.notify();
                })),
            );
        }
        let mut list = div()
            .id("serial-ports-list")
            .flex()
            .flex_col()
            .gap(px(8.0))
            .max_h(px(280.0))
            .overflow_y_scroll();
        for (i, p) in self.ports.iter().enumerate() {
            let port = p.clone();
            let name = match &p.usb {
                Some(u) if !u.label.is_empty() => u.label.clone(),
                Some(_) => "USB serial adapter".to_string(),
                None => "Built-in port".to_string(),
            };
            list = list.child(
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
                            .flex_1()
                            .min_w_0()
                            .child(name)
                            .child(caption(p.path.clone(), &theme)),
                    )
                    .child(
                        button(
                            ("serial-ports-open", i),
                            "Open",
                            ButtonKind::Primary,
                            &theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick(port.clone(), cx);
                        })),
                    ),
            );
        }
        backdrop().child(
            modal_panel(560.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.emit(Dismissed);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .p(px(22.0))
                        .child(crate::server_dialogs::title("Open serial console"))
                        .when(self.ports.is_empty(), |d| {
                            d.child(caption(NO_ADAPTERS, &theme))
                        })
                        .child(list)
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(caption("Speed", &theme))
                                .child(speeds.flex_1())
                                .child(div().w(px(90.0)).child(self.other.clone())),
                        )
                        .child(caption(
                            "Most switches use 9600. The rest is 8 data bits, no parity, 1 stop \
                             bit, no flow control; save the console as a host to change it.",
                            &theme,
                        ))
                        .children(self.error.clone().map(|e| error_text(e, &theme))),
                )
                .child(
                    modal_footer(&theme).child(div().flex_1()).child(
                        button("serial-ports-close", "Close", ButtonKind::Secondary, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    ),
                ),
        )
    }
}

/// The text field for a speed the buttons do not have: `line`'s own, or empty.
pub(crate) fn speed_field(line: &Inheritable<SerialLine>, cx: &mut App) -> Entity<TextField> {
    let own = match line {
        Inheritable::Value(l) if !SPEEDS.contains(&l.speed) => l.speed.to_string(),
        _ => String::new(),
    };
    cx.new(|cx| TextField::new(&own, cx).placeholder("Other"))
}

/// The line with the typed speed, if one is typed. `inherited` is what an
/// inheriting line starts from.
pub(crate) fn with_typed_speed(
    line: &Inheritable<SerialLine>,
    typed: &str,
    inherited: &SerialLine,
) -> Result<Inheritable<SerialLine>, String> {
    if typed.trim().is_empty() {
        return Ok(line.clone());
    }
    let speed = parse_speed(typed)?;
    let base = match line {
        Inheritable::Value(l) => l,
        Inheritable::Inherit => inherited,
    };
    Ok(Inheritable::Value(SerialLine {
        speed,
        ..base.clone()
    }))
}

/// The line's settings, for the host editor, Host defaults and folders. The
/// first change copies what is inherited, then all of it is set here.
pub(crate) fn line_ctl<E: Editing, I: Inherited>(
    cur: &Inheritable<SerialLine>,
    other_speed: &Entity<TextField>,
    ctx: &I,
    theme: &Theme,
    cx: &mut Context<E>,
) -> AnyElement {
    let acc = acc!(SerialLine, serial_line);
    let line = match cur {
        Inheritable::Value(l) => l.clone(),
        Inheritable::Inherit => (acc.pick)(&ctx.inherited(acc.field)).value.clone(),
    };
    fn choice<E: Editing, V: Copy + PartialEq + 'static>(
        id: &'static str,
        options: &[(&'static str, V)],
        now: V,
        line: &SerialLine,
        set: fn(&mut SerialLine, V),
        theme: &Theme,
        cx: &mut Context<E>,
    ) -> gpui::Div {
        let mut track = segments(theme);
        for (i, (label, v)) in options.iter().copied().enumerate() {
            let line = line.clone();
            track = track.child(segment((id, i), label, now == v, true, theme).on_click(
                cx.listener(move |this: &mut E, _, _, cx| {
                    let mut l = line.clone();
                    set(&mut l, v);
                    this.settings_mut().serial_line = Inheritable::Value(l);
                    this.edited();
                    cx.notify();
                }),
            ));
        }
        track
    }
    let labelled = |label: &'static str, control: AnyElement| {
        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(small(label, theme))
            .child(control)
    };
    let typed = !other_speed.read(cx).text().trim().is_empty();
    let mut speeds = segments(theme);
    for s in SPEEDS {
        let (line, field) = (line.clone(), other_speed.clone());
        speeds = speeds.child(
            segment(
                SharedString::from(format!("serial-speed-{s}")),
                s.to_string(),
                !typed && line.speed == s,
                true,
                theme,
            )
            .on_click(cx.listener(move |this: &mut E, _, _, cx| {
                field.update(cx, |f, cx| f.set_text("", cx));
                this.settings_mut().serial_line = Inheritable::Value(SerialLine {
                    speed: s,
                    ..line.clone()
                });
                this.edited();
                cx.notify();
            })),
        );
    }
    let bits = choice(
        "serial-bits",
        &[("8", DataBits::Eight), ("7", DataBits::Seven)],
        line.data_bits,
        &line,
        |l, v| l.data_bits = v,
        theme,
        cx,
    );
    let parity = choice(
        "serial-parity",
        &[
            ("None", Parity::None),
            ("Even", Parity::Even),
            ("Odd", Parity::Odd),
        ],
        line.parity,
        &line,
        |l, v| l.parity = v,
        theme,
        cx,
    );
    let stop = choice(
        "serial-stop",
        &[("1", StopBits::One), ("2", StopBits::Two)],
        line.stop_bits,
        &line,
        |l, v| l.stop_bits = v,
        theme,
        cx,
    );
    let flow = choice(
        "serial-flow",
        &[
            ("None", FlowControl::None),
            ("RTS/CTS", FlowControl::Hardware),
            ("XON/XOFF", FlowControl::Software),
        ],
        line.flow,
        &line,
        |l, v| l.flow = v,
        theme,
        cx,
    );
    let enter = choice(
        "serial-enter",
        &[
            ("CR", EnterSends::Cr),
            ("CR+LF", EnterSends::CrLf),
            ("LF", EnterSends::Lf),
        ],
        line.enter,
        &line,
        |l, v| l.enter = v,
        theme,
        cx,
    );
    let echo = {
        let line = line.clone();
        switch("serial-echo", line.local_echo, true, theme).on_click(cx.listener(
            move |this: &mut E, _, _, cx| {
                this.settings_mut().serial_line = Inheritable::Value(SerialLine {
                    local_echo: !line.local_echo,
                    ..line.clone()
                });
                this.edited();
                cx.notify();
            },
        ))
    };
    let row = || {
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_end()
            .gap(px(14.0))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            row()
                .child(labelled("Speed", speeds.w(px(340.0)).into_any_element()))
                .child(div().w(px(90.0)).child(other_speed.clone())),
        )
        .child(
            row()
                .child(labelled("Data bits", bits.w(px(80.0)).into_any_element()))
                .child(labelled("Parity", parity.w(px(170.0)).into_any_element()))
                .child(labelled("Stop bits", stop.w(px(80.0)).into_any_element())),
        )
        .child(
            row()
                .child(labelled(
                    "Flow control",
                    flow.w(px(240.0)).into_any_element(),
                ))
                .child(labelled(
                    "Enter key sends",
                    enter.w(px(170.0)).into_any_element(),
                )),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(echo)
                .child("Show what I type")
                .child(small("only if the device does not", theme)),
        )
        .child(note(acc, cur, ctx, theme, cx))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_speed_keeps_the_rest_of_the_line() {
        let folder = SerialLine {
            parity: Parity::Even,
            ..SerialLine::default()
        };
        let own = with_typed_speed(&Inheritable::Inherit, "74880", &folder);
        assert_eq!(
            own,
            Ok(Inheritable::Value(SerialLine {
                speed: 74880,
                ..folder.clone()
            }))
        );
        assert_eq!(
            with_typed_speed(&Inheritable::Inherit, " ", &folder),
            Ok(Inheritable::Inherit)
        );
        assert!(with_typed_speed(&Inheritable::Inherit, "fast", &folder).is_err());
    }
}
