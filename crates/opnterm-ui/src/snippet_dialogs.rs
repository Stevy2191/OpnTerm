// SPDX-License-Identifier: GPL-3.0-or-later
//! Snippet dialogs: new/edit (name, body, profile) and the `{variable}`
//! prompt shown before a snippet with placeholders is sent.

use std::collections::BTreeMap;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::*, px,
};
use opnterm_core::ids::{HostId, SnippetId, WorkspaceId};
use opnterm_core::model::Snippet;
use opnterm_core::order::OrderKey;
use opnterm_state::{AppData, placeholders};

use crate::dialogs::Dismissed;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, checkbox, dropdown, error_text, field,
    modal_footer, modal_panel,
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
    /// Only for these hosts (#103); empty: every host.
    hosts: Vec<HostId>,
    /// "Save output by default" (#17).
    save_output: bool,
    /// Types a host's name to add it.
    host_search: Entity<TextField>,
    /// The folder it is listed in (#109); empty: none.
    folder: Entity<TextField>,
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
    /// Fills in the name and the text (a snippet made from the command
    /// history, #105).
    pub fn prefill(&mut self, name: &str, body: &str, cx: &mut Context<Self>) {
        self.name.update(cx, |f, cx| f.set_text(name, cx));
        self.body.update(cx, |f, cx| f.set_text(body, cx));
    }

    /// `existing`: the snippet to edit (`None`: a new one, or a copy when
    /// `copy` is given). `for_host`: a new one starts as only for it.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        data: Entity<AppData>,
        workspace: WorkspaceId,
        existing: Option<Snippet>,
        copy: Option<Snippet>,
        profiles: Vec<(Option<String>, String)>,
        default_profile: Option<String>,
        for_host: Option<HostId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = existing.as_ref().or(copy.as_ref());
        let save_output = start.is_some_and(|s| s.save_output);
        let name_text = match (&existing, &copy) {
            (Some(s), _) => s.name.clone(),
            (None, Some(c)) => format!("{} copy", c.name),
            (None, None) => String::new(),
        };
        let body_text = start.map(|s| s.body.clone()).unwrap_or_default();
        let profile = start.map_or(default_profile, |s| s.profile.clone());
        let hosts = start.map_or_else(|| for_host.into_iter().collect(), |s| s.hosts.clone());
        let host_search =
            cx.new(|cx| TextField::new("", cx).placeholder("Type a host\u{2019}s name to add it"));
        let folder_text = start.map(|s| s.folder.clone()).unwrap_or_default();
        let folder = cx.new(|cx| TextField::new(&folder_text, cx).placeholder("None"));
        let name = cx.new(|cx| TextField::new(&name_text, cx).placeholder("Interface status"));
        let body = cx.new(|cx| {
            TextField::new(&body_text, cx)
                .mono()
                .multiline()
                .placeholder("show ip interface brief")
        });
        let subs = vec![
            cx.subscribe(&name, |this: &mut Self, _, e, cx| match e {
                TextFieldEvent::Submit => this.save(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => {}
            }),
            cx.subscribe(&folder, |this: &mut Self, _, e, cx| match e {
                TextFieldEvent::Submit => this.save(cx),
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => cx.notify(),
            }),
            cx.subscribe(&host_search, |this: &mut Self, _, e, cx| match e {
                TextFieldEvent::Submit => {
                    if let Some((id, _)) = this.host_matches(cx).first() {
                        this.add_host(*id, cx);
                    }
                }
                TextFieldEvent::Cancel => cx.emit(Dismissed),
                TextFieldEvent::Changed => cx.notify(),
            }),
        ];
        SnippetDialog {
            data,
            workspace,
            existing,
            name,
            body,
            profiles,
            profile,
            hosts,
            save_output,
            host_search,
            folder,
            error: None,
            _subs: subs,
        }
    }

    /// The workspace's hosts, `(id, name)`, by name.
    fn workspace_hosts(&self, cx: &App) -> Vec<(HostId, String)> {
        let mut v: Vec<_> = self
            .data
            .read(cx)
            .snapshot(self.workspace)
            .map(|s| s.hosts.iter().map(|h| (h.id, h.name.clone())).collect())
            .unwrap_or_default();
        v.sort_by_key(|(_, n): &(HostId, String)| n.to_lowercase());
        v
    }

    /// Hosts matching what is typed, not chosen yet (at most 6).
    fn host_matches(&self, cx: &App) -> Vec<(HostId, String)> {
        let q = self.host_search.read(cx).text().trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        self.workspace_hosts(cx)
            .into_iter()
            .filter(|(id, n)| !self.hosts.contains(id) && n.to_lowercase().contains(&q))
            .take(6)
            .collect()
    }

    fn add_host(&mut self, id: HostId, cx: &mut Context<Self>) {
        if !self.hosts.contains(&id) {
            self.hosts.push(id);
        }
        self.host_search.update(cx, |f, cx| f.set_text("", cx));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        let body = self.body.read(cx).text().to_string();
        let folder = opnterm_state::clean_folder(self.folder.read(cx).text());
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
                save_output: self.save_output,
                name,
                body,
                profile: self.profile.clone(),
                hosts: self.hosts.clone(),
                folder,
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
                    save_output: self.save_output,
                    id: SnippetId::new(),
                    workspace: self.workspace,
                    name,
                    body,
                    profile: self.profile.clone(),
                    order_key: OrderKey::between(last.as_ref(), None),
                    hosts: self.hosts.clone(),
                    folder,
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
        let names = self.workspace_hosts(cx);
        let chip = |id: (&'static str, usize), label: String, on: bool| {
            div()
                .id(id)
                .px(px(10.0))
                .h(px(26.0))
                .flex()
                .items_center()
                .gap(px(6.0))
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
                .child(label)
        };
        let mut host_chips = div().flex().flex_row().flex_wrap().gap(px(6.0)).child(
            chip(
                ("snippet-every-host", 0),
                "Every host".into(),
                self.hosts.is_empty(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.hosts.clear();
                cx.notify();
            })),
        );
        for (i, id) in self.hosts.iter().enumerate() {
            let id = *id;
            let name = names
                .iter()
                .find(|(h, _)| *h == id)
                .map_or_else(|| "a deleted host".to_string(), |(_, n)| n.clone());
            host_chips = host_chips.child(
                chip(("snippet-host", i), format!("{name}  \u{d7}"), true).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.hosts.retain(|h| *h != id);
                        cx.notify();
                    },
                )),
            );
        }
        let mut matches = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, (id, name)) in self.host_matches(cx).into_iter().enumerate() {
            matches = matches.child(
                chip(("snippet-host-add", i), format!("+ {name}"), false)
                    .on_click(cx.listener(move |this, _, _, cx| this.add_host(id, cx))),
            );
        }
        let vars = placeholders(self.body.read(cx).text());
        // The workspace's folders, to pick one (the one typed is marked).
        let typed = self.folder.read(cx).text().to_string();
        let mut folder_chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
        let folders = opnterm_state::folder_names(
            self.data
                .read(cx)
                .snippets(self.workspace)
                .iter()
                .map(|s| s.folder.as_str()),
        );
        for (i, name) in folders.into_iter().enumerate() {
            let on = opnterm_state::in_folder(&typed, &name);
            folder_chips =
                folder_chips.child(chip(("snippet-folder", i), name.clone(), on).on_click(
                    cx.listener(move |this, _, _, cx| {
                        let pick = if on { String::new() } else { name.clone() };
                        this.folder.update(cx, |f, cx| f.set_text(&pick, cx));
                        cx.notify();
                    }),
                ));
        }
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
                        .child(field(
                            "Folder",
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(self.folder.clone())
                                .child(folder_chips),
                            &theme,
                        ))
                        .child(field("Show for", chips, &theme))
                        .child(field(
                            "For hosts",
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(host_chips)
                                .child(self.host_search.clone())
                                .child(matches),
                            &theme,
                        ))
                        .child(
                            checkbox(
                                "snippet-save-output",
                                self.save_output,
                                true,
                                "Save output by default (Send saves what it prints to a file)",
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_output = !this.save_output;
                                cx.notify();
                            })),
                        )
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

type OnPlace = Box<dyn Fn(opnterm_state::output_save::SavePlace, &mut App)>;

/// "Send and save output..." (#17): the folder the files go in and their
/// name pattern, filled with what this snippet used last time.
pub struct SaveOutputDialog {
    title: SharedString,
    /// What the targets are, for the line under the title ("3 tabs").
    targets: SharedString,
    folder: Entity<TextField>,
    pattern: Entity<TextField>,
    /// The first target's host, for the preview.
    sample: opnterm_core::output_name::NameVars,
    /// Backup destinations (#21) to save to instead of a folder.
    destinations: Vec<opnterm_core::destinations::Destination>,
    /// The one chosen; `None`: the folder below.
    destination: Option<opnterm_core::ids::DestinationId>,
    destination_open: bool,
    error: Option<String>,
    on_save: OnPlace,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Dismissed> for SaveOutputDialog {}

impl Focusable for SaveOutputDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.pattern.focus_handle(cx)
    }
}

impl SaveOutputDialog {
    pub fn new(
        snippet_name: &str,
        targets: String,
        place: opnterm_state::output_save::SavePlace,
        sample: opnterm_core::output_name::NameVars,
        destinations: Vec<opnterm_core::destinations::Destination>,
        on_save: impl Fn(opnterm_state::output_save::SavePlace, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let destination = place
            .destination
            .filter(|id| destinations.iter().any(|d| d.id == *id));
        let folder = cx.new(|cx| {
            TextField::new(&place.folder, cx)
                .mono()
                .placeholder("Choose a folder")
        });
        let pattern = cx.new(|cx| TextField::new(&place.pattern, cx).mono());
        let subs = [&folder, &pattern]
            .into_iter()
            .map(|f| {
                cx.subscribe(f, |this: &mut Self, _, e, cx| match e {
                    TextFieldEvent::Submit => this.save(cx),
                    TextFieldEvent::Cancel => cx.emit(Dismissed),
                    TextFieldEvent::Changed => {
                        this.error = None;
                        cx.notify();
                    }
                })
            })
            .collect();
        SaveOutputDialog {
            title: format!("Send \u{201c}{snippet_name}\u{201d} and save its output").into(),
            targets: targets.into(),
            folder,
            pattern,
            sample,
            destinations,
            destination,
            destination_open: false,
            error: None,
            on_save: Box::new(on_save),
            _subs: subs,
        }
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update(cx, |v, cx| {
                    let text = p.to_string_lossy().to_string();
                    v.folder.update(cx, |f, cx| f.set_text(&text, cx));
                    v.error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn chosen(&self) -> Option<&opnterm_core::destinations::Destination> {
        let id = self.destination?;
        self.destinations.iter().find(|d| d.id == id)
    }

    fn preview(&self, cx: &App) -> Result<String, String> {
        let pattern = match self.chosen() {
            Some(d) => d.pattern.clone(),
            None => self.pattern.read(cx).text().to_string(),
        };
        let parts = opnterm_core::output_name::expand(&pattern, &self.sample)?;
        Ok(parts.join("/"))
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.chosen() {
            let place = opnterm_state::output_save::SavePlace {
                folder: self.folder.read(cx).text().trim().to_string(),
                pattern: self.pattern.read(cx).text().trim().to_string(),
                destination: Some(d.id),
            };
            cx.emit(Dismissed);
            (self.on_save)(place, cx);
            return;
        }
        let folder = self.folder.read(cx).text().trim().to_string();
        if folder.is_empty() {
            self.error = Some("Choose the folder to save in.".into());
            cx.notify();
            return;
        }
        if !std::path::Path::new(&folder).is_dir() {
            self.error = Some("That folder does not exist.".into());
            cx.notify();
            return;
        }
        if let Err(e) = self.preview(cx) {
            self.error = Some(e);
            cx.notify();
            return;
        }
        let place = opnterm_state::output_save::SavePlace {
            folder,
            pattern: self.pattern.read(cx).text().trim().to_string(),
            destination: None,
        };
        cx.emit(Dismissed);
        (self.on_save)(place, cx);
    }
}

impl Render for SaveOutputDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = &theme.strings;
        let preview = match self.preview(cx) {
            Ok(p) => format!("For example: {p}"),
            Err(e) => e,
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(20.0))
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.title.clone()),
            )
            .child(caption(self.targets.to_string(), &theme));
        let body = if self.destinations.is_empty() {
            body
        } else {
            let mut items = vec![DropdownItem::new(
                "A folder on this computer".to_string(),
                self.destination.is_none(),
                cx.listener(|this, _, _, cx| {
                    this.destination = None;
                    this.destination_open = false;
                    cx.notify();
                }),
            )];
            for d in &self.destinations {
                let id = d.id;
                items.push(DropdownItem::new(
                    format!("{} \u{b7} {}", d.name, d.place.kind_label()),
                    self.destination == Some(id),
                    cx.listener(move |this, _, _, cx| {
                        this.destination = Some(id);
                        this.destination_open = false;
                        this.error = None;
                        cx.notify();
                    }),
                ));
            }
            let label = self
                .chosen()
                .map_or("A folder on this computer".to_string(), |d| {
                    format!("{} \u{b7} {}", d.name, d.place.kind_label())
                });
            let weak = cx.weak_entity();
            body.child(field(
                "Save to",
                dropdown(
                    "save-to",
                    label,
                    self.destination_open,
                    true,
                    items,
                    cx.listener(|this, _, _, cx| {
                        this.destination_open = !this.destination_open;
                        cx.notify();
                    }),
                    move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.destination_open = false;
                            cx.notify();
                        });
                    },
                    &theme,
                ),
                &theme,
            ))
        };
        let body = if let Some(d) = self.chosen() {
            body.child(caption(
                format!(
                    "Named by the destination: {}. Its retention and \u{201c}only when \
                     changed\u{201d} apply.",
                    d.pattern
                ),
                &theme,
            ))
        } else {
            body.child(field(
                "Folder",
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(div().flex_1().child(self.folder.clone()))
                    .child(
                        button(
                            "choose-folder",
                            "Choose\u{2026}".to_string(),
                            ButtonKind::Secondary,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
                    ),
                &theme,
            ))
            .child(field("File name", self.pattern.clone(), &theme))
            .child(caption(
                "{host}, {folder} (its folders in OpnTerm), {date} and {time}; a / makes folders. \
                 Paging is turned off first where the device type knows how."
                    .to_string(),
                &theme,
            ))
        };
        let body = body
            .child(caption(preview, &theme))
            .children(self.error.clone().map(|e| error_text(e, &theme)));
        backdrop().child(
            modal_panel(520.0, &theme).child(body).child(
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
                            "send-save",
                            "Send and save".to_string(),
                            ButtonKind::Primary,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            ),
        )
    }
}
