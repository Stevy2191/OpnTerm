// SPDX-License-Identifier: GPL-3.0-or-later
//! Snippet dialogs: new/edit (name, body, profile) and the `{variable}`
//! prompt shown before a snippet with placeholders is sent.

use std::collections::BTreeMap;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::*, px,
};
use opnterm_core::ids::{SnippetId, WorkspaceId};
use opnterm_core::model::Snippet;
use opnterm_core::order::OrderKey;
use opnterm_state::{AppData, placeholders};

use crate::dialogs::Dismissed;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, backdrop, button, caption, error_text, field, modal_footer, modal_panel,
};

/// New or edit snippet.
pub struct SnippetDialog {
    data: Entity<AppData>,
    workspace: WorkspaceId,
    existing: Option<Snippet>,
    name: Entity<TextField>,
    body: Entity<TextField>,
    /// `(profile id, label)`; `None` is "Any device".
    profiles: Vec<(Option<String>, String)>,
    profile: Option<String>,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for SnippetDialog {}

impl Focusable for SnippetDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl SnippetDialog {
    /// `existing`: the snippet to edit (`None`: a new one, or a copy when
    /// `copy` is given).
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        existing: Option<Snippet>,
        copy: Option<Snippet>,
        profiles: Vec<(Option<String>, String)>,
        default_profile: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = existing.as_ref().or(copy.as_ref());
        let name_text = match (&existing, &copy) {
            (Some(s), _) => s.name.clone(),
            (None, Some(c)) => format!("{} copy", c.name),
            (None, None) => String::new(),
        };
        let body_text = start.map(|s| s.body.clone()).unwrap_or_default();
        let profile = start.map_or(default_profile, |s| s.profile.clone());
        let name = cx.new(|cx| TextField::new(&name_text, cx).placeholder("Interface status"));
        let body = cx.new(|cx| {
            TextField::new(&body_text, cx)
                .mono()
                .multiline()
                .placeholder("show ip interface brief")
        });
        let subs = vec![cx.subscribe(&name, |this: &mut Self, _, e, cx| match e {
            TextFieldEvent::Submit => this.save(cx),
            TextFieldEvent::Cancel => cx.emit(Dismissed),
            TextFieldEvent::Changed => {}
        })];
        SnippetDialog {
            data,
            workspace,
            existing,
            name,
            body,
            profiles,
            profile,
            error: None,
            _subs: subs,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        let body = self.body.read(cx).text().to_string();
        if name.is_empty() {
            self.error = Some("Enter a name.".into());
            cx.notify();
            return;
        }
        if body.trim().is_empty() {
            self.error = Some("Enter the commands to send.".into());
            cx.notify();
            return;
        }
        let snippet = match &self.existing {
            Some(s) => Snippet {
                name,
                body,
                profile: self.profile.clone(),
                ..s.clone()
            },
            None => {
                let last = self
                    .data
                    .read(cx)
                    .snippets(self.workspace)
                    .iter()
                    .map(|s| s.order_key.clone())
                    .max();
                Snippet {
                    id: SnippetId::new(),
                    workspace: self.workspace,
                    name,
                    body,
                    profile: self.profile.clone(),
                    order_key: OrderKey::between(last.as_ref(), None),
                }
            }
        };
        let r = self.data.update(cx, |d, cx| {
            let r = d.save_snippet(&snippet);
            cx.notify();
            r
        });
        match r {
            Ok(()) => cx.emit(Dismissed),
            Err(e) => {
                self.error = Some(format!("Could not save: {e}"));
                cx.notify();
            }
        }
    }
}

impl Render for SnippetDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let title = if self.existing.is_some() {
            "Edit snippet"
        } else {
            "New snippet"
        };
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, (id, label)) in self.profiles.iter().enumerate() {
            let on = *id == self.profile;
            let id = id.clone();
            chips = chips.child(
                div()
                    .id(("snippet-profile", i))
                    .px(px(10.0))
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .rounded(px(13.0))
                    .border_1()
                    .cursor_pointer()
                    .when(on, |d| {
                        d.bg(theme.accent_soft)
                            .border_color(theme.accent)
                            .text_color(theme.text)
                    })
                    .when(!on, |d| {
                        d.border_color(theme.border).text_color(theme.text_muted)
                    })
                    .child(label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.profile = id.clone();
                        cx.notify();
                    })),
            );
        }
        let vars = placeholders(self.body.read(cx).text());
        backdrop().child(
            modal_panel(560.0, &theme)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(field("Name", self.name.clone(), &theme))
                        .child(field(
                            "Commands",
                            div().min_h(px(120.0)).child(self.body.clone()),
                            &theme,
                        ))
                        .child(caption(
                            if vars.is_empty() {
                                "Write {name} where a value should be asked for when sending, e.g. int {port}.".to_string()
                            } else {
                                format!("Asks for: {}", vars.join(", "))
                            },
                            &theme,
                        ))
                        .child(field("Show for", chips, &theme))
                        .children(self.error.clone().map(|e| error_text(e, &theme))),
                )
                .child(
                    modal_footer(&theme)
                        .child(div().flex_1())
                        .child(
                            button(
                                "cancel",
                                s.get("cancel", false).to_string(),
                                ButtonKind::Secondary,
                                &theme,
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                        )
                        .child(
                            button(
                                "save",
                                s.get("save", false).to_string(),
                                ButtonKind::Primary,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                ),
        )
    }
}

type OnValues = Box<dyn Fn(BTreeMap<String, String>, &mut App)>;

/// Asks for each `{variable}` of a snippet, in order.
pub struct VariablesDialog {
    title: SharedString,
    fields: Vec<(String, Entity<TextField>)>,
    on_send: OnValues,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for VariablesDialog {}

impl Focusable for VariablesDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields[0].1.focus_handle(cx)
    }
}

impl VariablesDialog {
    /// `vars` must not be empty.
    pub fn new(
        snippet_name: &str,
        vars: Vec<String>,
        on_send: impl Fn(BTreeMap<String, String>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let fields: Vec<(String, Entity<TextField>)> = vars
            .into_iter()
            .map(|v| {
                let f = cx.new(|cx| TextField::new("", cx).mono().placeholder(v.clone()));
                (v, f)
            })
            .collect();
        let subs = fields
            .iter()
            .map(|(_, f)| {
                cx.subscribe(f, |this: &mut Self, _, e, cx| match e {
                    TextFieldEvent::Submit => this.send(cx),
                    TextFieldEvent::Cancel => cx.emit(Dismissed),
                    TextFieldEvent::Changed => {}
                })
            })
            .collect();
        VariablesDialog {
            title: format!("Send \u{201c}{snippet_name}\u{201d}").into(),
            fields,
            on_send: Box::new(on_send),
            _subs: subs,
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let values = self
            .fields
            .iter()
            .map(|(n, f)| (n.clone(), f.read(cx).text().to_string()))
            .collect();
        cx.emit(Dismissed);
        (self.on_send)(values, cx);
    }
}

impl Render for VariablesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let mut body = div().flex().flex_col().gap(px(12.0)).p(px(20.0)).child(
            div()
                .text_size(px(16.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(self.title.clone()),
        );
        for (n, f) in &self.fields {
            body = body.child(field(n.clone(), f.clone(), &theme));
        }
        backdrop().child(
            modal_panel(420.0, &theme).child(body).child(
                modal_footer(&theme)
                    .child(div().flex_1())
                    .child(
                        button(
                            "cancel",
                            s.get("cancel", false).to_string(),
                            ButtonKind::Secondary,
                            &theme,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    )
                    .child(
                        button(
                            "send",
                            s.get("send", false).to_string(),
                            ButtonKind::Primary,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                    ),
            ),
        )
    }
}
