// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings (mockup `Settings.dc.html`): fonts and sizes, skin,
//! highlighting profiles, wording, auto-lock, Option as Meta, update check
//! and the master password.
//!
//! [`AppSettings`] is the GPUI global that holds the settings file; every
//! change is saved at once and applied (theme, terminals, auto-lock).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowAppearance, div, font, point,
    prelude::*, px,
};
use opnterm_core::about_app::{self, IssueKind};
use opnterm_core::host_editor::{DEFAULTS_FOR, EVERY_HOST, defaults_for_text, kind_choices};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::look::clean_accent;
use opnterm_core::settings_nav::{self, Client, SettingsPage};
use opnterm_core::words::THIS_COMPUTER;
use opnterm_skin::package::{SkinSource, install, read_package, write_package};
use opnterm_skin::{Builtin, LoadedSkin, Rgba, Skin, UnlockAnimation, builtin, load_skin_dir};
use opnterm_state::scrollbar::ScrollBarMode;
use opnterm_state::{
    AppData, CheckStatus, Settings, SettingsFile, SkinChoice, StartScreen, check_status_text,
    font_choice_label, mono_families, sort_families,
};

use crate::LockVault;
use crate::highlight_editor::HighlightEditor;
use crate::host_editor::HostEditor;
use crate::modal::ModalLayer;
use crate::text_field::{TextField, TextFieldEvent};
use crate::theme::{TermPalette, Theme, ThemeOverrides, hsla};
use crate::vault_dialogs::ChangePasswordDialog;
use crate::widgets::{
    ButtonKind, DropdownItem, button, caption, disabled, dropdown, segment, segments, switch,
};
use crate::workspace_settings::{AdminPart, PaneView};

/// Opens a link in its app (a web page in the browser). On macOS the
/// browser is not brought to the front unless Settings > General asks for
/// it, so OpnTerm is not hidden behind the browser's other windows.
pub fn open_link(url: &str, cx: &mut App) {
    if AppSettings::get(cx).raise_browser || !opnterm_sysevents::open_url_behind(url) {
        cx.open_url(url);
    }
}

thread_local! {
    /// Where each row of the page showing was painted last (window y, by
    /// label), so a search hit can scroll to its row.
    static ROW_TOPS: RefCell<HashMap<String, Pixels>> = RefCell::new(HashMap::new());
}

/// A zero-cost child for a settings row (the row must be `relative`): it
/// notes where the row is painted, for scrolling to it from a search hit.
pub(crate) fn track_row(label: &str) -> impl IntoElement {
    let label = label.to_string();
    gpui::canvas(
        move |bounds, _, _| {
            ROW_TOPS.with(|m| m.borrow_mut().insert(label.clone(), bounds.origin.y));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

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

    /// Changes and saves settings that do not affect the appearance (the
    /// Dashboard's list choices): the theme is left alone.
    pub fn update_quietly(cx: &mut App, f: impl FnOnce(&mut Settings)) {
        if !cx.has_global::<AppSettings>() {
            cx.set_global(AppSettings::new(SettingsFile::default(), None));
        }
        cx.update_global::<AppSettings, _>(|s, _| {
            let before = s.file.settings.clone();
            f(&mut s.file.settings);
            if before != s.file.settings
                && let Some(p) = &s.path
                && let Err(e) = s.file.save(p)
            {
                eprintln!("OpnTerm: could not save settings: {e}");
            }
        });
    }
}

/// Skins imported into `<data>/skins/<id>/`, loaded at start.
#[derive(Clone, Default)]
pub struct UserSkins {
    /// `None`: no data folder (nothing can be imported).
    pub dir: Option<PathBuf>,
    pub skins: Vec<(String, LoadedSkin)>,
    /// Folders that did not load, with the reason. They are left alone.
    pub problems: Vec<(String, String)>,
}

impl Global for UserSkins {}

impl UserSkins {
    /// Reads every skin folder in `dir`.
    pub fn load(dir: PathBuf) -> UserSkins {
        let mut out = UserSkins {
            dir: Some(dir.clone()),
            ..UserSkins::default()
        };
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return out;
        };
        let mut entries: Vec<_> = rd
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        entries.sort();
        for id in entries {
            match load_skin_dir(&dir.join(&id)) {
                Ok(s) => out.skins.push((id, s)),
                Err(e) => {
                    let e = e.to_string();
                    let first = e.lines().next().unwrap_or_default().to_string();
                    out.problems.push((id, first))
                }
            }
        }
        out
    }

    /// The font files of every user skin, for registering at start.
    pub fn font_files(&self) -> Vec<Vec<u8>> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (id, _) in &self.skins {
            let Ok(rd) = std::fs::read_dir(dir.join(id).join("fonts")) else {
                continue;
            };
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if (n.ends_with(".ttf") || n.ends_with(".otf"))
                    && let Ok(bytes) = std::fs::read(e.path())
                {
                    out.push(bytes);
                }
            }
        }
        out
    }

    pub fn get(cx: &App) -> UserSkins {
        cx.try_global::<UserSkins>().cloned().unwrap_or_default()
    }

    fn find(&self, id: &str) -> Option<&LoadedSkin> {
        self.skins.iter().find(|s| s.0 == id).map(|s| &s.1)
    }
}

/// Registers user skins' fonts with the text system.
pub fn load_user_fonts(cx: &mut App) {
    let fonts = UserSkins::get(cx).font_files();
    if fonts.is_empty() {
        return;
    }
    let fonts = fonts.into_iter().map(std::borrow::Cow::Owned).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("OpnTerm: could not load a skin's fonts: {e}");
    }
}

/// Whether the system appearance is dark.
pub fn system_is_dark(cx: &App) -> bool {
    matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// The built-in a choice names (an imported or unknown one: Default
/// Dark; "Match system": the default for `system_dark`).
pub fn builtin_of(c: &SkinChoice, system_dark: bool) -> Builtin {
    match c {
        SkinChoice::Classic => Builtin::Classic,
        SkinChoice::Copper => Builtin::Copper,
        SkinChoice::Cursed => Builtin::Cursed,
        SkinChoice::Theme(b) => *b,
        _ if c.is_dark(system_dark) => Builtin::DefaultDark,
        _ => Builtin::DefaultLight,
    }
}

/// The skin a choice names: a built-in or an imported one. A missing
/// imported skin falls back to Default Dark; the setting stays.
fn skin_for(c: &SkinChoice, system_dark: bool, users: &UserSkins) -> Skin {
    match c {
        SkinChoice::User(id) => users
            .find(id)
            .map(|l| l.skin.clone())
            .unwrap_or_else(|| builtin(Builtin::DefaultDark).skin),
        c => builtin(builtin_of(c, system_dark)).skin,
    }
}

/// The skin the settings choose ("Match system" worked out), with the
/// terminal theme and the accent colour applied (#112).
pub fn chosen_skin(s: &Settings, system_dark: bool, users: &UserSkins) -> Skin {
    let mut skin = skin_for(s.current_skin(system_dark), system_dark, users);
    if let Some(t) = &s.terminal_theme {
        skin = skin.with_terminal_of(&skin_for(t, system_dark, users));
    }
    if let Some(a) = s.accent.as_deref().and_then(|a| Rgba::parse(a).ok()) {
        skin = skin.with_accent(a);
    }
    skin
}

/// The terminal colours of a theme key (a host's own terminal theme);
/// `None` for a key this version doesn't know.
pub fn terminal_palette(key: &str, cx: &App) -> Option<TermPalette> {
    let users = UserSkins::get(cx);
    let c = SkinChoice::from_key(key);
    match &c {
        SkinChoice::Unknown(_) | SkinChoice::MatchSystem => None,
        SkinChoice::User(id) if users.find(id).is_none() => None,
        c => Some(TermPalette::from_skin(&skin_for(
            c,
            system_is_dark(cx),
            &users,
        ))),
    }
}

/// Installs the theme for the current settings (skin, UI font, wording).
pub fn apply_appearance(cx: &mut App) {
    let s = AppSettings::get(cx);
    let skin = chosen_skin(&s, system_is_dark(cx), &UserSkins::get(cx));
    let o = ThemeOverrides {
        ui_font: s.ui_font.clone(),
        ui_size: s.ui_size,
        plain_wording: s.plain_wording,
    };
    Theme::install_with(&skin, &o, cx);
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
enum Menu {
    UiFont,
    UiSize,
    TerminalFont,
    TerminalSize,
    AutoLock,
    StatusInterval,
    MetricsInterval,
    StatusParallel,
    MetricsParallel,
    UnlockAnimation,
    SystemLight,
    SystemDark,
    TerminalTheme,
}

/// Every skin and theme one can pick for "Match system" or the terminal:
/// the skins (not "Match system" itself), the colour themes and the
/// imported skins.
pub(crate) fn every_choice(users: &UserSkins) -> Vec<(String, SkinChoice)> {
    SkinChoice::ALL
        .into_iter()
        .filter(|c| *c != SkinChoice::MatchSystem)
        .chain(SkinChoice::themes())
        .map(|c| (c.label(), c))
        .chain(
            users
                .skins
                .iter()
                .map(|(id, l)| (l.skin.manifest.name.clone(), SkinChoice::User(id.clone()))),
        )
        .collect()
}

/// A theme chip's preview: the background, panel, accent and the terminal's
/// red, green, yellow, blue and magenta.
fn preview(b: Builtin) -> [Rgba; 8] {
    static P: std::sync::OnceLock<Vec<(Builtin, [Rgba; 8])>> = std::sync::OnceLock::new();
    let all = P.get_or_init(|| {
        opnterm_skin::builtins()
            .iter()
            .map(|b| {
                let s = builtin(*b).skin;
                let c = |k: &str| s.tokens.colors[k];
                let t = s.term_colors();
                (
                    *b,
                    [
                        c("bg"),
                        t.bg,
                        c("accent"),
                        s.ansi[1],
                        s.ansi[2],
                        s.ansi[3],
                        s.ansi[4],
                        s.ansi[5],
                    ],
                )
            })
            .collect()
    });
    all.iter()
        .find(|(x, _)| *x == b)
        .map_or([Rgba::default(); 8], |(_, p)| *p)
}

/// Settings > Dashboard choices (each within the collector's ranges).
const STATUS_INTERVALS: [u32; 6] = [10, 15, 30, 60, 120, 300];
const METRICS_INTERVALS: [u32; 5] = [30, 60, 120, 300, 600];
const STATUS_PARALLEL: [u8; 6] = [1, 4, 8, 16, 32, 64];
const METRICS_PARALLEL: [u8; 5] = [1, 2, 4, 8, 16];

/// "Match skin (Real blood)": what Match skin plays with this skin.
fn unlock_animation_label(a: UnlockAnimation, skin: Option<opnterm_skin::UnlockStyle>) -> String {
    match a {
        UnlockAnimation::MatchSkin => {
            let plays = a.resolve(skin).map_or("none for this skin", |s| s.name());
            format!("{} ({plays})", a.label())
        }
        _ => a.label().to_string(),
    }
}

/// The OpnTerm logo, drawn in its own colours (`packaging/logo`).
fn logo() -> Arc<gpui::Image> {
    static LOGO: std::sync::OnceLock<Arc<gpui::Image>> = std::sync::OnceLock::new();
    LOGO.get_or_init(|| {
        Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Svg,
            include_bytes!("../assets/logo/opnterm-icon.svg").to_vec(),
        ))
    })
    .clone()
}

/// A row's help text: 12 px, muted, with room between lines.
fn help(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    caption(text, theme).line_height(px(17.0))
}

fn seconds_label(s: u32) -> String {
    if s >= 60 && s.is_multiple_of(60) {
        match s / 60 {
            1 => "1 minute".into(),
            m => format!("{m} minutes"),
        }
    } else {
        format!("{s} seconds")
    }
}

const SIZES: [f32; 10] = [10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 18.0, 20.0, 24.0];
/// The auto-lock choices in minutes; 0 (last) is Never.
const AUTO_LOCK: [u32; 9] = [1, 5, 10, 15, 30, 60, 120, 240, 0];

fn minutes_label(m: u32) -> String {
    match m {
        0 => "Never".into(),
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

/// The result of the last "Check now", set by the app and shown in
/// Settings > General.
#[derive(Clone, Debug, Default)]
pub struct UpdateCheck(pub CheckStatus);

impl Global for UpdateCheck {}

/// The release the app offers to install, and how far installing it has
/// got; set by the app whenever either changes, shown in Settings > General
/// so updating never needs the window behind Settings.
#[derive(Clone, Debug, Default)]
pub struct UpdateOffer(pub Option<PendingUpdate>);

/// A newer release and where installing it stands.
#[derive(Clone, Debug)]
pub struct PendingUpdate {
    pub info: opnterm_state::UpdateInfo,
    pub phase: opnterm_state::UpdatePhase,
    /// Whether "Update now" can install it on this copy of OpnTerm; else
    /// only "View release" is offered.
    pub installable: bool,
}

impl Global for UpdateOffer {}

/// Undoing the last update of this app, for Settings.
#[derive(Clone, Default)]
pub struct GoingBack {
    /// What "Go back" goes back to.
    pub to: Option<opnterm_state::before_update::Kept>,
    /// What went wrong, or that this version was gone back to.
    pub note: Option<String>,
}

impl Global for GoingBack {}

/// Bumped when Settings deletes a Touch ID item, so the Dashboard's
/// locked state re-reads the keychain (it only does when the workspace
/// shown changes otherwise).
#[derive(Default)]
pub struct TouchIdChanged(pub u32);

impl Global for TouchIdChanged {}

/// The Settings page.
pub struct SettingsView {
    _check: Subscription,
    _offer: Subscription,
    _going_back: Subscription,
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    page: SettingsPage,
    menu: Option<Menu>,
    fonts: FontLists,
    focus: FocusHandle,
    highlight: Entity<HighlightEditor>,
    workspaces: Entity<crate::workspace_settings::WorkspacesPane>,
    networks: Entity<crate::networks::NetworksPane>,
    destinations: Entity<crate::destinations::DestinationsPane>,
    /// The last skin import/export/delete result.
    skin_note: Option<String>,
    /// Settings > Appearance > Accent colour's hex field (#112).
    accent_field: Entity<TextField>,
    _accent: Subscription,
    /// "Search settings" above the nav.
    search: Entity<TextField>,
    _search: Subscription,
    scroll: ScrollHandle,
    /// A search hit's row label, and how many frames it was looked for.
    pending_scroll: Option<(String, u8)>,
    /// The Host defaults editor (the workspace it edits, and its rows).
    defaults: Option<(WorkspaceId, Entity<HostEditor>)>,
    /// The workspace Host defaults shows (`None`: the first unlocked one).
    defaults_ws: Option<WorkspaceId>,
    /// The device type Host defaults shows (`None`: every host).
    defaults_kind: Option<String>,
    /// "Copy" on About's Version row was clicked.
    version_copied: bool,
    /// The workspaces that keep a Touch ID item. Read from the keychain
    /// when Settings opens, on Security and after the switch; never while
    /// rendering.
    touch_id: Vec<WorkspaceId>,
    /// The workspaces that keep a computer-login item (same rules as
    /// `touch_id`).
    login_items: Vec<WorkspaceId>,
    /// Re-reads `touch_id` when the data changes while Security shows (a
    /// password change there forgets the item).
    _touch_id_data: Subscription,
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(data: Entity<AppData>, modals: Entity<ModalLayer>, cx: &mut Context<Self>) -> Self {
        let fonts = font_lists(cx);
        let (d, m) = (data.clone(), modals.clone());
        let workspaces = cx.new(|cx| crate::workspace_settings::WorkspacesPane::new(d, m, cx));
        let (d, m) = (data.clone(), modals.clone());
        let networks = cx.new(|cx| crate::networks::NetworksPane::new(d, m, cx));
        let (d, m) = (data.clone(), modals.clone());
        let destinations = cx.new(|cx| crate::destinations::DestinationsPane::new(d, m, cx));
        let accent = AppSettings::get(cx).accent.unwrap_or_default();
        let accent_field = cx.new(|cx| TextField::new(&accent, cx).mono().placeholder("#3d7fe0"));
        // A typed colour applies as soon as it is one.
        let _accent = cx.subscribe(&accent_field, |this, f, _: &TextFieldEvent, cx| {
            let text = f.read(cx).text().to_string();
            if let Some(a) = clean_accent(&text)
                && AppSettings::get(cx).accent.as_deref() != Some(a.as_str())
            {
                this.set(cx, |s| s.accent = Some(a));
            }
        });
        let search =
            cx.new(|cx| TextField::new("", cx).placeholder(settings_nav::SEARCH_PLACEHOLDER));
        let _search = cx.subscribe(&search, |this, f, ev: &TextFieldEvent, cx| match ev {
            TextFieldEvent::Cancel => f.update(cx, |f, cx| f.set_text("", cx)),
            TextFieldEvent::Changed => {
                // Searching leaves Host defaults: it saves what was edited.
                if !f.read(cx).text().trim().is_empty() {
                    this.flush(cx);
                }
                this.menu = None;
                cx.notify();
            }
            TextFieldEvent::Submit => {}
        });
        let _touch_id_data = cx.observe(&data, |this, _, cx| {
            if this.page == SettingsPage::Security {
                this.refresh_touch_id(cx);
                cx.notify();
            }
        });
        let mut v = SettingsView {
            _check: cx.observe_global::<UpdateCheck>(|_, cx| cx.notify()),
            _offer: cx.observe_global::<UpdateOffer>(|_, cx| cx.notify()),
            _going_back: cx.observe_global::<GoingBack>(|_, cx| cx.notify()),
            data,
            modals,
            page: SettingsPage::General,
            menu: None,
            fonts,
            focus: cx.focus_handle(),
            highlight: cx.new(HighlightEditor::new),
            workspaces,
            networks,
            destinations,
            skin_note: None,
            accent_field,
            _accent,
            search,
            _search,
            scroll: ScrollHandle::new(),
            pending_scroll: None,
            defaults: None,
            defaults_ws: None,
            defaults_kind: None,
            version_copied: false,
            touch_id: Vec::new(),
            login_items: Vec::new(),
            _touch_id_data,
        };
        v.refresh_touch_id(cx);
        v
    }

    /// Reads which workspaces keep a Touch ID item and which a
    /// computer-login item (Mac only).
    fn refresh_touch_id(&mut self, cx: &App) {
        self.login_items = if opnterm_vault::login_unlock::supported() {
            self.data
                .read(cx)
                .login_unlock_workspaces(&[])
                .into_iter()
                .filter(|w| opnterm_vault::login_unlock::has(w.0))
                .collect()
        } else {
            Vec::new()
        };
        self.touch_id = if cfg!(target_os = "macos") && opnterm_vault::biometric::supported() {
            self.data
                .read(cx)
                .workspaces()
                .iter()
                .filter(|w| opnterm_vault::biometric::has(w.id.0))
                .map(|w| w.id)
                .collect()
        } else {
            Vec::new()
        };
    }

    /// Whether any workspace is a server one, and whether the signed-in
    /// user is an admin of one: what the Server \u{b7} admin pages need.
    fn access(&self, cx: &App) -> (bool, bool) {
        let (has_server, admin) = crate::workspace_settings::server_access(&self.data, cx);
        (has_server, admin.is_some())
    }

    /// Shows `page` (a deep link: the status bar's network item, the
    /// workspace switcher's "Manage..."). A page this user does not get
    /// (an admin page for a non-admin) shows General.
    pub fn show_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        self.go(page, None, cx);
    }

    /// Shows Settings > Networks (the status bar's network item).
    pub fn show_networks(&mut self, cx: &mut Context<Self>) {
        self.show_page(SettingsPage::Networks, cx);
    }

    /// Shows Settings > Workspaces (the workspace switcher's "Manage...").
    pub fn show_workspaces(&mut self, cx: &mut Context<Self>) {
        self.show_page(SettingsPage::Workspaces, cx);
    }

    /// Saves Host defaults if it is showing. False when it has a problem
    /// (shown on the page), so leaving can wait.
    pub fn flush(&mut self, cx: &mut Context<Self>) -> bool {
        match (&self.defaults, self.page) {
            (Some((_, editor)), SettingsPage::HostDefaults) => {
                editor.update(cx, |e, cx| e.save_defaults(cx))
            }
            _ => true,
        }
    }

    /// Opens `page`, scrolled to the row labelled `row`. Leaving Host
    /// defaults saves it first (and stays when it cannot).
    fn go(&mut self, page: SettingsPage, row: Option<String>, cx: &mut Context<Self>) -> bool {
        let (has_server, is_admin) = self.access(cx);
        let page = settings_nav::resolve_page(page, is_admin, has_server, Client::Desktop);
        // Host defaults are saved before anything can rebuild them (another
        // page, or a search hit on the page that is already showing).
        if !self.flush(cx) {
            return false;
        }
        // A row found by search is shown for every host.
        let other_kind = row.is_some() && self.defaults_kind.take().is_some();
        let rebuild_defaults = page != self.page || self.defaults.is_none() || other_kind;
        self.page = page;
        self.menu = None;
        self.search.update(cx, |f, cx| f.set_text("", cx));
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        ROW_TOPS.with(|m| m.borrow_mut().clear());
        self.pending_scroll = row.map(|r| (r, 0));
        if page == SettingsPage::Security {
            self.refresh_touch_id(cx);
        }
        match page {
            SettingsPage::HostDefaults if rebuild_defaults => self.open_defaults(cx),
            SettingsPage::Workspaces => self
                .workspaces
                .update(cx, |p, cx| p.set_view(PaneView::Workspaces, cx)),
            SettingsPage::UsersInvites => self.admin_view(AdminPart::Users, cx),
            SettingsPage::Features => self.admin_view(AdminPart::Features, cx),
            SettingsPage::ServerSessions => self.admin_view(AdminPart::Sessions, cx),
            SettingsPage::ServerUpdates => self.admin_view(AdminPart::Updates, cx),
            SettingsPage::About => self.workspaces.update(cx, |p, cx| p.load_first_version(cx)),
            _ => {}
        }
        cx.notify();
        true
    }

    fn admin_view(&mut self, part: AdminPart, cx: &mut Context<Self>) {
        self.workspaces
            .update(cx, |p, cx| p.set_view(PaneView::Admin(part), cx));
    }

    /// The workspace Host defaults edits: the one chosen, else the first
    /// unlocked.
    fn defaults_target(&self, cx: &App) -> Option<WorkspaceId> {
        let d = self.data.read(cx);
        self.defaults_ws.filter(|w| d.is_unlocked(*w)).or_else(|| {
            d.workspaces()
                .iter()
                .find(|w| d.is_unlocked(w.id))
                .map(|w| w.id)
        })
    }

    /// A fresh Host defaults editor of the workspace (what is saved now).
    fn open_defaults(&mut self, cx: &mut Context<Self>) {
        self.defaults = self.defaults_target(cx).map(|ws| {
            let (data, modals) = (self.data.clone(), self.modals.clone());
            let kind = self.defaults_kind.clone();
            (
                ws,
                cx.new(|cx| HostEditor::defaults(data, modals, ws, kind, cx)),
            )
        });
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

    fn import_skin(&mut self, cx: &mut Context<Self>) {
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
                        if let Some(p) = paths.into_iter().next() {
                            v.import_skin_path(&p, cx);
                        }
                    }
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(e)) => v.skin_note = Some(format!("No file picker is available: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Installs a `.opnskin` file (replacing a skin of the same name) and
    /// switches to it.
    pub fn import_skin_path(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let users = UserSkins::get(cx);
        let Some(dir) = users.dir.clone() else {
            self.skin_note = Some("OpnTerm has no data folder to keep skins in.".into());
            return;
        };
        let result = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| read_package(&b).map_err(|e| e.to_string()))
            .and_then(|p| {
                install(&p, &dir, true)
                    .map(|_| p)
                    .map_err(|e| e.to_string())
            });
        match result {
            Ok(p) => {
                cx.set_global(UserSkins::load(dir));
                load_user_fonts(cx);
                let id = p.id.clone();
                crate::look_sync::skin_imported(&self.data, &id, cx);
                self.skin_note = Some(format!(
                    "Imported \u{201c}{}\u{201d}.",
                    p.skin.skin.manifest.name
                ));
                self.set(cx, |s| s.skin = SkinChoice::User(id));
            }
            Err(e) => self.skin_note = Some(e),
        }
        cx.notify();
    }

    fn export_skin(&mut self, cx: &mut Context<Self>) {
        let s = AppSettings::get(cx);
        let users = UserSkins::get(cx);
        let dark = system_is_dark(cx);
        let (src, name) = match s.current_skin(dark) {
            SkinChoice::User(id) => match &users.dir {
                Some(d) => (SkinSource::Dir(d.join(id)), id.clone()),
                None => return,
            },
            c => {
                let b = builtin_of(c, dark);
                (SkinSource::Builtin(b), b.key().to_string())
            }
        };
        let home = opnterm_core::home_os()
            .map(PathBuf::from)
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some(&format!("{name}.opnskin")));
        cx.spawn(async move |this, cx| {
            let chosen = rx.await;
            let _ = this.update(cx, |v, cx| {
                v.skin_note = match chosen {
                    Ok(Ok(Some(path))) => Some(
                        match write_package(&src)
                            .map_err(|e| e.to_string())
                            .and_then(|b| std::fs::write(&path, b).map_err(|e| e.to_string()))
                        {
                            Ok(()) => format!("Exported to {}", path.display()),
                            Err(e) => format!("Could not export: {e}"),
                        },
                    ),
                    Ok(Ok(None)) | Err(_) => return,
                    Ok(Err(e)) => Some(format!("No save panel is available: {e}")),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// "Clear all history" (#105): every host's commands on this device.
    fn confirm_clear_history(&mut self, cx: &mut Context<Self>) {
        let view = cx.new(|cx| {
            crate::dialogs::ConfirmDialog::new(
                "Clear all command history?",
                "Every host\u{2019}s commands kept on this device are deleted, in locked workspaces too.",
                "Clear",
                |cx| {
                    crate::cmd_history::clear_all(cx);
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn confirm_delete_skin(&mut self, id: String, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let label = id.clone();
        let view = cx.new(|cx| {
            crate::dialogs::ConfirmDialog::new(
                format!("Delete the skin \u{201c}{label}\u{201d}?"),
                format!(
                    "Its files are removed from {THIS_COMPUTER}. Export it first to keep a copy."
                ),
                "Delete",
                move |cx| {
                    this.update(cx, |v, cx| v.delete_skin(id.clone(), cx))
                        .map_err(|_| "Settings closed.".to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    fn delete_skin(&mut self, id: String, cx: &mut Context<Self>) {
        let users = UserSkins::get(cx);
        let Some(dir) = users.dir.clone() else { return };
        match std::fs::remove_dir_all(dir.join(&id)) {
            Ok(()) => {
                cx.set_global(UserSkins::load(dir));
                crate::look_sync::skin_deleted(&self.data, &id, cx);
                self.skin_note = Some(format!("Deleted \u{201c}{id}\u{201d}."));
                if AppSettings::get(cx).skin == SkinChoice::User(id) {
                    self.set(cx, |s| s.skin = SkinChoice::DefaultDark);
                }
            }
            Err(e) => self.skin_note = Some(format!("Could not delete: {e}")),
        }
        cx.notify();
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
        Self::row_w(label, note, control, 440.0, theme)
    }

    /// [`Self::row`] with a wider control column, for segmented controls
    /// whose labels do not fit in 440 px.
    fn row_w(
        label: &str,
        note: Option<&str>,
        control: impl IntoElement,
        width: f32,
        theme: &Theme,
    ) -> gpui::Div {
        div()
            .relative()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(16.0))
            .py(px(12.0))
            .border_b_1()
            .border_color(theme.border.opacity(0.55))
            .child(track_row(label))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(250.0))
                    .flex_shrink_0()
                    .gap(px(6.0))
                    .pt(px(4.0))
                    .child(div().child(label.to_string()))
                    .children(note.map(|n| help(n.to_string(), theme))),
            )
            .child(div().flex_1().min_w_0().max_w(px(width)).child(control))
    }

    /// [`Self::row`] of a setting that stays on this device on a page of
    /// synced settings: "This device only" under the label.
    fn row_device(
        label: &str,
        note: Option<&str>,
        control: impl IntoElement,
        theme: &Theme,
    ) -> gpui::Div {
        let text = match note {
            Some(n) => format!("{}. {n}", settings_nav::DEVICE_ONLY_NOTE),
            None => settings_nav::DEVICE_ONLY_NOTE.to_string(),
        };
        Self::row(label, Some(&text), control, theme)
    }

    /// A small uppercase label over a group of rows.
    fn section(text: &str, theme: &Theme) -> gpui::Div {
        div()
            .mt(px(22.0))
            .text_size(px(11.0))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(theme.text_muted)
            .child(text.to_uppercase())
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

    /// Settings > Dashboard: how often hosts are checked, and how many at
    /// once. Applied at once (the app follows the settings).
    fn dashboard(&self, s: &Settings, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let l = s.dashboard.limits;
        let status_interval = self.select(
            "dash-status-interval",
            Menu::StatusInterval,
            seconds_label(l.status_interval_s),
            STATUS_INTERVALS
                .into_iter()
                .map(|v| (seconds_label(v), v))
                .collect(),
            &l.status_interval_s,
            |s, v| s.dashboard.limits.status_interval_s = v,
            cx,
            theme,
        );
        let metrics_interval = self.select(
            "dash-metrics-interval",
            Menu::MetricsInterval,
            seconds_label(l.metrics_interval_s),
            METRICS_INTERVALS
                .into_iter()
                .map(|v| (seconds_label(v), v))
                .collect(),
            &l.metrics_interval_s,
            |s, v| s.dashboard.limits.metrics_interval_s = v,
            cx,
            theme,
        );
        let status_parallel = self.select(
            "dash-status-parallel",
            Menu::StatusParallel,
            l.status_parallel.to_string(),
            STATUS_PARALLEL
                .into_iter()
                .map(|v| (v.to_string(), v))
                .collect(),
            &l.status_parallel,
            |s, v| s.dashboard.limits.status_parallel = v,
            cx,
            theme,
        );
        let metrics_parallel = self.select(
            "dash-metrics-parallel",
            Menu::MetricsParallel,
            l.metrics_parallel.to_string(),
            METRICS_PARALLEL
                .into_iter()
                .map(|v| (v.to_string(), v))
                .collect(),
            &l.metrics_parallel,
            |s, v| s.dashboard.limits.metrics_parallel = v,
            cx,
            theme,
        );
        div()
            .flex()
            .flex_col()
            .child(Self::section("Checks", theme))
            .child(Self::row(
                "Check up/down every",
                Some("A plain connection to the host\u{2019}s port, no sign-in."),
                status_interval,
                theme,
            ))
            .child(Self::row(
                "Collect metrics every",
                Some("CPU, memory, disk and Docker of SSH hosts with \u{201c}Collect metrics\u{201d} on, signed in with the saved credential."),
                metrics_interval,
                theme,
            ))
            .child(Self::row(
                "Up/down checks at once",
                None,
                status_parallel,
                theme,
            ))
            .child(Self::row(
                "Metrics checks at once",
                Some("Each one is an SSH sign-in."),
                metrics_parallel,
                theme,
            ))
            .child(Self::section("Status bar", theme))
            .child(div().pt(px(14.0)).child(caption(
                "Status and metrics stay on this device: nothing is sent to a server or synced. Checks never ask for a password and never trust a new host key; checking stops while the vault is locked.",
                theme,
            )))
    }

    fn general(&self, s: &Settings, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let mut start = segments(theme);
        for (i, choice) in StartScreen::ALL.into_iter().enumerate() {
            start = start.child(
                segment(
                    ("start-screen", i),
                    choice.label(),
                    s.start_screen == choice,
                    true,
                    theme,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.set(cx, |s| s.start_screen = choice)),
                ),
            );
        }
        let status = cx
            .try_global::<UpdateCheck>()
            .map(|c| c.0.clone())
            .unwrap_or_default();
        let checking = status == CheckStatus::Checking;
        let status_text = check_status_text(&status, env!("CARGO_PKG_VERSION"));
        let check = button("check-now", "Check now", ButtonKind::Secondary, theme).h(px(30.0));
        let check = if checking {
            disabled(check)
        } else {
            check.on_click(|_, window, cx| {
                window.dispatch_action(Box::new(crate::CheckForUpdates), cx)
            })
        };
        div()
            .flex()
            .flex_col()
            .child(Self::section("Startup", theme))
            .child(Self::row(
                "On start, open",
                Some("What the window shows when OpnTerm starts. The local shell stays one click away (New Tab)."),
                start,
                theme,
            ))
            .child(Self::section("Notifications", theme))
            .child(Self::row(
                "Show notifications from the server",
                Some(
                    "Sign-ins, host alerts and other notices of your server accounts, shown by \
                     the system while OpnTerm runs. Choose what your phone gets in Workspaces.",
                ),
                switch("server-notices", s.server_notices, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.server_notices = !s.server_notices),
                )),
                theme,
            ))
            .child(Self::section("Updates", theme))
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
            .child(Self::row(
                "Install updates automatically",
                Some(if cfg!(target_os = "macos") {
                    "Downloads a new release in the background and installs it when OpnTerm quits."
                } else {
                    "Downloads and verifies a new release in the background; installing it asks for the administrator password."
                }),
                switch("auto-update", s.auto_update, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.auto_update = !s.auto_update),
                )),
                theme,
            ))
            .child(Self::row(
                "Check now",
                status_text.as_deref(),
                // A button of its own width, not the whole column.
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(format!("Version {}", env!("CARGO_PKG_VERSION")))
                    .child(check),
                theme,
            ))
            .children(self.update_row(cx, theme))
            .children(Self::go_back_row(cx, theme))
            .child(Self::section("Wording", theme))
            .child(Self::row(
                "Plain wording",
                Some("Use OpnTerm\u{2019}s standard English labels instead of the skin\u{2019}s."),
                switch("plain-wording", s.plain_wording, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.plain_wording = !s.plain_wording),
                )),
                theme,
            ))
            .when(cfg!(target_os = "macos"), |d| {
                d.child(Self::section("Links", theme)).child(Self::row(
                    "Bring the browser to the front when opening links",
                    Some("Off: a page opens in the browser where it already is, and OpnTerm stays in front. Turn it on when the browser sits behind OpnTerm on the same screen."),
                    switch("raise-browser", s.raise_browser, true, theme).on_click(cx.listener(
                        |this, _, _, cx| this.set(cx, |s| s.raise_browser = !s.raise_browser),
                    )),
                    theme,
                ))
            })
            .child(Self::section("Backup", theme))
            .child(Self::row(
                "Back up and restore",
                Some("One encrypted file with your Local workspaces, settings, highlighting profiles and skins, to set OpnTerm up again on a new computer."),
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        button("backup-now", "Back up\u{2026}", ButtonKind::Secondary, theme)
                            .h(px(30.0))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(crate::BackUpOpnTerm), cx)
                            }),
                    )
                    .child(
                        button("restore-now", "Restore\u{2026}", ButtonKind::Secondary, theme)
                            .h(px(30.0))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(crate::RestoreFromBackup), cx)
                            }),
                    ),
                theme,
            ))
    }

    /// "OpnTerm 0.3.0 is available" with Update now (where this copy can
    /// be updated from inside OpnTerm) and View release, then the download
    /// and install progress.
    fn update_row(&self, cx: &mut Context<Self>, theme: &Theme) -> Option<gpui::Div> {
        use opnterm_state::UpdatePhase;
        let PendingUpdate {
            info,
            phase,
            installable,
        } = cx.try_global::<UpdateOffer>()?.0.clone()?;
        let busy = matches!(
            phase,
            UpdatePhase::Downloading(_) | UpdatePhase::Installing | UpdatePhase::Restarting
        );
        let text = opnterm_state::banner_text(&info.version, &phase);
        let url = info.url.clone();
        let primary = match phase {
            _ if busy || !installable => None,
            UpdatePhase::Ready { on_quit: true } => Some("Restart now"),
            UpdatePhase::Ready { on_quit: false } => Some("Install now"),
            UpdatePhase::Failed(_) => Some("Try again"),
            _ => Some("Update now"),
        };
        let mut control = div().flex().gap(px(8.0));
        if let Some(label) = primary {
            control = control.child(
                button("settings-update-now", label, ButtonKind::Primary, theme)
                    .h(px(30.0))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(crate::InstallUpdate), cx)
                    }),
            );
        }
        if !busy {
            control = control.child(
                button(
                    "settings-view-release",
                    "View release",
                    ButtonKind::Secondary,
                    theme,
                )
                .h(px(30.0))
                .on_click(move |_, _, cx| open_link(&url, cx)),
            );
        }
        Some(Self::row("Update", Some(&text), control, theme))
    }

    /// "Go back to 0.7.1": undoes the last update, with its data.
    fn go_back_row(cx: &App, theme: &Theme) -> Option<gpui::Div> {
        let g = cx.try_global::<GoingBack>()?.clone();
        let note = g.note.unwrap_or_default();
        let busy = cx.try_global::<UpdateOffer>().is_some_and(|o| {
            use opnterm_state::UpdatePhase as P;
            matches!(
                o.0.as_ref().map(|u| &u.phase),
                Some(P::Downloading(_) | P::Installing | P::Restarting)
            )
        });
        let Some(k) = g.to else {
            return (!note.is_empty())
                .then(|| Self::row("Undo an update", Some(&note), div(), theme));
        };
        let text = format!(
            "{note}{}If the update broke something: puts OpnTerm and its data on this computer \
             back to how they were on {}.",
            if note.is_empty() { "" } else { " " },
            opnterm_state::day_and_clock(k.at)
        );
        let label = format!("Go back to {}\u{2026}", k.version);
        let b = button("go-back", label, ButtonKind::Secondary, theme).h(px(30.0));
        let b = if busy {
            disabled(b)
        } else {
            b.on_click(|_, window, cx| {
                window.dispatch_action(Box::new(crate::UndoUpdate), cx);
            })
        };
        // A button of its own width, not the whole column.
        let b = div().flex().child(b);
        Some(Self::row("Undo the last update", Some(&text), b, theme))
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
        let users = UserSkins::get(cx);
        for (i, (id, l)) in users.skins.iter().enumerate() {
            let choice = SkinChoice::User(id.clone());
            let on = s.skin == choice;
            skins = skins.child(
                segment(
                    ("user-skin", i),
                    l.skin.manifest.name.clone(),
                    on,
                    true,
                    theme,
                )
                .flex_none()
                .border_1()
                .when(!on, |d| d.border_color(theme.border))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let c = choice.clone();
                    this.set(cx, |s| s.skin = c)
                })),
            );
        }
        let themes = self.theme_chips(s, cx, theme);
        let accent = self.accent_row(s, cx, theme);
        let mut skin_files = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(6.0))
            .child(
                button(
                    "skin-import",
                    "Import skin\u{2026}",
                    ButtonKind::Secondary,
                    theme,
                )
                .h(px(30.0))
                .on_click(cx.listener(|this, _, _, cx| this.import_skin(cx))),
            )
            .child(
                button(
                    "skin-export",
                    "Export skin\u{2026}",
                    ButtonKind::Secondary,
                    theme,
                )
                .h(px(30.0))
                .on_click(cx.listener(|this, _, _, cx| this.export_skin(cx))),
            );
        if let SkinChoice::User(id) = &s.skin {
            let id = id.clone();
            skin_files = skin_files.child(
                button("skin-delete", "Delete skin", ButtonKind::Secondary, theme)
                    .h(px(30.0))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.confirm_delete_skin(id.clone(), cx)),
                    ),
            );
        }
        let mut skin_notes: Vec<String> = users
            .problems
            .iter()
            .map(|(id, e)| format!("Skin \u{201c}{id}\u{201d} did not load: {e}"))
            .collect();
        skin_notes.extend(self.skin_note.clone());
        let skin_theme = chosen_skin(s, system_is_dark(cx), &users);
        let tokens = &skin_theme.tokens;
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
            .child(Self::section("Look", theme))
            .child(Self::row(
                "Skin",
                Some("Skins have their own layout and status bar."),
                skins,
                theme,
            ))
            .child(Self::row(
                "Colour theme",
                Some("Well-known palettes on the default layout: the interface and the terminal\u{2019}s colours."),
                themes,
                theme,
            ))
            .children((s.skin == SkinChoice::MatchSystem).then(|| {
                let users = UserSkins::get(cx);
                div()
                    .flex()
                    .flex_col()
                    .child(Self::row(
                        "In light mode",
                        None,
                        self.select(
                            "system-light",
                            Menu::SystemLight,
                            s.system_light.label(),
                            every_choice(&users),
                            &s.system_light,
                            |s, v| s.system_light = v,
                            cx,
                            theme,
                        ),
                        theme,
                    ))
                    .child(Self::row(
                        "In dark mode",
                        None,
                        self.select(
                            "system-dark",
                            Menu::SystemDark,
                            s.system_dark.label(),
                            every_choice(&users),
                            &s.system_dark,
                            |s, v| s.system_dark = v,
                            cx,
                            theme,
                        ),
                        theme,
                    ))
            }))
            .child(Self::row(
                "Accent colour",
                Some("Buttons, selection, switches, active tabs and the status bar\u{2019}s highlights, on top of any skin or theme."),
                accent,
                theme,
            ))
            .child(Self::row(
                "Keep this look on this computer",
                Some("Off: the skin or theme, the accent colour and the terminal theme follow your account, so every device signed in to it looks the same. On: changes here stay on this computer."),
                switch("own-look", s.own_look, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.own_look = !s.own_look),
                )),
                theme,
            ))
            .child(Self::row(
                "Skin files",
                Some(".opnskin files hold a skin\u{2019}s colours, wording and fonts."),
                skin_files,
                theme,
            ))
            .children(
                skin_notes
                    .into_iter()
                    .map(|n| caption(n, theme).pb(px(6.0))),
            )
            .child(Self::section("Fonts", theme))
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
            .child(Self::section("Terminal colours", theme))
            .child({
                let users = UserSkins::get(cx);
                let mut options = vec![("Same as the interface".to_string(), None)];
                options.extend(every_choice(&users).into_iter().map(|(l, c)| (l, Some(c))));
                let label = s
                    .terminal_theme
                    .as_ref()
                    .map_or("Same as the interface".to_string(), SkinChoice::label);
                Self::row(
                    "Terminal theme",
                    Some("The terminal\u{2019}s colours, apart from the interface\u{2019}s. A host can have its own (host settings > About)."),
                    self.select(
                        "terminal-theme",
                        Menu::TerminalTheme,
                        label,
                        options,
                        &s.terminal_theme,
                        |s, v| s.terminal_theme = v,
                        cx,
                        theme,
                    ),
                    theme,
                )
            })
            .child(Self::section("Animation", theme))
            .child(Self::row(
                "Unlock animation",
                Some(
                    "Match skin plays the skin's own unlock animation when the vault \
                     unlocks (Cursed has one; other skins go straight to the Dashboard). \
                     Any click or key skips it, and it is skipped when the system asks \
                     for reduced motion.",
                ),
                self.select(
                    "unlock-animation",
                    Menu::UnlockAnimation,
                    unlock_animation_label(s.unlock_animation, skin_theme.variants.unlock),
                    UnlockAnimation::ALL
                        .into_iter()
                        .map(|a| {
                            (
                                unlock_animation_label(a, skin_theme.variants.unlock),
                                a,
                            )
                        })
                        .collect(),
                    &s.unlock_animation,
                    |s, v| s.unlock_animation = v,
                    cx,
                    theme,
                ),
                theme,
            ))
            .child(Self::section("Highlighting", theme))
            .child(
                div()
                    .relative()
                    .child(track_row("Highlighting"))
                    .child(self.highlight.clone()),
            )
    }

    /// About: the logo and version, the three cards (Star, Report a
    /// problem, Suggest a feature), Details with Version and its Copy,
    /// Server and Links, the colour themes' credits (#112) and the footnote.
    fn about(&self, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let version = opnterm_core::VERSION;
        let platform = about_app::platform_label();
        let version_line = format!("{version} ({platform})");
        let card = |id: &'static str,
                    icon: &'static [u8],
                    title: &'static str,
                    text: &'static str,
                    button_label: &'static str,
                    kind: ButtonKind,
                    url: String| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(8.0))
                .p(px(16.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(15.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(crate::icons::icon(icon, 18.0, theme.accent))
                        .child(title),
                )
                .child(div().flex_1().child(help(text, theme)))
                .child(
                    div().flex().child(
                        button(id, button_label, kind, theme)
                            .h(px(30.0))
                            .on_click(move |_, _, cx| open_link(&url, cx)),
                    ),
                )
        };
        let cards = div()
            .flex()
            .flex_row()
            .gap(px(14.0))
            .child(card(
                "about-star",
                include_bytes!("../assets/icons/about/star.svg"),
                about_app::STAR_TITLE,
                about_app::STAR_TEXT,
                about_app::STAR_BUTTON,
                ButtonKind::Primary,
                about_app::star_url(),
            ))
            .child(card(
                "about-report",
                include_bytes!("../assets/icons/about/bug.svg"),
                about_app::REPORT_TITLE,
                about_app::REPORT_TEXT,
                about_app::REPORT_BUTTON,
                ButtonKind::Secondary,
                about_app::issue_url(IssueKind::Bug, version, &platform, about_app::APP_DESKTOP),
            ))
            .child(card(
                "about-feature",
                include_bytes!("../assets/icons/about/idea.svg"),
                about_app::FEATURE_TITLE,
                about_app::FEATURE_TEXT,
                about_app::FEATURE_BUTTON,
                ButtonKind::Secondary,
                about_app::issue_url(
                    IssueKind::Feature,
                    version,
                    &platform,
                    about_app::APP_DESKTOP,
                ),
            ));
        let detail = |label: &'static str, body: gpui::AnyElement| {
            div()
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .py(px(10.0))
                .border_b_1()
                .border_color(theme.border.opacity(0.55))
                .child(track_row(label))
                .child(
                    div()
                        .w(px(200.0))
                        .flex_shrink_0()
                        .text_color(theme.text_muted)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(body))
        };
        let copy_text = version_line.clone();
        let copied = self.version_copied;
        let version_row = detail(
            "Version",
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .font_family(theme.mono_font.clone())
                        .child(version_line),
                )
                .child(
                    button(
                        "about-copy",
                        if copied { "Copied" } else { "Copy" },
                        ButtonKind::Secondary,
                        theme,
                    )
                    .h(px(24.0))
                    .text_size(px(11.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        this.version_copied = true;
                        cx.notify();
                    })),
                )
                .into_any_element(),
        );
        let server_row = self.workspaces.read(cx).server_line(cx).map(|line| {
            detail(
                "Server",
                div()
                    .font_family(theme.mono_font.clone())
                    .child(line)
                    .into_any_element(),
            )
        });
        let mut links = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        for (i, (label, url)) in about_app::source_links().into_iter().enumerate() {
            if i > 0 {
                links = links.child(div().text_color(theme.text_muted).child("\u{b7}"));
            }
            links = links.child(
                div()
                    .id(("about-link", i))
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .hover(|h| h.text_color(theme.text))
                    .child(label)
                    .on_click(move |_, _, cx| open_link(&url, cx)),
            );
        }
        let credits = opnterm_skin::theme_credits().into_iter().fold(
            div().flex().flex_col().gap(px(4.0)),
            |d, (name, who, licence)| d.child(caption(format!("{name}: {who} ({licence})"), theme)),
        );
        let status = cx.try_global::<UpdateCheck>().map(|c| c.0.clone());
        let up_to_date = matches!(status, Some(CheckStatus::UpToDate));
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(16.0))
                    .mt(px(4.0))
                    .mb(px(20.0))
                    .child(
                        gpui::img(logo())
                            .size(px(64.0))
                            .flex_shrink_0()
                            .into_any_element(),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(22.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("OpnTerm"),
                            )
                            .child(help(
                                format!(
                                    "Version {version}{} \u{b7} GPL-3.0",
                                    if up_to_date { " \u{b7} up to date" } else { "" }
                                ),
                                theme,
                            )),
                    ),
            )
            .child(cards)
            .child(Self::section("Details", theme).mt(px(26.0)).mb(px(4.0)))
            .child(version_row)
            .children(server_row)
            .child(detail("Links", links.into_any_element()))
            .child(Self::section("Colour themes", theme))
            .child(Self::row(
                "Colour themes",
                Some("Their published palettes, used under their licences."),
                credits,
                theme,
            ))
            .child(help(about_app::FOOTNOTE, theme).mt(px(14.0)))
    }

    /// The colour themes as chips, each with a small preview.
    fn theme_chips(&self, s: &Settings, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let mut chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, c) in SkinChoice::themes().into_iter().enumerate() {
            let SkinChoice::Theme(b) = c else { continue };
            let on = s.skin == c;
            let p = preview(b);
            let swatch = |c: Rgba, w: f32| div().w(px(w)).h(px(10.0)).bg(hsla(c));
            let strip = div()
                .flex()
                .flex_row()
                .rounded(px(3.0))
                .overflow_hidden()
                .border_1()
                .border_color(theme.border)
                .child(swatch(p[0], 14.0))
                .child(swatch(p[1], 14.0))
                .child(swatch(p[2], 10.0))
                .children(p[3..].iter().map(|c| swatch(*c, 6.0)));
            chips = chips.child(
                div()
                    .id(("theme", i))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(if on { theme.accent } else { theme.border })
                    .when(on, |d| d.bg(theme.accent_soft))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(theme.text)
                    .child(c.label())
                    .child(strip)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let c = c.clone();
                        this.set(cx, |s| s.skin = c)
                    })),
            );
        }
        chips
    }

    /// Accent swatches, "Theme default" and a hex field.
    fn accent_row(&self, s: &Settings, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let mut row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        row = row.child(
            segment(
                "accent-default",
                "Theme default",
                s.accent.is_none(),
                true,
                theme,
            )
            .flex_none()
            .border_1()
            .when(s.accent.is_some(), |d| d.border_color(theme.border))
            .on_click(cx.listener(|this, _, _, cx| {
                this.accent_field.update(cx, |f, cx| f.set_text("", cx));
                this.set(cx, |s| s.accent = None)
            })),
        );
        for (i, (name, c)) in opnterm_skin::accent_swatches().into_iter().enumerate() {
            let hex = c.hex();
            let on = s.accent.as_deref() == Some(hex.as_str());
            row = row.child(
                div()
                    .id(("accent", i))
                    .size(px(20.0))
                    .rounded_full()
                    .bg(hsla(c))
                    .border_2()
                    .border_color(if on {
                        theme.text
                    } else {
                        gpui::transparent_black()
                    })
                    .cursor_pointer()
                    .tooltip(crate::widgets::tooltip(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let hex = hex.clone();
                        this.accent_field.update(cx, |f, cx| f.set_text(&hex, cx));
                        this.set(cx, |s| s.accent = Some(hex))
                    })),
            );
        }
        row.child(div().w(px(96.0)).child(self.accent_field.clone()))
    }

    fn terminal(&self, s: &Settings, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        let label = if cfg!(target_os = "macos") {
            "Use Option as Meta"
        } else {
            "Use Alt as Meta"
        };
        let mut scroll_bar = segments(theme);
        for (i, mode) in ScrollBarMode::ALL.into_iter().enumerate() {
            scroll_bar = scroll_bar.child(
                segment(
                    ("scroll-bar", i),
                    mode.label(),
                    s.scroll_bar == mode,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set(cx, |s| s.scroll_bar = mode))),
            );
        }
        let mut serial_plugged = segments(theme);
        for (i, choice) in opnterm_core::serial::PluggedSetting::ALL
            .into_iter()
            .enumerate()
        {
            serial_plugged = serial_plugged.child(
                segment(
                    ("serial-plugged", i),
                    choice.label(),
                    s.serial_plugged == choice,
                    true,
                    theme,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.set(cx, |s| s.serial_plugged = choice)),
                ),
            );
        }
        let mut close_server = segments(theme);
        for (i, choice) in opnterm_state::CloseServerTab::ALL.into_iter().enumerate() {
            close_server =
                close_server.child(
                    segment(
                        ("close-server-tab", i),
                        choice.label(),
                        s.close_server_tab == choice,
                        true,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set(cx, |s| s.close_server_tab = choice)
                    })),
                );
        }
        div()
            .flex()
            .flex_col()
            .child(Self::section("Keyboard", theme))
            .child(Self::row(
                label,
                Some("Sends Esc-prefixed keys (Emacs, readline) instead of special characters."),
                switch("option-meta", s.option_as_meta, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.option_as_meta = !s.option_as_meta),
                )),
                theme,
            ))
            .child(Self::section("Selection and mouse", theme))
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
            .child(Self::section("History", theme))
            .child(Self::row(
                "Keep command history",
                Some("The commands you run in a saved host\u{2019}s terminal, for its History tab beside Snippets. Kept in the vault on this device, never synced. Nothing typed at a password prompt is kept. Turning it off deletes it."),
                switch("keep-history", s.keep_history, true, theme).on_click(cx.listener(
                    |this, _, _, cx| {
                        let on = !AppSettings::get(cx).keep_history;
                        if !on {
                            crate::cmd_history::clear_all(cx);
                        }
                        this.set(cx, |s| s.keep_history = on);
                    },
                )),
                theme,
            ))
            .child(Self::row(
                "Clear all history",
                Some("Deletes every host\u{2019}s command history on this device."),
                button("clear-history", "Clear\u{2026}", ButtonKind::Secondary, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_clear_history(cx))),
                theme,
            ))
            .child(Self::section("Paste", theme))
            .child(Self::row(
                "Warn before pasting several lines",
                Some("Asks first, because each line may run as a command. Off: they paste straight away."),
                switch("warn-multiline-paste", s.warn_multiline_paste, true, theme).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.set(cx, |s| s.warn_multiline_paste = !s.warn_multiline_paste)
                    }),
                ),
                theme,
            ))
            .child(Self::row(
                "Paste images",
                Some("Pasting or dropping an image on an SSH terminal copies it to the host (~/.cache/opnterm/paste) and types its path, for tools such as Claude Code. Week-old images there are deleted."),
                switch("paste-images", s.paste_images, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.paste_images = !s.paste_images),
                )),
                theme,
            ))
            .child(Self::section("Display", theme))
            .child(Self::row(
                "Scroll bar",
                Some("When scrolling: shows while you scroll or point at the right edge. Hidden in full-screen programs such as vim and less."),
                scroll_bar,
                theme,
            ))
            .child(Self::row(
                "Host stats in the status bar",
                Some("SSH tabs show the host's CPU, memory and root disk (/) next to the traffic, read every 3 seconds while the tab is in front. Hosts without a Unix shell show none."),
                switch("host-stats", s.host_stats, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.host_stats = !s.host_stats),
                )),
                theme,
            ))
            .child(Self::section("Serial consoles", theme))
            .child(Self::row_w(
                "When a serial adapter is plugged in",
                Some("A USB console cable for a switch or router. With Ask, a host set to open by itself and an adapter set to always open still do."),
                serial_plugged,
                300.0,
                theme,
            ))
            .children((!s.serial_always.is_empty()).then(|| {
                Self::row(
                    "Adapters that always open",
                    Some("Chosen with \u{201c}Always open this adapter automatically\u{201d}."),
                    button("serial-forget", "Forget them", ButtonKind::Secondary, theme).on_click(
                        cx.listener(|this, _, _, cx| this.set(cx, |s| s.serial_always.clear())),
                    ),
                    theme,
                )
            }))
            .child(Self::section("Server tabs", theme))
            .child(Self::row_w(
                opnterm_sync::server_tabs::CLOSE_SETTING_TITLE,
                Some("For hosts of a server workspace: end the session, keep it running so you can come back to it later, or ask each time. Quitting does the same. A session in tmux always keeps running. Right-click a tab to choose for that tab only."),
                close_server,
                400.0,
                theme,
            ))
            .child(Self::section("Logs", theme))
            .child(Self::row(
                "Timestamp log lines",
                Some("Session logs start each line with the date and time."),
                switch("log-timestamps", s.log_timestamps, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.log_timestamps = !s.log_timestamps),
                )),
                theme,
            ))
            .child(Self::row(
                "Session logs",
                Some(
                    "Logs are written to ~/OpnTerm Logs; when you stop logging you choose where to save it. Right-click a terminal to start or stop logging.",
                ),
                div().flex().child(
                    button("show-logs", "Show logs folder", ButtonKind::Secondary, theme)
                        .h(px(30.0))
                        .on_click(|_, _, cx| {
                            let dir = opnterm_state::log_dir();
                            let _ = std::fs::create_dir_all(&dir);
                            cx.open_with_system(&dir);
                        }),
                ),
                theme,
            ))
    }

    /// Settings > Security > Touch ID (Mac): one switch for each workspace
    /// that unlocks with a fingerprint. Turning it off deletes the keychain
    /// item; turning it on is offered in the unlock dialog, which has the
    /// password.
    fn touch_id_rows(&self, cx: &mut Context<Self>, theme: &Theme) -> Vec<gpui::AnyElement> {
        if !cfg!(target_os = "macos") || !opnterm_vault::biometric::supported() {
            return Vec::new();
        }
        let enrolled: Vec<(WorkspaceId, String)> = self
            .data
            .read(cx)
            .workspaces()
            .iter()
            .filter(|w| self.touch_id.contains(&w.id))
            .map(|w| (w.id, w.name.clone()))
            .collect();
        if enrolled.is_empty() {
            return vec![
                Self::row_device(
                    "Unlock with Touch ID",
                    Some(
                        "Tick \u{201c}Use Touch ID next time\u{201d} when you unlock with your \
                         master password. The password always works too.",
                    ),
                    switch("touch-id-off", false, false, theme),
                    theme,
                )
                .into_any_element(),
            ];
        }
        let several = self.data.read(cx).workspaces().len() > 1;
        enrolled
            .into_iter()
            .enumerate()
            .map(|(i, (id, name))| {
                let label = if several {
                    format!("Unlock {name} with Touch ID")
                } else {
                    "Unlock with Touch ID".to_string()
                };
                Self::row_device(
                    &label,
                    Some(
                        "Turn off to delete it from the keychain. Changing your Touch ID \
                         fingerprints turns it off too; the password always works.",
                    ),
                    switch(("touch-id", i), true, true, theme).on_click(cx.listener(
                        move |this, _, _, cx| {
                            opnterm_vault::biometric::forget(id.0);
                            this.refresh_touch_id(cx);
                            if cx.has_global::<TouchIdChanged>() {
                                cx.update_global::<TouchIdChanged, _>(|g, _| g.0 += 1);
                            } else {
                                cx.set_global(TouchIdChanged(1));
                            }
                            cx.notify();
                        },
                    )),
                    theme,
                )
                .into_any_element()
            })
            .collect()
    }

    /// Settings > Security > "Unlock with my computer login" (Mac only;
    /// not shown elsewhere). Turning it on asks for the master password
    /// once; turning it off deletes the keychain items. While it is on,
    /// each workspace (one row per server account) has its own switch:
    /// off leaves it out, on asks for its password.
    fn login_unlock_rows(
        &self,
        s: &Settings,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> Vec<gpui::AnyElement> {
        if !opnterm_vault::login_unlock::supported() {
            return Vec::new();
        }
        let on = s.login_unlock;
        let mut rows = vec![
            Self::row_device(
                "Unlock with my computer login",
                Some(crate::LOGIN_UNLOCK_HELP),
                switch("login-unlock", on, true, theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if on {
                            crate::login_unlock::forget_all(&this.data, cx);
                            this.set(cx, |s| {
                                s.login_unlock = false;
                                s.login_unlock_skip.clear();
                            });
                            this.refresh_touch_id(cx);
                        } else {
                            let data = this.data.clone();
                            let view = cx.new(|cx| crate::LoginUnlockDialog::new(data, cx));
                            this.show_login_unlock(view, cx);
                        }
                    },
                )),
                theme,
            )
            .into_any_element(),
        ];
        let keys = self.data.read(cx).login_unlock_workspaces(&[]);
        if !on || keys.len() < 2 {
            return rows;
        }
        for (i, key) in keys.into_iter().enumerate() {
            let left_out = s.login_unlock_skip.contains(&key);
            let kept = !left_out && self.login_items.contains(&key);
            let note = if kept {
                "Opens with your computer login."
            } else if left_out {
                "Left out: always asks for its master password."
            } else {
                "Has another master password. Turn on to enter it."
            };
            let label = self.data.read(cx).login_unlock_label(key);
            rows.push(
                Self::row(
                    &label,
                    Some(note),
                    switch(("login-unlock-ws", i), kept, true, theme).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if kept {
                                opnterm_vault::login_unlock::forget(key.0);
                                this.set(cx, |s| {
                                    if !s.login_unlock_skip.contains(&key) {
                                        s.login_unlock_skip.push(key);
                                    }
                                });
                                this.refresh_touch_id(cx);
                            } else {
                                let data = this.data.clone();
                                let view = cx.new(|cx| {
                                    crate::LoginUnlockDialog::for_workspace(data, key, cx)
                                });
                                this.show_login_unlock(view, cx);
                            }
                        },
                    )),
                    theme,
                )
                .pl(px(18.0))
                .into_any_element(),
            );
        }
        rows
    }

    /// Opens `view`; the Security page reads the keychain again when it
    /// kept a password.
    fn show_login_unlock(
        &mut self,
        view: Entity<crate::LoginUnlockDialog>,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe(&view, |this, _, _: &crate::LoginUnlockChanged, cx| {
            this.refresh_touch_id(cx);
            cx.notify();
        })
        .detach();
        self.modals.update(cx, |m, cx| m.show(view, cx));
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
            .child(Self::row_device(
                "Lock the vault after",
                Some(if s.auto_lock_minutes == 0 && s.login_unlock {
                    "Off: the vault locks when the computer sleeps or its screen locks, and \
                     opens again with your login."
                } else if s.auto_lock_minutes == 0 && cfg!(target_os = "macos") {
                    "Auto-lock is off: the vault stays unlocked until you lock it (\u{2318}L) or quit."
                } else if s.auto_lock_minutes == 0 {
                    "Auto-lock is off: the vault stays unlocked until you lock it (Ctrl+Shift+L) or quit."
                } else {
                    "of no keyboard or mouse input. Open sessions keep running."
                }),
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
            .child(Self::row_device(
                if cfg!(target_os = "macos") {
                    "Lock when the Mac sleeps"
                } else {
                    "Lock when the computer sleeps"
                },
                Some(
                    "Also when the screen locks. Only the vault locks: terminals and open \
                     sessions keep running.",
                ),
                switch("lock-on-sleep", s.lock_on_sleep, true, theme).on_click(cx.listener(
                    |this, _, _, cx| this.set(cx, |s| s.lock_on_sleep = !s.lock_on_sleep),
                )),
                theme,
            ))
            .children(self.login_unlock_rows(s, cx, theme))
            .child(Self::row_device(
                "Master password",
                Some("Your recovery key keeps working after a change."),
                if can_change {
                    change.on_click(cx.listener(|this, _, _, cx| this.change_password(cx)))
                } else {
                    disabled(change)
                },
                theme,
            ))
            .children(self.touch_id_rows(cx, theme))
            .child(Self::row_device(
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

impl SettingsView {
    /// The nav column: search, the groups with their pages, About.
    fn nav(
        &self,
        has_server: bool,
        is_admin: bool,
        searching: bool,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let button = |id: &'static str, page: SettingsPage, cx: &mut Context<Self>| {
            let active = self.page == page && !searching;
            div()
                .id(id)
                .flex()
                .items_center()
                .flex_shrink_0()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .when(active, |d| d.bg(theme.accent_soft).text_color(theme.accent))
                .when(!active, |d| {
                    d.text_color(theme.text).hover(|h| h.bg(theme.bg_input))
                })
                .child(page.label_for(Client::Desktop))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.go(page, None, cx);
                }))
        };
        let mut nav = div()
            .id("settings-nav")
            .flex()
            .flex_col()
            .w(px(230.0))
            .flex_shrink_0()
            .px(px(12.0))
            .py(px(14.0))
            .border_r_1()
            .border_color(theme.border)
            .overflow_y_scroll()
            .child(div().pb(px(6.0)).child(self.search.clone()));
        let ids = [
            "nav-general",
            "nav-appearance",
            "nav-terminal",
            "nav-dashboard",
            "nav-unlock",
            "nav-workspaces",
            "nav-host-defaults",
            "nav-networks",
            "nav-backups",
            "nav-security",
            "nav-servers",
            "nav-credentials",
            "nav-users",
            "nav-features",
            "nav-server-sessions",
            "nav-server-updates",
            "nav-about",
        ];
        for (group, pages) in settings_nav::nav(is_admin, has_server, Client::Desktop) {
            nav = nav
                .child(
                    div()
                        .mt(px(14.0))
                        .mx(px(10.0))
                        .mb(px(2.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(group.label(Client::Desktop).to_uppercase()),
                )
                .child(
                    div()
                        .mx(px(10.0))
                        .mb(px(4.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted.opacity(0.8))
                        .child(group.help()),
                );
            for page in pages {
                let id = ids[SettingsPage::ALL
                    .iter()
                    .position(|p| *p == page)
                    .unwrap_or(0)];
                nav = nav.child(button(id, page, cx));
            }
        }
        nav.child(div().h(px(14.0)).flex_shrink_0()).child(button(
            "nav-about",
            SettingsPage::About,
            cx,
        ))
    }

    /// A page's title with its tag, and its intro.
    fn header(&self, page: SettingsPage, theme: &Theme) -> gpui::Div {
        let mut title = div().flex().flex_row().items_center().gap(px(12.0)).child(
            div()
                .text_size(px(20.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(page.label_for(Client::Desktop)),
        );
        if let Some(tag) = page.tag() {
            title = title.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(theme.border)
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(div().size(px(6.0)).rounded_full().bg(theme.accent))
                    .child(tag),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(title)
            .child(help(page.intro(), theme).mt(px(4.0)))
    }

    /// Search results: each hit names its page and opens it at its row.
    fn results(
        &self,
        query: &str,
        has_server: bool,
        is_admin: bool,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::Div {
        let hits = settings_nav::search_with(query, is_admin, has_server, Client::Desktop);
        let mut col = div().flex().flex_col().child(
            div()
                .text_size(px(20.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(if hits.is_empty() {
                    settings_nav::NO_MATCH.to_string()
                } else {
                    format!("{} found", hits.len())
                }),
        );
        for (i, hit) in hits.into_iter().enumerate() {
            let (page, label) = (hit.page, hit.label.clone());
            col = col.child(
                div()
                    .id(("search-hit", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(theme.border.opacity(0.55))
                    .cursor_pointer()
                    .hover(|h| h.bg(theme.bg_input))
                    .child(div().flex_1().min_w_0().child(hit.label.clone()))
                    .children(hit.note.map(|n| help(n, theme)))
                    .child(help(page.label_for(Client::Desktop), theme))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.go(page, Some(label.clone()), cx);
                    })),
            );
        }
        col
    }

    /// Host defaults: which workspace (when there are several), the intro
    /// and the host editor's rows.
    fn host_defaults(&mut self, cx: &mut Context<Self>, theme: &Theme) -> gpui::Div {
        if self.defaults.is_none() {
            self.open_defaults(cx);
        }
        let Some((ws, editor)) = self.defaults.clone() else {
            return div().child(caption(
                "Unlock a workspace to set what its hosts start with.",
                theme,
            ));
        };
        let unlocked: Vec<(WorkspaceId, String)> = {
            let d = self.data.read(cx);
            d.workspaces()
                .iter()
                .filter(|w| d.is_unlocked(w.id))
                .map(|w| (w.id, w.name.clone()))
                .collect()
        };
        let mut col = div().flex().flex_col();
        if unlocked.len() > 1 {
            let mut chips = segments(theme).flex_wrap();
            for (i, (id, name)) in unlocked.into_iter().enumerate() {
                chips = chips.child(
                    segment(("defaults-ws", i), name, id == ws, true, theme).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if this.flush(cx) {
                                this.defaults_ws = Some(id);
                                this.open_defaults(cx);
                                cx.notify();
                            }
                        },
                    )),
                );
            }
            col = col.child(div().flex().mt(px(14.0)).child(chips));
        }
        // Whose defaults: every host's, or those of one device type.
        let kinds = {
            let lib = crate::Profiles::lib(cx);
            let known = lib
                .all()
                .into_iter()
                .map(|p| (p.id.clone(), p.name.clone()));
            let d = self.data.read(cx);
            d.workspace(ws)
                .map(|w| kind_choices(known, &w.defaults))
                .unwrap_or_default()
        };
        let current = self.defaults_kind.clone();
        let name = current
            .as_ref()
            .and_then(|c| kinds.iter().find(|(k, _)| k == c))
            .map(|(_, n)| n.clone());
        let mut chips = segments(theme).flex_wrap();
        let choices = std::iter::once((None, EVERY_HOST.to_string()))
            .chain(kinds.into_iter().map(|(k, n)| (Some(k), n)));
        for (i, (kind, label)) in choices.enumerate() {
            let on = kind == current;
            chips = chips.child(
                segment(("defaults-kind", i), label, on, true, theme).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if this.flush(cx) {
                            this.defaults_kind = kind.clone();
                            this.open_defaults(cx);
                            cx.notify();
                        }
                    },
                )),
            );
        }
        col.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .mt(px(14.0))
                .child(DEFAULTS_FOR)
                .child(div().flex().child(chips))
                .child(caption(defaults_for_text(name.as_deref()), theme)),
        )
        .child(editor)
    }

    fn page_view(
        &mut self,
        s: &Settings,
        cx: &mut Context<Self>,
        theme: &Theme,
    ) -> gpui::AnyElement {
        match self.page {
            SettingsPage::General => self.general(s, cx, theme).into_any_element(),
            SettingsPage::Appearance => self.appearance(s, cx, theme).into_any_element(),
            SettingsPage::Terminal => self.terminal(s, cx, theme).into_any_element(),
            SettingsPage::Dashboard => self.dashboard(s, cx, theme).into_any_element(),
            SettingsPage::Workspaces
            | SettingsPage::UsersInvites
            | SettingsPage::Features
            | SettingsPage::ServerSessions
            | SettingsPage::ServerUpdates => {
                div().child(self.workspaces.clone()).into_any_element()
            }
            SettingsPage::HostDefaults => self.host_defaults(cx, theme).into_any_element(),
            SettingsPage::Networks => div().child(self.networks.clone()).into_any_element(),
            SettingsPage::Backups => div().child(self.destinations.clone()).into_any_element(),
            SettingsPage::Security => self.security(s, cx, theme).into_any_element(),
            SettingsPage::About => self.about(cx, theme).into_any_element(),
            // Phone pages: the desktop never shows them.
            SettingsPage::Unlock | SettingsPage::Servers | SettingsPage::Credentials => {
                self.general(s, cx, theme).into_any_element()
            }
        }
    }

    /// Scrolls to the row of a search hit once it has been painted.
    fn scroll_to_pending(&mut self, cx: &mut Context<Self>) {
        let Some((label, tries)) = self.pending_scroll.clone() else {
            return;
        };
        let top = ROW_TOPS.with(|m| m.borrow().get(&label).copied());
        match top {
            Some(y) => {
                let at = self.scroll.offset();
                let target = at.y + (self.scroll.bounds().origin.y + px(24.0) - y);
                self.scroll.set_offset(point(at.x, target.min(px(0.0))));
                self.pending_scroll = None;
            }
            None if tries < 8 => {
                self.pending_scroll = Some((label, tries + 1));
            }
            None => self.pending_scroll = None,
        }
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let s = AppSettings::get(cx);
        let (has_server, is_admin) = self.access(cx);
        // A page that is gone (signed out of the server) shows General.
        self.page = settings_nav::resolve_page(self.page, is_admin, has_server, Client::Desktop);
        let query = self.search.read(cx).text().trim().to_string();
        let searching = !query.is_empty();
        let nav = self.nav(has_server, is_admin, searching, cx, &theme);
        let body = if searching {
            self.results(&query, has_server, is_admin, cx, &theme)
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .child(self.header(self.page, &theme))
                .child(self.page_view(&s, cx, &theme))
                .into_any_element()
        };
        self.scroll_to_pending(cx);
        div()
            .flex()
            .flex_row()
            .size_full()
            .min_h_0()
            .text_color(theme.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && this.menu.take().is_some() {
                    cx.notify();
                }
            }))
            .child(nav)
            .child(
                div()
                    .id("settings-content")
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(36.0))
                    .pt(px(20.0))
                    .pb(px(28.0))
                    .child(div().max_w(px(820.0)).child(body)),
            )
    }
}
