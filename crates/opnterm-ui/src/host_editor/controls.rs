// SPDX-License-Identifier: GPL-3.0-or-later
//! Controls the host editor, the folder's Host settings and anything else
//! that edits a [`HostSettings`] share: an inherited value is shown as the
//! value it resolves to with "From X" beside it, and "Use the folder's" puts it
//! back. Nothing here writes an override until the user picks a value.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::*, px,
};
use opnterm_core::host_editor::{Target, back_text, from_text};
use opnterm_core::inherit::{EffectiveSettings, InheritField, Sourced};
use opnterm_core::model::{Folder, HostSettings, Inheritable};

use crate::theme::Theme;
use crate::widgets::{DropdownItem, dropdown, segment, segments, switch};

/// What the controls need from the editor they live in.
pub(crate) trait Editing: Sized + 'static {
    fn settings_mut(&mut self) -> &mut HostSettings;
    fn set_dd(&mut self, id: Option<&'static str>, cx: &mut Context<Self>);
    /// A setting was changed (an earlier "Test connection" result is stale).
    fn edited(&mut self) {}
    /// "Use inherited" was picked for `field`: empty what is typed for it.
    fn dropped(&mut self, _field: InheritField, _cx: &mut Context<Self>) {}
}

/// What an inherited setting resolves to, for "from X".
pub(crate) trait Inherited {
    /// The settings as they resolve with `field` back to inherit.
    fn inherited(&self, field: InheritField) -> EffectiveSettings;
    fn folders(&self) -> &[Folder];
    fn target(&self) -> Target;
    /// "Set on this host", "Set on this folder".
    fn own_label(&self) -> &'static str {
        self.target().own_text()
    }
}

/// How one inheritable setting is read and written: the value on the
/// editor's settings, and what it resolves to above.
pub(crate) struct Acc<T: 'static> {
    /// Also the id of the control and of its dropdown.
    pub id: &'static str,
    pub field: InheritField,
    pub set: fn(&mut HostSettings, Inheritable<T>),
    pub pick: fn(&EffectiveSettings) -> &Sourced<T>,
}

impl<T> Clone for Acc<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Acc<T> {}

/// `acc!(Tmux, tmux)`: the [`Acc`] of `HostSettings::tmux`.
macro_rules! acc {
    ($variant:ident, $field:ident) => {
        $crate::host_editor::controls::Acc {
            id: stringify!($field),
            field: opnterm_core::inherit::InheritField::$variant,
            set: |s, v| s.$field = v,
            pick: |e| &e.$field,
        }
    };
}
pub(crate) use acc;

/// Small muted text, such as "from Servers".
pub(crate) fn small(text: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .text_size(px(11.5))
        .text_color(theme.text_muted)
        .child(text.into())
}

/// "Use the folder's": drops this level's value.
pub(crate) fn use_inherited<E: Editing, T: 'static>(
    acc: Acc<T>,
    text: &'static str,
    theme: &Theme,
    cx: &mut Context<E>,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("{}-use-inherited", acc.id)))
        .text_size(px(12.0))
        .text_color(theme.accent)
        .cursor_pointer()
        .child(text)
        .on_click(cx.listener(move |this: &mut E, _, _, cx| {
            (acc.set)(this.settings_mut(), Inheritable::Inherit);
            this.dropped(acc.field, cx);
            this.edited();
            cx.notify();
        }))
}

/// "From X" while inherited, or "Set on this host" with "Use the
/// folder's". Several hosts have no one place: their rows say it.
pub(crate) fn note<E: Editing, I: Inherited, T: 'static>(
    acc: Acc<T>,
    cur: &Inheritable<T>,
    ctx: &I,
    theme: &Theme,
    cx: &mut Context<E>,
) -> AnyElement {
    if ctx.target() == Target::Many {
        return div().into_any_element();
    }
    match cur {
        Inheritable::Inherit => {
            let e = ctx.inherited(acc.field);
            small(from_text(&(acc.pick)(&e).source, ctx.folders()), theme).into_any_element()
        }
        Inheritable::Value(_) => {
            let above = (acc.pick)(&ctx.inherited(acc.field)).source;
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(small(ctx.own_label(), theme))
                .child(use_inherited(acc, back_text(&above), theme, cx))
                .into_any_element()
        }
    }
}

/// An on/off switch for an inheritable flag, with its note.
pub(crate) fn switch_ctl<E: Editing, I: Inherited>(
    acc: Acc<bool>,
    cur: &Inheritable<bool>,
    enabled: bool,
    ctx: &I,
    theme: &Theme,
    cx: &mut Context<E>,
) -> AnyElement {
    let inherited = (acc.pick)(&ctx.inherited(acc.field)).value;
    let on = match cur {
        Inheritable::Value(v) => *v,
        Inheritable::Inherit => inherited,
    };
    let sw = switch(SharedString::from(acc.id), on, enabled, theme);
    let sw = if enabled {
        sw.on_click(cx.listener(move |this: &mut E, _, _, cx| {
            (acc.set)(this.settings_mut(), Inheritable::Value(!on));
            this.edited();
            cx.notify();
        }))
    } else {
        sw
    };
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .child(sw)
        .child(note(acc, cur, ctx, theme, cx))
        .into_any_element()
}

/// A compact dropdown for an inheritable choice; its last item is "Use
/// the folder's". `options` must include what the setting resolves to.
pub(crate) fn select_ctl<E: Editing, I: Inherited, T: Clone + PartialEq + 'static>(
    acc: Acc<T>,
    cur: &Inheritable<T>,
    open: Option<&'static str>,
    options: Vec<(String, T)>,
    ctx: &I,
    theme: &Theme,
    cx: &mut Context<E>,
) -> AnyElement {
    let effective = match cur {
        Inheritable::Value(v) => v.clone(),
        Inheritable::Inherit => (acc.pick)(&ctx.inherited(acc.field)).value.clone(),
    };
    let shown = options
        .iter()
        .find(|(_, v)| *v == effective)
        .map_or_else(|| "Custom".to_string(), |(l, _)| l.clone());
    let id = acc.id;
    let mut items: Vec<DropdownItem> = options
        .into_iter()
        .map(|(label, v)| {
            let selected = matches!(cur, Inheritable::Value(c) if *c == v);
            DropdownItem::new(
                label,
                selected,
                cx.listener(move |this: &mut E, _, _, cx| {
                    (acc.set)(this.settings_mut(), Inheritable::Value(v.clone()));
                    this.edited();
                    this.set_dd(None, cx);
                }),
            )
        })
        .collect();
    if ctx.target() != Target::Many {
        let above = (acc.pick)(&ctx.inherited(acc.field)).source;
        items.push(DropdownItem::new(
            back_text(&above),
            matches!(cur, Inheritable::Inherit),
            cx.listener(move |this: &mut E, _, _, cx| {
                (acc.set)(this.settings_mut(), Inheritable::Inherit);
                this.edited();
                this.set_dd(None, cx);
            }),
        ));
    }
    let weak = cx.weak_entity();
    let dd = dropdown(
        id,
        shown,
        open == Some(id),
        true,
        items,
        cx.listener(move |this: &mut E, _, _, cx| this.set_dd(Some(id), cx)),
        move |_, cx| {
            let _ = weak.update(cx, |this, cx| this.set_dd(None, cx));
        },
        theme,
    );
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .child(div().w(px(230.0)).child(dd))
        .child(note(acc, cur, ctx, theme, cx))
        .into_any_element()
}

/// A segmented choice for an inheritable setting with two or three long
/// options, with its note.
pub(crate) fn seg_ctl<E: Editing, I: Inherited, T: Clone + PartialEq + 'static>(
    acc: Acc<T>,
    cur: &Inheritable<T>,
    options: Vec<(String, T)>,
    enabled: bool,
    ctx: &I,
    theme: &Theme,
    cx: &mut Context<E>,
) -> AnyElement {
    let effective = match cur {
        Inheritable::Value(v) => v.clone(),
        Inheritable::Inherit => (acc.pick)(&ctx.inherited(acc.field)).value.clone(),
    };
    let mut track = segments(theme);
    for (i, (label, v)) in options.into_iter().enumerate() {
        let seg = segment((acc.id, i), label, effective == v, enabled, theme);
        track = track.child(if enabled {
            seg.on_click(cx.listener(move |this: &mut E, _, _, cx| {
                (acc.set)(this.settings_mut(), Inheritable::Value(v.clone()));
                this.edited();
                cx.notify();
            }))
        } else {
            seg
        });
    }
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(track)
        .child(note(acc, cur, ctx, theme, cx))
        .into_any_element()
}

/// A removable chip: `text` and a ×.
pub(crate) fn chip(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    mono: bool,
    theme: &Theme,
    on_remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let id: SharedString = id.into();
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .bg(theme.border)
        .text_size(px(12.0))
        .max_w_full()
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .when(mono, |d| d.font_family(theme.mono_font.clone()))
                .child(text.into()),
        )
        .child(
            div()
                .id(ElementId::Name(id))
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(|s| s.text_color(theme.text))
                .child("\u{d7}")
                .on_click(on_remove),
        )
}

/// A row of chips that wraps.
pub(crate) fn chips() -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
}
