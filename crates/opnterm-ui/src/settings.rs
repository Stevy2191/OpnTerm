// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings (mockup `Settings.dc.html`): fonts and sizes, skin,
//! highlighting profiles, wording, auto-lock, Option as Meta, update check
//! and the master password.
//!
//! [`AppSettings`] is the GPUI global that holds the settings file; every
//! change is saved at once and applied (theme, terminals, auto-lock).

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowAppearance, div, font,
    prelude::*, px,
};
use opnterm_core::ids::WorkspaceId;
use opnterm_skin::{Builtin, builtin};
use opnterm_state::{
    AppData, CheckStatus, Settings, SettingsFile, SkinChoice, check_status_text, font_choice_label,
    mono_families, sort_families,
};

use crate::LockVault;
use crate::dialogs::Dismissed;
use crate::highlight_editor::HighlightEditor;
use crate::modal::ModalLayer;
use crate::theme::{Theme, ThemeOverrides};
use crate::vault_dialogs::ChangePasswordDialog;
use crate::widgets::{
    ButtonKind, DropdownItem, backdrop, button, caption, disabled, dropdown, modal_footer,
    modal_panel, segment, switch,
};

/// The settings file, as a GPUI global.
pub struct AppSettings {
    file: SettingsFile,
    /// `None`: settings are not saved (no data directory).
    path: Option<PathBuf>,
}

impl Global for AppSettings {}

impl AppSettings {
    pub fn new(file: SettingsFile, path: Option<PathBuf>) -> Self {
        AppSettings { file, path }
    }

    /// The current settings (defaults if none were installed).
    pub fn get(cx: &App) -> Settings {
        cx.try_global::<AppSettings>()
            .map(|s| s.file.settings.clone())
            .unwrap_or_default()
    }

    /// Changes the settings, saves them and applies the appearance.
    pub fn update(cx: &mut App, f: impl FnOnce(&mut Settings)) {
        if !cx.has_global::<AppSettings>() {
            cx.set_global(AppSettings::new(SettingsFile::default(), None));
        }
        let changed = cx.update_global::<AppSettings, _>(|s, _| {
            let before = s.file.settings.clone();
            f(&mut s.file.settings);
            let changed = before != s.file.settings;
            if changed
                && let Some(p) = &s.path
                && let Err(e) = s.file.save(p)
            {
                eprintln!("OpnTerm: could not save settings: {e}");
            }
            changed
        });
        if changed {
            apply_appearance(cx);
        }
    }
}

/// Whether the system appearance is dark.
pub fn system_is_dark(cx: &App) -> bool {
    matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// The built-in skin the settings choose, given the system appearance.
pub fn chosen_skin(s: &Settings, system_dark: bool) -> Builtin {
    match s.skin {
        SkinChoice::Copper => Builtin::Copper,
        SkinChoice::Steampunk => Builtin::Steampunk,
        SkinChoice::Cursed => Builtin::Cursed,
        _ if s.skin.is_dark(system_dark) => Builtin::DefaultDark,
        _ => Builtin::DefaultLight,
    }
}

/// Installs the theme for the current settings (skin, UI font, wording).
pub fn apply_appearance(cx: &mut App) {
    let s = AppSettings::get(cx);
    let skin = builtin(chosen_skin(&s, system_is_dark(cx)));
    let o = ThemeOverrides {
        ui_font: s.ui_font.clone(),
        ui_size: s.ui_size,
        plain_wording: s.plain_wording,
    };
    Theme::install_with(&skin.skin, &o, cx);
}

/// Installed font families: all of them, and the monospaced ones.
#[derive(Clone, Default)]
struct FontLists {
    all: Arc<Vec<String>>,
    mono: Arc<Vec<String>>,
}

impl Global for FontLists {}

/// Lists installed families once per run. A family counts as monospaced
/// when `i` and `W` have the same advance.
fn font_lists(cx: &mut App) -> FontLists {
    if let Some(l) = cx.try_global::<FontLists>() {
        return l.clone();
    }
    let ts = cx.text_system().clone();
    let mut all = ts.all_font_names();
    sort_families(&mut all);
    let measured = all.iter().map(|name| {
        let id = ts.resolve_font(&font(name.clone()));
        // A family that falls back to another font is not measured.
        let real = ts
            .get_font_for_id(id)
            .is_some_and(|f| f.family.as_ref() == name);
        let adv = |c| ts.advance(id, px(16.0), c).ok().map(|s| f32::from(s.width));
        let adv = if real { adv('i').zip(adv('W')) } else { None };
        (name.clone(), adv)
    });
    let mono = mono_families(measured.collect::<Vec<_>>());
    let lists = FontLists {
        all: Arc::new(all),
        mono: Arc::new(mono),
    };
    cx.set_global(lists.clone());
    lists
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    General,
    Appearance,
    Terminal,
    Security,
}

impl Section {
    const ALL: [Section; 4] = [
        Section::General,
        Section::Appearance,
        Section::Terminal,
        Section::Security,
    ];

    fn label(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Appearance => "Appearance & highlighting",
            Section::Terminal => "Terminal",
            Section::Security => "Security",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    UiFont,
    UiSize,
    TerminalFont,
    TerminalSize,
    AutoLock,
}

const SIZES: [f32; 10] = [10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 18.0, 20.0, 24.0];
const AUTO_LOCK: [u32; 8] = [1, 5, 10, 15, 30, 60, 120, 240];

fn minutes_label(m: u32) -> String {
    match m {
        1 => "1 minute".into(),
        m if m % 60 == 0 => match m / 60 {
            1 => "1 hour".into(),
            h => format!("{h} hours"),
        },
        m => format!("{m} minutes"),
    }
}

fn size_label(size: Option<f32>, skin: f32) -> String {
    match size {
        Some(s) => format!("{s} pt"),
        None => format!("Skin default ({skin} pt)"),
    }
}

/// The Settings panel.
/// The result of the last "Check now", set by the app and shown in
/// Settings > General.
#[derive(Clone, Debug, Default)]
pub struct UpdateCheck(pub CheckStatus);

impl Global for UpdateCheck {}

pub struct SettingsView {
    _check: Subscription,
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    section: Section,
    menu: Option<Menu>,
    fonts: FontLists,
    focus: FocusHandle,
    highlight: Entity<HighlightEditor>,
}

impl EventEmitter<Dismissed> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let fonts = font_lists(cx);
        SettingsView {
            _check: cx.observe_global::<UpdateCheck>(|_, cx| cx.notify()),
            data,
            modals,
            section: Section::General,
            menu: None,
            fonts,
            focus: cx.focus_handle(),
            highlight: cx.new(HighlightEditor::new),
        }
    }

    fn toggle_menu(&mut self, m: Menu, cx: &mut Context<Self>) {
        self.menu = if self.menu == Some(m) { None } else { Some(m) };
        cx.notify();
    }

    fn set(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        self.menu = None;
        AppSettings::update(cx, f);
        cx.notify();
    }

    /// The workspace whose master password is changed: the Local one.
    fn password_workspace(&self, cx: &App) -> Option<WorkspaceId> {
        let d = self.data.read(cx);
        d.workspaces().first().map(|w| w.id)
    }

    fn change_password(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.password_workspace(cx) else {
            return;
        };
        let data = self.data.clone();
        let view = cx.new(|cx| ChangePasswordDialog::new(data, ws, cx));
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn row(label: &str, note: Option<&str>, control: impl IntoElement, theme: &Theme) -> gpui::Div {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(div().child(label.to_string()))
                    .children(note.map(|n| caption(n.to_string(), theme))),
            )
            .child(div().flex_shrink_0().w(px(340.0)).child(control))
    }

    #[allow(clippy::too_many_arguments)]
    fn select<T: Clone + PartialEq + 'static>(
        &self,
        id: &'static str,
        menu: Menu,
        value: String,
        options: Vec<(String, T)>,
        current: &T,
        apply: fn(&mut Settings, T),
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::AnyElement {
        let this = cx.entity().downgrade();
        let items = options
            .into_iter()
            .map(|(label, v)| {
                let this = this.clone();
                let selected = &v == current;
                DropdownItem::new(label, selected, move |_, _, cx| {
                    let v = v.clone();
                    let _ = this.update(cx, |view, cx| view.set(cx, |s| apply(s, v)));
                })
            })
            .collect();
        let toggle = this.clone();
        let dismiss = this.clone();
        dropdown(
            id,
            value,
            self.menu == Some(menu),
            true,
            items,
            move |_, _, cx| {
                let _ = toggle.update(cx, |v, cx| v.toggle_menu(menu, cx));
            },
            move |_, cx| {
                let _ = dismiss.update(cx, |v, cx| {
                    if v.menu == Some(menu) {
                        v.menu = None;
                        cx.notify();
                    }
                });
            },
            theme,
        )
    }

    fn general(&self, s: &Settings, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .child(Self::row(
                "Check for updates at launch",
                Some("Asks GitHub for the latest release, at most once a day."),
                switch("update-check", s.update_check, true, theme).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.set(cx, |s| s.update_check = !s.update_check)
                    }),
                ),
                theme,
            ))
            .child({
                let status = cx
                    .try_global::<UpdateCheck>()
                    .map(|c| c.0.clone())
                    .unwrap_or_default();
                let checking = status == CheckStatus::Checking;
                let text = check_status_text(&status, env!("CARGO_PKG_VERSION"));
                let ok = button("check-now", "Check now", ButtonKind::Secondary, theme).h(px(30.0));
                Self::row(
                    "Check for updates now",
                    text.as_deref(),
                    // A button of its own width, not the whole column.
                    div().flex().child(if checking {
                        disabled(ok)
                    } else {
                        ok.on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(crate::CheckForUpdates), cx)
                        })
                    }),
                    theme,
                )
            })
            .child(Self::row(
                "Plain wording",
                Some("Use OpnTerm\u{2019}s standard English labels instead of the skin\u{2019}s."),
                switch("plain-wording", s.plain_wording, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.plain_wording = !s.plain_wording),
                )),
                theme,
            ))
            .child(div().pt(px(14.0)).child(caption(
                format!("OpnTerm {}", env!("CARGO_PKG_VERSION")),
                theme,
            )))
    }

    fn appearance(&self, s: &Settings, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let mut skins = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, c) in SkinChoice::ALL.into_iter().enumerate() {
            let on = s.skin == c;
            skins = skins.child(
                segment(("skin", i), c.label(), on, true, theme)
                    .flex_none()
                    .border_1()
                    .when(!on, |d| d.border_color(theme.border))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let c = c.clone();
                        this.set(cx, |s| s.skin = c)
                    })),
            );
        }
        let skin_theme = builtin(chosen_skin(s, system_is_dark(cx)));
        let tokens = &skin_theme.skin.tokens;
        let font_options = |list: &Arc<Vec<String>>, default: &str| {
            let mut v = vec![(font_choice_label(None, default), None)];
            v.extend(list.iter().map(|f| (f.clone(), Some(f.clone()))));
            v
        };
        let size_options = |default: f32| {
            let mut v = vec![(size_label(None, default), None)];
            v.extend(
                SIZES
                    .iter()
                    .map(|z| (size_label(Some(*z), default), Some(*z))),
            );
            v
        };
        div()
            .flex()
            .flex_col()
            .child(Self::row("Skin", None, skins, theme))
            .child(Self::row(
                "Interface font",
                None,
                self.select(
                    "ui-font",
                    Menu::UiFont,
                    font_choice_label(s.ui_font.as_deref(), &tokens.ui_font),
                    font_options(&self.fonts.all, &tokens.ui_font),
                    &s.ui_font,
                    |s, v| s.ui_font = v,
                    cx,
                    theme,
                ),
                theme,
            ))
            .child(Self::row(
                "Interface size",
                None,
                self.select(
                    "ui-size",
                    Menu::UiSize,
                    size_label(s.ui_size, tokens.ui_size),
                    size_options(tokens.ui_size),
                    &s.ui_size,
                    |s, v| s.ui_size = v,
                    cx,
                    theme,
                ),
                theme,
            ))
            .child(Self::row(
                "Terminal font",
                Some("Monospaced fonts installed on this computer."),
                self.select(
                    "terminal-font",
                    Menu::TerminalFont,
                    font_choice_label(s.terminal_font.as_deref(), &tokens.mono_font),
                    font_options(&self.fonts.mono, &tokens.mono_font),
                    &s.terminal_font,
                    |s, v| s.terminal_font = v,
                    cx,
                    theme,
                ),
                theme,
            ))
            .child(Self::row(
                "Terminal size",
                Some("A host\u{2019}s own font size wins over this."),
                self.select(
                    "terminal-size",
                    Menu::TerminalSize,
                    size_label(s.terminal_size, tokens.mono_size),
                    size_options(tokens.mono_size),
                    &s.terminal_size,
                    |s, v| s.terminal_size = v,
                    cx,
                    theme,
                ),
                theme,
            ))
            .child(self.highlight.clone())
    }

    fn terminal(&self, s: &Settings, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let label = if cfg!(target_os = "macos") {
            "Use Option as Meta"
        } else {
            "Use Alt as Meta"
        };
        div()
            .flex()
            .flex_col()
            .child(Self::row(
                label,
                Some("Sends Esc-prefixed keys (Emacs, readline) instead of special characters."),
                switch("option-meta", s.option_as_meta, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.option_as_meta = !s.option_as_meta),
                )),
                theme,
            ))
            .child(Self::row(
                "Copy on select",
                Some("Selecting text copies it, as in PuTTY and SecureCRT."),
                switch("copy-on-select", s.copy_on_select, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.copy_on_select = !s.copy_on_select),
                )),
                theme,
            ))
            .child(Self::row(
                "Right-click pastes",
                Some("Off: right-click opens a menu with Copy, Paste and Open files here."),
                switch("right-click-paste", s.right_click_paste, true, theme).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.set(cx, |s| s.right_click_paste = !s.right_click_paste)
                    }),
                ),
                theme,
            ))
    }

    fn security(&self, s: &Settings, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let mut opts: Vec<(String, u32)> =
            AUTO_LOCK.iter().map(|m| (minutes_label(*m), *m)).collect();
        if !AUTO_LOCK.contains(&s.auto_lock_minutes) {
            opts.push((minutes_label(s.auto_lock_minutes), s.auto_lock_minutes));
            opts.sort_by_key(|(_, m)| *m);
        }
        let can_change = self.password_workspace(cx).is_some();
        let change = button(
            "change-password",
            "Change master password\u{2026}",
            ButtonKind::Secondary,
            theme,
        );
        let unlocked = self.data.read(cx).any_unlocked();
        let lock = button(
            "lock-now",
            theme.strings.get("lock", false).to_string(),
            ButtonKind::Secondary,
            theme,
        );
        div()
            .flex()
            .flex_col()
            .child(Self::row(
                "Lock the vault after",
                Some("of no keyboard or mouse input. Open sessions keep running."),
                self.select(
                    "auto-lock",
                    Menu::AutoLock,
                    minutes_label(s.auto_lock_minutes),
                    opts,
                    &s.auto_lock_minutes,
                    |s, v| s.auto_lock_minutes = v,
                    cx,
                    theme,
                ),
                theme,
            ))
            .child(Self::row(
                "Master password",
                Some("Your recovery key keeps working after a change."),
                if can_change {
                    change.on_click(cx.listener(|this, _, _, cx| this.change_password(cx)))
                } else {
                    disabled(change)
                },
                theme,
            ))
            .child(Self::row(
                "Lock now",
                Some(if cfg!(target_os = "macos") {
                    "Shortcut: \u{2318}L"
                } else {
                    "Shortcut: Ctrl+Shift+L"
                }),
                if unlocked {
                    lock.on_click(|_, window, cx| window.dispatch_action(Box::new(LockVault), cx))
                } else {
                    disabled(lock)
                },
                theme,
            ))
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = AppSettings::get(cx);
        let mut nav = div()
            .flex()
            .flex_col()
            .w(px(190.0))
            .flex_shrink_0()
            .p(px(10.0))
            .gap(px(2.0))
            .border_r_1()
            .border_color(theme.border);
        for (i, sec) in Section::ALL.into_iter().enumerate() {
            let active = self.section == sec;
            nav = nav.child(
                div()
                    .id(("settings-nav", i))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme.accent_soft).text_color(theme.text))
                    .when(!active, |d| {
                        d.text_color(theme.text_muted)
                            .hover(|h| h.text_color(theme.text))
                    })
                    .child(sec.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.section = sec;
                        this.menu = None;
                        cx.notify();
                    })),
            );
        }
        let content = match self.section {
            Section::General => self.general(&s, cx, &theme),
            Section::Appearance => self.appearance(&s, cx, &theme),
            Section::Terminal => self.terminal(&s, cx, &theme),
            Section::Security => self.security(&s, cx, &theme),
        };
        let title: SharedString = theme.strings.get("settings", false).to_string().into();
        backdrop().child(
            modal_panel(980.0, &theme)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        if this.menu.take().is_some() {
                            cx.notify();
                        } else {
                            cx.emit(Dismissed);
                        }
                    }
                }))
                .child(
                    div()
                        .px(px(22.0))
                        .py(px(14.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(px(16.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div().flex().flex_row().h(px(560.0)).child(nav).child(
                        div()
                            .id("settings-content")
                            .flex_1()
                            .min_w_0()
                            .px(px(22.0))
                            .py(px(8.0))
                            .overflow_y_scroll()
                            .child(content),
                    ),
                )
                .child(
                    modal_footer(&theme).child(div().flex_1()).child(
                        button("settings-done", "Done", ButtonKind::Primary, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismissed))),
                    ),
                ),
        )
    }
}
