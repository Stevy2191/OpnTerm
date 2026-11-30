// SPDX-License-Identifier: GPL-3.0-or-later
//! The highlighting profile editor (mockup `Highlighting.dc.html`), shown
//! in Settings > Appearance & highlighting: profile chips, a rule table, a
//! colour picker and a live preview. Saving writes the profile to the data
//! folder and every open tab recolours.

use std::path::PathBuf;

use gpui::{
    App, AppContext, Context, Entity, FontStyle, FontWeight, HighlightStyle, Hsla,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Subscription, UnderlineStyle, Window, div,
    prelude::*, px,
};
use opnterm_highlight::{ColorRef, Highlighter, Scope, Slot};
use opnterm_state::{Attr, PREVIEW_SAMPLE, ProfileDraft, ProfileLibrary};

use crate::profiles::Profiles;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::{Theme, hsla};
use crate::widgets::{ButtonKind, button, caption, disabled, error_text};

/// One rule's editable fields.
struct RuleFields {
    name: Entity<TextField>,
    pattern: Entity<TextField>,
}

pub struct HighlightEditor {
    /// The profile being edited (its id in the library, before renames).
    selected: String,
    draft: ProfileDraft,
    /// The draft as last loaded or saved, to tell whether it changed.
    saved: ProfileDraft,
    /// The rule whose colour the picker edits.
    rule: Option<usize>,
    fields: Vec<RuleFields>,
    profile_name: Entity<TextField>,
    hex: Entity<TextField>,
    /// The last action's result; `true` for an error.
    note: Option<(String, bool)>,
    _subs: Vec<Subscription>,
}

/// The colour a rule colour shows as in this skin.
fn color_of(c: &ColorRef, theme: &Theme) -> Hsla {
    match c {
        ColorRef::Hex([r, g, b]) => hsla(opnterm_skin::Rgba::rgb(*r, *g, *b)),
        ColorRef::Slot(s) => {
            let rgb = theme.highlight_rgb(*s);
            hsla(opnterm_skin::Rgba::rgb(rgb.r, rgb.g, rgb.b))
        }
    }
}

impl HighlightEditor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let lib = Profiles::lib(cx);
        let first = lib
            .all()
            .first()
            .map(|p| ProfileDraft::from_profile(p))
            .unwrap_or_else(|| ProfileDraft::new_named("New profile", &[]));
        let profile_name = cx.new(|cx| TextField::new(&first.name, cx).placeholder("Profile name"));
        let hex = cx.new(|cx| TextField::new("", cx).mono().placeholder("#rrggbb"));
        let mut editor = HighlightEditor {
            selected: first.id.clone(),
            saved: first.clone(),
            draft: first,
            rule: None,
            fields: Vec::new(),
            profile_name,
            hex,
            note: None,
            _subs: Vec::new(),
        };
        editor.rebuild_fields(cx);
        editor
    }

    fn lib(cx: &App) -> std::sync::Arc<ProfileLibrary> {
        Profiles::lib(cx)
    }

    /// Recreates the text fields after the rule list changed shape.
    fn rebuild_fields(&mut self, cx: &mut Context<Self>) {
        let mut subs = Vec::new();
        let name_field = self.profile_name.clone();
        subs.push(cx.subscribe(&name_field, |this, f, e, cx| {
            if matches!(e, TextFieldEvent::Changed) {
                this.draft.name = f.read(cx).text().to_string();
                cx.notify();
            }
        }));
        self.fields = self
            .draft
            .rules
            .iter()
            .map(|r| RuleFields {
                name: cx.new(|cx| TextField::new(&r.name, cx).placeholder("Rule name")),
                pattern: cx.new(|cx| TextField::new(&r.pattern, cx).mono().placeholder("Pattern")),
            })
            .collect();
        for (i, f) in self.fields.iter().enumerate() {
            subs.push(cx.subscribe(&f.name, move |this, f, e, cx| {
                if matches!(e, TextFieldEvent::Changed) {
                    this.draft.set_name(i, f.read(cx).text());
                    cx.notify();
                }
            }));
            subs.push(cx.subscribe(&f.pattern, move |this, f, e, cx| {
                if matches!(e, TextFieldEvent::Changed) {
                    this.draft.set_pattern(i, f.read(cx).text());
                    cx.notify();
                }
            }));
        }
        let hex = self.hex.clone();
        subs.push(cx.subscribe(&hex, |this, _, e, cx| {
            if matches!(e, TextFieldEvent::Submit) {
                this.apply_hex(cx);
            }
        }));
        self._subs = subs;
        if self.rule.is_some_and(|r| r >= self.draft.rules.len()) {
            self.rule = None;
        }
    }

    fn load(&mut self, draft: ProfileDraft, selected: String, cx: &mut Context<Self>) {
        self.selected = selected;
        self.saved = draft.clone();
        self.draft = draft;
        self.rule = None;
        let name = self.draft.name.clone();
        self.profile_name.update(cx, |f, cx| f.set_text(&name, cx));
        self.rebuild_fields(cx);
        cx.notify();
    }

    fn select_profile(&mut self, id: String, cx: &mut Context<Self>) {
        let lib = Self::lib(cx);
        if let Some(p) = lib.get(&id) {
            self.note = None;
            self.load(ProfileDraft::from_profile(p), id, cx);
        }
    }

    fn taken_ids(cx: &App) -> Vec<String> {
        Self::lib(cx).all().iter().map(|p| p.id.clone()).collect()
    }

    fn new_profile(&mut self, cx: &mut Context<Self>) {
        let taken = Self::taken_ids(cx);
        let refs: Vec<&str> = taken.iter().map(String::as_str).collect();
        let mut d = ProfileDraft::new_named("New profile", &refs);
        d.add_rule();
        let id = d.id.clone();
        self.load(d, id, cx);
        // A new profile counts as changed until it is saved.
        self.saved.rules.clear();
        self.note = Some(("Add rules, then Save.".into(), false));
    }

    fn duplicate(&mut self, cx: &mut Context<Self>) {
        let taken = Self::taken_ids(cx);
        let refs: Vec<&str> = taken.iter().map(String::as_str).collect();
        let name = format!("{} copy", self.draft.name.trim());
        let d = self.draft.duplicate_as(&name, &refs);
        let id = d.id.clone();
        self.load(d, id, cx);
        self.saved.rules.clear();
        self.note = Some(("Copy made. Save to keep it.".into(), false));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let profile = match self.draft.to_profile() {
            Ok(p) => p,
            Err(problems) => {
                self.note = Some((format!("Fix {} problem(s) first.", problems.len()), true));
                cx.notify();
                return;
            }
        };
        let mut lib = (*Self::lib(cx)).clone();
        match lib.save(profile) {
            Ok(()) => {
                Profiles::install(lib, cx);
                self.saved = self.draft.clone();
                self.selected = self.draft.id.clone();
                self.note = Some(("Saved. Open tabs use it now.".into(), false));
            }
            Err(e) => self.note = Some((format!("Could not save: {e}"), true)),
        }
        cx.notify();
    }

    /// Deletes a user profile, or removes an override (the built-in returns).
    fn delete(&mut self, cx: &mut Context<Self>) {
        let mut lib = (*Self::lib(cx)).clone();
        let id = self.selected.clone();
        let was_override = lib.is_override(&id);
        match lib.delete(&id) {
            Ok(()) => {
                Profiles::install(lib, cx);
                self.note = Some((
                    if was_override {
                        "Back to the built-in profile.".into()
                    } else {
                        "Profile deleted.".into()
                    },
                    false,
                ));
                let next = if was_override {
                    Some(id)
                } else {
                    Self::lib(cx).all().first().map(|p| p.id.clone())
                };
                if let Some(next) = next {
                    let keep = self.note.clone();
                    self.select_profile(next, cx);
                    self.note = keep;
                }
            }
            Err(e) => self.note = Some((format!("Could not delete: {e}"), true)),
        }
        cx.notify();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |v, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            v.import_path(&path, cx);
                        }
                    }
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(e)) => {
                        v.note = Some((format!("No file picker is available: {e}"), true))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn import_path(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let mut lib = (*Self::lib(cx)).clone();
        match lib.import(path) {
            Ok(p) => {
                Profiles::install(lib, cx);
                let id = p.id.clone();
                self.select_profile(id, cx);
                self.note = Some((format!("Imported \u{201c}{}\u{201d}.", p.name), false));
            }
            Err(e) => self.note = Some((e.to_string(), true)),
        }
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let file = format!("{}.toml", self.saved.id);
        let rx = cx.prompt_for_new_path(&home, Some(&file));
        let id = self.selected.clone();
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |v, cx| {
                v.note = match chosen {
                    Ok(Ok(Some(path))) => Some(match Self::lib(cx).export(&id, &path) {
                        Ok(()) => (format!("Exported to {}", path.display()), false),
                        Err(e) => (format!("Could not export: {e}"), true),
                    }),
                    Ok(Ok(None)) | Err(_) => return,
                    Ok(Err(e)) => Some((format!("No save panel is available: {e}"), true)),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn add_rule(&mut self, cx: &mut Context<Self>) {
        let i = self.draft.add_rule();
        self.rule = Some(i);
        self.rebuild_fields(cx);
        cx.notify();
    }

    fn remove_rule(&mut self, i: usize, cx: &mut Context<Self>) {
        self.draft.remove_rule(i);
        self.rule = None;
        self.rebuild_fields(cx);
        cx.notify();
    }

    fn move_rule(&mut self, i: usize, j: usize, cx: &mut Context<Self>) {
        self.draft.move_rule(i, j);
        if self.rule == Some(i) {
            self.rule = Some(j);
        }
        self.rebuild_fields(cx);
        cx.notify();
    }

    fn pick_rule(&mut self, i: usize, cx: &mut Context<Self>) {
        self.rule = if self.rule == Some(i) { None } else { Some(i) };
        let hex = self
            .rule
            .and_then(|i| self.draft.rules.get(i))
            .and_then(|r| r.fg)
            .map(|c| match c {
                ColorRef::Hex(_) => c.key(),
                ColorRef::Slot(_) => String::new(),
            })
            .unwrap_or_default();
        self.hex.update(cx, |f, cx| f.set_text(&hex, cx));
        cx.notify();
    }

    fn apply_hex(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.rule else { return };
        let text = self.hex.read(cx).text().trim().to_string();
        let text = if text.starts_with('#') {
            text
        } else {
            format!("#{text}")
        };
        match ColorRef::parse(&text) {
            Some(c @ ColorRef::Hex(_)) => {
                self.draft.set_color(i, Some(c));
                self.note = None;
            }
            _ => self.note = Some(("Use a colour like #ff8800.".into(), true)),
        }
        cx.notify();
    }

    fn set_color(&mut self, c: Option<ColorRef>, cx: &mut Context<Self>) {
        if let Some(i) = self.rule {
            self.draft.set_color(i, c);
            cx.notify();
        }
    }

    // ----- rendering -----

    fn chip(
        &self,
        id: impl Into<gpui::ElementId>,
        label: String,
        selected: bool,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let d = div()
            .id(id)
            .px(px(10.0))
            .h(px(26.0))
            .flex()
            .items_center()
            .rounded(px(13.0))
            .border_1()
            .cursor_pointer()
            .whitespace_nowrap()
            .child(label);
        if selected {
            d.bg(theme.accent_soft)
                .border_color(theme.accent)
                .text_color(theme.text)
        } else {
            d.border_color(theme.border)
                .text_color(theme.text_muted)
                .hover(|h| h.text_color(theme.text))
        }
    }

    fn small_toggle(
        id: impl Into<gpui::ElementId>,
        label: &'static str,
        on: bool,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let d = div()
            .id(id)
            .w(px(22.0))
            .h(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .border_1()
            .cursor_pointer()
            .text_size(px(11.0))
            .child(label);
        if on {
            d.bg(theme.accent_soft)
                .border_color(theme.accent)
                .text_color(theme.text)
        } else {
            d.border_color(theme.border).text_color(theme.text_muted)
        }
    }

    fn preview(&self, theme: &Theme) -> gpui::Div {
        let hl = Highlighter::lenient(&self.draft.preview_profile());
        let mut lines = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(12.0))
            .rounded(px(8.0))
            .bg(theme.bg_input)
            .border_1()
            .border_color(theme.border)
            .font_family(theme.mono_font.clone())
            .text_size(px(12.0))
            .text_color(theme.text);
        for line in PREVIEW_SAMPLE.lines() {
            let runs: Vec<_> = hl
                .spans(line)
                .into_iter()
                .map(|s| {
                    let color = s.fg.as_ref().map(|c| color_of(c, theme));
                    (
                        s.range,
                        HighlightStyle {
                            color,
                            background_color: s.bg.as_ref().map(|c| color_of(c, theme)),
                            font_weight: s.bold.then_some(FontWeight::BOLD),
                            font_style: s.italic.then_some(FontStyle::Italic),
                            underline: s.underline.then_some(UnderlineStyle {
                                thickness: px(1.0),
                                color,
                                wavy: false,
                            }),
                            ..HighlightStyle::default()
                        },
                    )
                })
                .collect();
            lines = lines.child(div().whitespace_nowrap().child(
                StyledText::new(SharedString::from(line.to_string())).with_highlights(runs),
            ));
        }
        lines
    }

    fn picker(&self, i: usize, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let rule = &self.draft.rules[i];
        let mut swatches = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (n, slot) in Slot::ALL.into_iter().enumerate() {
            let c = ColorRef::Slot(slot);
            let on = rule.fg == Some(c);
            swatches = swatches.child(
                div()
                    .id(("swatch", n))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(6.0))
                    .h(px(24.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(if on { theme.accent } else { theme.border })
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(12.0))
                            .h(px(12.0))
                            .rounded(px(3.0))
                            .bg(color_of(&c, theme)),
                    )
                    .child(div().text_size(px(11.0)).child(slot.label()))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_color(Some(c), cx))),
            );
        }
        swatches = swatches.child(
            div()
                .id("swatch-none")
                .flex()
                .items_center()
                .px(px(8.0))
                .h(px(24.0))
                .rounded(px(5.0))
                .border_1()
                .border_color(if rule.fg.is_none() {
                    theme.accent
                } else {
                    theme.border
                })
                .cursor_pointer()
                .text_size(px(11.0))
                .child("None")
                .on_click(cx.listener(|this, _, _, cx| this.set_color(None, cx))),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.bg_panel)
            .child(caption(
                format!("Colour for \u{201c}{}\u{201d}", rule.name),
                theme,
            ))
            .child(swatches)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(caption("Hex", theme))
                    .child(div().w(px(110.0)).child(self.hex.clone()))
                    .child(
                        button("hex-apply", "Apply", ButtonKind::Secondary, theme)
                            .h(px(28.0))
                            .on_click(cx.listener(|this, _, _, cx| this.apply_hex(cx))),
                    ),
            )
    }
}

impl Render for HighlightEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let lib = Self::lib(cx);
        let problems = self.draft.validate();
        let dirty = self.draft != self.saved;
        let is_new = !lib.is_user(&self.selected) && !lib.is_builtin(&self.selected);

        // Profile chips and library actions.
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, p) in lib.all().into_iter().enumerate() {
            let id = p.id.clone();
            chips = chips.child(
                self.chip(("profile", i), p.name.clone(), id == self.selected, &theme)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.select_profile(id.clone(), cx)),
                    ),
            );
        }
        if is_new {
            chips = chips.child(self.chip(
                "profile-new",
                format!("{} (new)", self.draft.name),
                true,
                &theme,
            ));
        }
        chips = chips
            .child(
                self.chip("new-profile", "+ New profile".into(), false, &theme)
                    .on_click(cx.listener(|this, _, _, cx| this.new_profile(cx))),
            )
            .child(
                self.chip("import-profile", "Import".into(), false, &theme)
                    .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
            );
        let export = self.chip("export-profile", "Export".into(), false, &theme);
        chips = chips.child(if is_new {
            disabled(export)
        } else {
            export.on_click(cx.listener(|this, _, _, cx| this.export(cx)))
        });

        // Name and save row.
        let save = button("profile-save", "Save", ButtonKind::Primary, &theme).h(px(30.0));
        let can_save = dirty && problems.is_empty();
        let remove_label = if lib.is_override(&self.selected) {
            Some("Reset to built-in")
        } else if lib.is_user(&self.selected) && !lib.is_builtin(&self.selected) {
            Some("Delete")
        } else {
            None
        };
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(div().w(px(200.0)).child(self.profile_name.clone()))
            .child(div().flex_1())
            .child(
                button("profile-dup", "Duplicate", ButtonKind::Secondary, &theme)
                    .h(px(30.0))
                    .on_click(cx.listener(|this, _, _, cx| this.duplicate(cx))),
            )
            .children(remove_label.map(|l| {
                button("profile-remove", l, ButtonKind::Secondary, &theme)
                    .h(px(30.0))
                    .on_click(cx.listener(|this, _, _, cx| this.delete(cx)))
            }))
            .child(if can_save {
                save.on_click(cx.listener(|this, _, _, cx| this.save(cx)))
            } else {
                disabled(save)
            });

        // Rule table.
        let head = |t: &'static str| caption(t, &theme);
        let mut table = div().flex().flex_col().gap(px(4.0)).child(
            div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .child(div().w(px(120.0)).child(head("Rule")))
                .child(div().flex_1().child(head("Matches (pattern)")))
                .child(div().w(px(24.0)).child(head("")))
                .child(div().w(px(76.0)).child(head("Style")))
                .child(div().w(px(80.0)).child(head("Scope")))
                .child(div().w(px(60.0))),
        );
        let count = self.draft.rules.len();
        for (i, (rule, f)) in self.draft.rules.iter().zip(&self.fields).enumerate() {
            let swatch = div()
                .id(("rule-color", i))
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(5.0))
                .border_1()
                .border_color(if self.rule == Some(i) {
                    theme.accent
                } else {
                    theme.border
                })
                .cursor_pointer()
                .when_some(rule.fg, |d, c| d.bg(color_of(&c, &theme)))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_rule(i, cx)));
            let style = div()
                .w(px(76.0))
                .flex()
                .flex_row()
                .gap(px(3.0))
                .child(
                    Self::small_toggle(("b", i), "B", rule.bold, &theme)
                        .font_weight(FontWeight::BOLD)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.draft.toggle(i, Attr::Bold);
                            cx.notify();
                        })),
                )
                .child(
                    Self::small_toggle(("i", i), "I", rule.italic, &theme)
                        .italic()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.draft.toggle(i, Attr::Italic);
                            cx.notify();
                        })),
                )
                .child(
                    Self::small_toggle(("u", i), "U", rule.underline, &theme)
                        .underline()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.draft.toggle(i, Attr::Underline);
                            cx.notify();
                        })),
                );
            let line = rule.scope == Scope::Line;
            let scope = div().w(px(80.0)).child(
                self.chip(
                    ("scope", i),
                    if line { "whole line" } else { "match" }.into(),
                    line,
                    &theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = if line { Scope::Match } else { Scope::Line };
                    this.draft.set_scope(i, next);
                    cx.notify();
                })),
            );
            let arrow = |id: (&'static str, usize), t: &'static str, enabled: bool| {
                let d = div()
                    .id(id)
                    .w(px(18.0))
                    .text_color(theme.text_muted)
                    .child(t);
                if enabled {
                    d.cursor_pointer().hover(|h| h.text_color(theme.text))
                } else {
                    disabled(d)
                }
            };
            let up = arrow(("up", i), "\u{2191}", i > 0);
            let down = arrow(("down", i), "\u{2193}", i + 1 < count);
            let actions = div()
                .w(px(60.0))
                .flex()
                .flex_row()
                .items_center()
                .child(if i > 0 {
                    up.on_click(cx.listener(move |this, _, _, cx| this.move_rule(i, i - 1, cx)))
                } else {
                    up
                })
                .child(if i + 1 < count {
                    down.on_click(cx.listener(move |this, _, _, cx| this.move_rule(i, i + 1, cx)))
                } else {
                    down
                })
                .child(
                    arrow(("remove", i), "\u{2715}", true)
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_rule(i, cx))),
                );
            table = table.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(120.0)).child(f.name.clone()))
                    .child(div().flex_1().min_w_0().child(f.pattern.clone()))
                    .child(swatch)
                    .child(style)
                    .child(scope)
                    .child(actions),
            );
            if let Some((_, e)) = problems.iter().find(|(n, _)| *n == i) {
                table = table.child(div().pl(px(126.0)).child(error_text(e.clone(), &theme)));
            }
            if self.rule == Some(i) {
                table = table.child(self.picker(i, cx, &theme));
            }
        }
        table = table.child(
            div().flex().child(
                button("add-rule", "+ Add rule", ButtonKind::Ghost, &theme)
                    .on_click(cx.listener(|this, _, _, cx| this.add_rule(cx))),
            ),
        );

        let profile_problem = problems
            .iter()
            .find(|(n, _)| *n == usize::MAX)
            .map(|(_, e)| e.clone());
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .pt(px(14.0))
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Highlighting profiles"),
            )
            .child(caption(
                "Colours output by device type. Only text the device left uncoloured is changed; copied text and logs never are.",
                &theme,
            ))
            .child(chips)
            .child(header)
            .children(profile_problem.map(|e| error_text(e, &theme)))
            .children(self.note.clone().map(|(t, err)| {
                if err {
                    error_text(t, &theme)
                } else {
                    caption(t, &theme)
                }
            }))
            .child(table)
            .child(caption("Live preview", &theme))
            .child(self.preview(&theme))
    }
}
