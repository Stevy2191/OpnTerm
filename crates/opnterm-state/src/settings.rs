// SPDX-License-Identifier: GPL-3.0-or-later
//! App settings, kept in a small versioned JSON file next to the database
//! (`settings.json`). Settings are not secret.
//!
//! Loading is lenient: every known field is read on its own, a missing or
//! invalid field falls back to its default, and unknown fields are kept and
//! written back unchanged. A file from a newer version is read the same way
//! (what this version knows is used) and keeps its higher version number
//! on save, so nothing a newer OpnTerm wrote is lost.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::dashboard::{DashboardPrefs, StartScreen};
use crate::discovery::DiscoveryPrefs;
use crate::prefs::{DEFAULT_SCROLLBACK, TerminalPrefs};
use crate::scrollbar::ScrollBarMode;
use crate::sidebar::SidebarScope;
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::look::{Look, SYSTEM, clean_accent};
use opnterm_core::nmap::NmapPrefs;
use opnterm_skin::{Builtin, UnlockAnimation};
pub use opnterm_sync::server_page::ListChoice as ServerPageList;
pub use opnterm_sync::server_tabs::CloseServerTab;

/// Version written by this build.
pub const SETTINGS_VERSION: u64 = 1;
/// File name, next to the database.
pub const SETTINGS_FILE: &str = "settings.json";
/// Default auto-lock delay.
pub const DEFAULT_AUTO_LOCK_MINUTES: u32 = 15;
/// Auto-lock range offered in Settings.
pub const AUTO_LOCK_MINUTES: std::ops::RangeInclusive<u32> = 1..=720;
/// `auto_lock_minutes` value that turns auto-lock off.
pub const AUTO_LOCK_NEVER: u32 = 0;
/// Font sizes accepted from the file and offered in Settings.
pub const FONT_SIZES: std::ops::RangeInclusive<f32> = 8.0..=32.0;

/// Which skin is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkinChoice {
    DefaultDark,
    DefaultLight,
    /// Follows the system appearance (light or dark).
    MatchSystem,
    /// The original cyan Default Dark.
    Classic,
    Copper,
    Cursed,
    /// A colour theme (#112): Dracula, Nord… on the default layout.
    Theme(Builtin),
    /// A skin imported into `<data>/skins/<id>/`.
    User(String),
    /// A value written by a newer OpnTerm: the default dark skin is used and
    /// the value is saved back unchanged.
    Unknown(String),
}

impl SkinChoice {
    /// The built-in choices, in the order Settings lists them.
    pub const ALL: [SkinChoice; 6] = [
        SkinChoice::DefaultDark,
        SkinChoice::DefaultLight,
        SkinChoice::MatchSystem,
        SkinChoice::Classic,
        SkinChoice::Copper,
        SkinChoice::Cursed,
    ];

    pub fn key(&self) -> String {
        match self {
            Self::DefaultDark => "default-dark".into(),
            Self::DefaultLight => "default-light".into(),
            Self::MatchSystem => "match-system".into(),
            Self::Classic => "classic".into(),
            Self::Copper => "copper".into(),
            Self::Cursed => "cursed".into(),
            Self::Theme(b) => b.key().into(),
            Self::User(id) => format!("user:{id}"),
            Self::Unknown(k) => k.clone(),
        }
    }

    pub fn from_key(s: &str) -> Self {
        // A removed skin (Steampunk) is its replacement (Default Dark), so
        // saving writes the new key.
        let s = opnterm_core::look::migrate_skin_key(s);
        if let Some(c) = Self::ALL.into_iter().find(|c| c.key() == s) {
            return c;
        }
        if s == SYSTEM {
            return Self::MatchSystem;
        }
        if let Some(b) = Builtin::from_key(s).filter(|b| b.is_theme()) {
            return Self::Theme(b);
        }
        match s.strip_prefix("user:") {
            Some(id) if !id.is_empty() => Self::User(id.to_string()),
            _ => Self::Unknown(s.to_string()),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::DefaultDark => "Default Dark".into(),
            Self::DefaultLight => "Default Light".into(),
            Self::MatchSystem => if cfg!(target_os = "macos") {
                "Match macOS"
            } else {
                "Match system"
            }
            .into(),
            Self::Classic => "Classic".into(),
            Self::Copper => "Copper Circuit".into(),
            Self::Cursed => "Cursed".into(),
            Self::Theme(b) => b.title().into(),
            Self::User(id) => id.clone(),
            Self::Unknown(_) => "Default Dark".into(),
        }
    }

    /// The colour themes, in the order Settings lists them.
    pub fn themes() -> Vec<SkinChoice> {
        opnterm_skin::themes()
            .iter()
            .map(|b| SkinChoice::Theme(*b))
            .collect()
    }

    /// The key the synced look uses ("Match system" is `system`).
    pub fn look_key(&self) -> String {
        match self {
            Self::MatchSystem => SYSTEM.into(),
            c => c.key(),
        }
    }

    /// Whether the dark default skin is used, given the system appearance
    /// (only meaningful for the default skins).
    pub fn is_dark(&self, system_dark: bool) -> bool {
        match self {
            Self::DefaultLight => false,
            Self::MatchSystem => system_dark,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `None`: the skin's UI font.
    pub ui_font: Option<String>,
    /// `None`: the skin's terminal font.
    pub terminal_font: Option<String>,
    /// `None`: the skin's sizes.
    pub ui_size: Option<f32>,
    pub terminal_size: Option<f32>,
    pub skin: SkinChoice,
    /// What "Match system" uses in light and dark mode (#112).
    pub system_light: SkinChoice,
    pub system_dark: SkinChoice,
    /// The accent colour, `#rrggbb` (`None`: the theme's own).
    pub accent: Option<String>,
    /// The terminal's theme (`None`: the interface's colours).
    pub terminal_theme: Option<SkinChoice>,
    /// This device keeps its own look instead of the account's synced one.
    pub own_look: bool,
    /// Use the built-in English wording instead of the skin's.
    pub plain_wording: bool,
    /// Opening a link brings the browser to the front (macOS; Settings >
    /// General). Off: the page opens where the browser already is, and
    /// OpnTerm stays in front.
    pub raise_browser: bool,
    pub auto_lock_minutes: u32,
    /// Lock the vault when the computer sleeps or its screen locks.
    pub lock_on_sleep: bool,
    /// Unlock the workspaces when the computer's login unlocks, and lock
    /// them when the computer locks (macOS; off by default). Per device:
    /// it needs a keychain item made here, so a backup never carries it.
    pub login_unlock: bool,
    /// Workspaces left out of `login_unlock` on this device (their switch
    /// turned off on the Security page): they always ask for the password.
    pub login_unlock_skip: Vec<WorkspaceId>,
    /// Show the notices of server accounts (#111) as system notifications.
    pub server_notices: bool,
    pub option_as_meta: bool,
    /// Selecting text in a terminal copies it (PuTTY style).
    pub copy_on_select: bool,
    /// A right-click in a terminal pastes instead of opening the menu.
    pub right_click_paste: bool,
    /// Pasting several lines into a terminal asks first (on by default).
    pub warn_multiline_paste: bool,
    /// Pasting or dropping an image on an SSH terminal copies it to the
    /// host and types its path (#94).
    pub paste_images: bool,
    /// Settings > Terminal > "Keep command history" (#105).
    pub keep_history: bool,
    /// Where pasted images go on the host; blank: the default folder.
    pub paste_folder: String,
    /// The Files tab shows this Mac next to the server (side by side).
    pub files_show_mac: bool,
    /// The Files tab shows the server as a grid of icons (else a list).
    pub files_grid: bool,
    /// The Commands panel is open on the right.
    pub snippets_open: bool,
    /// It lies over the terminals instead of taking room from them (#123).
    pub commands_over: bool,
    /// Snippets pinned to its top, in the order they were pinned (this
    /// device only).
    pub pinned_snippets: Vec<opnterm_core::ids::SnippetId>,
    /// Session logs start each line with the time.
    pub log_timestamps: bool,
    /// When terminals show their scroll bar (Settings > Terminal).
    pub scroll_bar: ScrollBarMode,
    /// SSH tabs show the host's CPU, memory and `/` in the status bar
    /// (Settings > Terminal).
    pub host_stats: bool,
    /// Settings > Terminal > "When a serial adapter is plugged in".
    pub serial_plugged: opnterm_core::serial::PluggedSetting,
    /// Adapters that open by themselves ("Always open this adapter").
    pub serial_always: Vec<String>,
    /// The saved hosts opened last, the latest first (this device only):
    /// the tab row's + lists them first.
    pub recent_hosts: Vec<HostId>,
    /// Settings > Terminal > "When I close a server tab" (#116): closing a
    /// tab that runs on the server ends its session there, keeps it, or
    /// asks. Quitting follows it too.
    pub close_server_tab: CloseServerTab,
    /// The Server tab's chosen card, shown again next time (#117).
    pub server_page_list: ServerPageList,
    /// Sidebar width in points (`None`: the default). Unused since the
    /// host drawer replaced the sidebar column; still read and written so
    /// settings files keep it.
    pub sidebar_width: Option<f32>,
    /// The pinned host drawer was closed (used only while it is pinned).
    pub sidebar_collapsed: bool,
    /// The host drawer is pinned: it stays open beside the tabs and panes.
    pub hosts_pinned: bool,
    /// What the sidebar shows (the account switcher).
    pub sidebar_scope: SidebarScope,
    /// The workspace that is open (`None`, or one no longer here: the local
    /// workspace, else the first one).
    pub sidebar_workspace: Option<WorkspaceId>,
    pub update_check: bool,
    /// Updates found by a check are downloaded and verified on their own
    /// (and, on macOS, installed when OpnTerm quits).
    pub auto_update: bool,
    /// Unix seconds of the last update check.
    pub last_update_check: Option<u64>,
    /// What opens at start (Settings > General).
    pub start_screen: StartScreen,
    /// Settings > Dashboard and the Dashboard list's choices.
    pub dashboard: DashboardPrefs,
    /// The Discovery tab's columns, sort, port choice and saved address
    /// lists (never the devices found).
    pub discovery: DiscoveryPrefs,
    /// The Nmap page's saved scans.
    pub nmap: NmapPrefs,
    /// Settings > Appearance > Unlock animation.
    pub unlock_animation: UnlockAnimation,
    /// Where each snippet's saved output goes (#17), this computer only.
    pub snippet_output: crate::output_save::OutputPrefs,
    /// Folder backup destinations (#21): a path means nothing on another
    /// device, so they are kept here, not in the vault.
    pub folder_destinations: Vec<opnterm_core::destinations::Destination>,
    /// The phone's extra-key rows as JSON (see
    /// [`opnterm_core::key_pages`]); `None`: the defaults. Per device,
    /// never synced.
    pub key_rows: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            ui_font: None,
            terminal_font: None,
            ui_size: None,
            terminal_size: None,
            skin: SkinChoice::DefaultDark,
            system_light: SkinChoice::DefaultLight,
            system_dark: SkinChoice::DefaultDark,
            accent: None,
            terminal_theme: None,
            own_look: false,
            plain_wording: false,
            raise_browser: false,
            auto_lock_minutes: DEFAULT_AUTO_LOCK_MINUTES,
            lock_on_sleep: true,
            login_unlock: false,
            login_unlock_skip: Vec::new(),
            server_notices: true,
            option_as_meta: TerminalPrefs::DEFAULT.option_as_meta,
            copy_on_select: false,
            right_click_paste: false,
            warn_multiline_paste: true,
            paste_images: true,
            keep_history: true,
            paste_folder: String::new(),
            files_show_mac: false,
            files_grid: true,
            snippets_open: false,
            commands_over: false,
            pinned_snippets: Vec::new(),
            log_timestamps: false,
            scroll_bar: TerminalPrefs::DEFAULT.scroll_bar,
            host_stats: TerminalPrefs::DEFAULT.host_stats,
            serial_plugged: Default::default(),
            serial_always: Vec::new(),
            recent_hosts: Vec::new(),
            close_server_tab: CloseServerTab::End,
            server_page_list: ServerPageList::Running,
            sidebar_width: None,
            sidebar_collapsed: false,
            hosts_pinned: false,
            sidebar_scope: SidebarScope::All,
            sidebar_workspace: None,
            update_check: true,
            auto_update: false,
            last_update_check: None,
            start_screen: StartScreen::Dashboard,
            dashboard: DashboardPrefs::default(),
            discovery: DiscoveryPrefs::default(),
            nmap: NmapPrefs::default(),
            snippet_output: Default::default(),
            folder_destinations: Vec::new(),
            key_rows: None,
            unlock_animation: UnlockAnimation::MatchSkin,
        }
    }
}

/// How many hosts [`Settings::recent_hosts`] keeps.
const MAX_RECENT_HOSTS: usize = 8;

impl Settings {
    /// Puts `host` first in the hosts opened last.
    pub fn note_opened(&mut self, host: HostId) {
        self.recent_hosts.retain(|h| *h != host);
        self.recent_hosts.insert(0, host);
        self.recent_hosts.truncate(MAX_RECENT_HOSTS);
    }

    /// Idle time before the vault locks; zero means never (see
    /// [`AUTO_LOCK_NEVER`]).
    pub fn auto_lock(&self) -> Duration {
        Duration::from_secs(u64::from(self.auto_lock_minutes) * 60)
    }

    /// The look as the account syncs it.
    pub fn look(&self) -> Look {
        Look {
            theme: self.skin.look_key(),
            light: self.system_light.key(),
            dark: self.system_dark.key(),
            accent: self.accent.clone(),
            terminal: self.terminal_theme.as_ref().map(SkinChoice::key),
        }
    }

    /// Takes the account's synced look.
    pub fn set_look(&mut self, l: &Look) {
        self.skin = SkinChoice::from_key(&l.theme);
        self.system_light = light_pair_choice(&l.light, SkinChoice::DefaultLight);
        self.system_dark = pair_choice(&l.dark, SkinChoice::DefaultDark);
        self.accent = l.accent.as_deref().and_then(clean_accent);
        self.terminal_theme = l.terminal.as_deref().map(SkinChoice::from_key);
    }

    /// The skin or theme in use, with "Match system" worked out.
    pub fn current_skin(&self, system_dark: bool) -> &SkinChoice {
        match self.skin {
            SkinChoice::MatchSystem if system_dark => &self.system_dark,
            SkinChoice::MatchSystem => &self.system_light,
            ref c => c,
        }
    }

    pub fn terminal_prefs(&self) -> TerminalPrefs {
        TerminalPrefs {
            option_as_meta: self.option_as_meta,
            copy_on_select: self.copy_on_select,
            right_click_paste: self.right_click_paste,
            warn_multiline_paste: self.warn_multiline_paste,
            scrollback: DEFAULT_SCROLLBACK,
            font_family: self.terminal_font.clone(),
            font_size: self.terminal_size,
            log_timestamps: self.log_timestamps,
            scroll_bar: self.scroll_bar,
            host_stats: self.host_stats,
        }
    }

    pub fn last_update_check_time(&self) -> Option<SystemTime> {
        self.last_update_check
            .map(|s| UNIX_EPOCH + Duration::from_secs(s))
    }

    pub fn set_last_update_check(&mut self, t: SystemTime) {
        self.last_update_check = t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs());
    }
}

/// Settings as read from a file, with what this version does not know.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsFile {
    pub settings: Settings,
    /// Version found in the file (this version's when new).
    pub version: u64,
    /// Fields this version does not know, written back unchanged.
    extra: Map<String, Value>,
}

const KNOWN: &[&str] = &[
    "version",
    "ui_font",
    "terminal_font",
    "ui_size",
    "terminal_size",
    "skin",
    "system_light",
    "system_dark",
    "accent",
    "terminal_theme",
    "own_look",
    "plain_wording",
    "raise_browser",
    "auto_lock_minutes",
    "lock_on_sleep",
    "login_unlock",
    "login_unlock_skip",
    "server_notices",
    "option_as_meta",
    "copy_on_select",
    "right_click_paste",
    "warn_multiline_paste",
    "paste_images",
    "keep_history",
    "paste_folder",
    "files_show_mac",
    "files_grid",
    "snippets_open",
    "commands_over",
    "pinned_snippets",
    "log_timestamps",
    "scroll_bar",
    "host_stats",
    "serial_plugged",
    "serial_always",
    "recent_hosts",
    "close_server_tab",
    "server_page_list",
    "sidebar_width",
    "sidebar_collapsed",
    "hosts_pinned",
    "sidebar_scope",
    "sidebar_workspace",
    "update_check",
    "auto_update",
    "last_update_check",
    "start_screen",
    "dashboard",
    "discovery",
    "nmap",
    "unlock_animation",
    "snippet_output",
    "folder_destinations",
    "key_rows",
];

/// A light or dark theme for "Match system": never "Match system" itself.
fn pair_choice(key: &str, default: SkinChoice) -> SkinChoice {
    match SkinChoice::from_key(key) {
        SkinChoice::MatchSystem => default,
        c => c,
    }
}

/// The light half of a pair: a removed skin (Steampunk) there is Default Light.
fn light_pair_choice(key: &str, default: SkinChoice) -> SkinChoice {
    pair_choice(opnterm_core::look::migrate_light_skin_key(key), default)
}

fn font_name(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 200)
        .map(str::to_string)
}

fn font_size(v: Option<&Value>) -> Option<f32> {
    v.and_then(Value::as_f64)
        .map(|f| f as f32)
        .filter(|f| FONT_SIZES.contains(f))
}

impl SettingsFile {
    pub fn new(settings: Settings) -> Self {
        SettingsFile {
            settings,
            version: SETTINGS_VERSION,
            extra: Map::new(),
        }
    }

    /// Reads `text` leniently (see the module docs). Text that is not a
    /// JSON object gives the defaults.
    pub fn parse(text: &str) -> SettingsFile {
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(text) else {
            return SettingsFile::default_file();
        };
        let d = Settings::default();
        let get = |k: &str| obj.get(k);
        let flag = |k: &str, def: bool| get(k).and_then(Value::as_bool).unwrap_or(def);
        let settings = Settings {
            ui_font: font_name(get("ui_font")),
            terminal_font: font_name(get("terminal_font")),
            ui_size: font_size(get("ui_size")),
            terminal_size: font_size(get("terminal_size")),
            skin: get("skin")
                .and_then(Value::as_str)
                .map_or(d.skin, SkinChoice::from_key),
            system_light: get("system_light")
                .and_then(Value::as_str)
                .map_or(d.system_light.clone(), |k| {
                    light_pair_choice(k, d.system_light)
                }),
            system_dark: get("system_dark")
                .and_then(Value::as_str)
                .map_or(d.system_dark.clone(), |k| pair_choice(k, d.system_dark)),
            accent: get("accent").and_then(Value::as_str).and_then(clean_accent),
            terminal_theme: get("terminal_theme")
                .and_then(Value::as_str)
                .map(SkinChoice::from_key),
            own_look: flag("own_look", d.own_look),
            plain_wording: flag("plain_wording", d.plain_wording),
            raise_browser: flag("raise_browser", d.raise_browser),
            auto_lock_minutes: get("auto_lock_minutes")
                .and_then(Value::as_u64)
                .and_then(|m| u32::try_from(m).ok())
                .filter(|m| *m == AUTO_LOCK_NEVER || AUTO_LOCK_MINUTES.contains(m))
                .unwrap_or(d.auto_lock_minutes),
            lock_on_sleep: flag("lock_on_sleep", d.lock_on_sleep),
            login_unlock: flag("login_unlock", d.login_unlock),
            login_unlock_skip: get("login_unlock_skip")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .filter_map(|u| uuid::Uuid::parse_str(u).ok())
                        .map(WorkspaceId)
                        .collect()
                })
                .unwrap_or_default(),
            server_notices: flag("server_notices", d.server_notices),
            option_as_meta: flag("option_as_meta", d.option_as_meta),
            copy_on_select: flag("copy_on_select", d.copy_on_select),
            right_click_paste: flag("right_click_paste", d.right_click_paste),
            warn_multiline_paste: flag("warn_multiline_paste", d.warn_multiline_paste),
            paste_images: flag("paste_images", d.paste_images),
            keep_history: flag("keep_history", d.keep_history),
            paste_folder: get("paste_folder")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|f| f.len() <= 1024)
                .unwrap_or_default()
                .to_string(),
            files_show_mac: flag("files_show_mac", d.files_show_mac),
            files_grid: flag("files_grid", d.files_grid),
            snippets_open: flag("snippets_open", d.snippets_open),
            commands_over: flag("commands_over", d.commands_over),
            pinned_snippets: get("pinned_snippets")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            log_timestamps: flag("log_timestamps", d.log_timestamps),
            scroll_bar: get("scroll_bar")
                .and_then(Value::as_str)
                .map_or(d.scroll_bar, ScrollBarMode::from_key),
            host_stats: flag("host_stats", d.host_stats),
            serial_plugged: get("serial_plugged")
                .and_then(Value::as_str)
                .map_or(d.serial_plugged, |k| {
                    opnterm_core::serial::PluggedSetting::from_key(k)
                }),
            serial_always: get("serial_always")
                .and_then(Value::as_array)
                .map(|l| {
                    l.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            recent_hosts: get("recent_hosts")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            close_server_tab: get("close_server_tab")
                .and_then(Value::as_str)
                .map_or(d.close_server_tab, CloseServerTab::from_key),
            server_page_list: get("server_page_list")
                .and_then(Value::as_str)
                .map_or(d.server_page_list, ServerPageList::from_key),
            sidebar_width: get("sidebar_width")
                .and_then(Value::as_f64)
                .map(|w| clamp_sidebar_width(w as f32)),
            sidebar_collapsed: flag("sidebar_collapsed", d.sidebar_collapsed),
            hosts_pinned: flag("hosts_pinned", d.hosts_pinned),
            sidebar_scope: get("sidebar_scope")
                .and_then(Value::as_str)
                .map_or(d.sidebar_scope, SidebarScope::from_key),
            sidebar_workspace: get("sidebar_workspace")
                .and_then(Value::as_str)
                .and_then(|u| uuid::Uuid::parse_str(u).ok())
                .map(WorkspaceId),
            update_check: flag("update_check", d.update_check),
            auto_update: flag("auto_update", d.auto_update),
            last_update_check: get("last_update_check").and_then(Value::as_u64),
            start_screen: get("start_screen")
                .and_then(Value::as_str)
                .map_or(d.start_screen, StartScreen::from_key),
            dashboard: DashboardPrefs::from_json(get("dashboard")),
            discovery: DiscoveryPrefs::from_json(get("discovery")),
            nmap: NmapPrefs::from_json(get("nmap")),
            unlock_animation: get("unlock_animation")
                .and_then(Value::as_str)
                .map_or(d.unlock_animation, UnlockAnimation::from_key),
            snippet_output: crate::output_save::OutputPrefs::from_json(get("snippet_output")),
            folder_destinations: folder_destinations(get("folder_destinations")),
            key_rows: get("key_rows")
                .and_then(Value::as_str)
                .filter(|r| r.len() <= 16 * 1024)
                .map(str::to_string),
        };
        let version = get("version")
            .and_then(Value::as_u64)
            .unwrap_or(SETTINGS_VERSION);
        let extra = obj
            .iter()
            .filter(|(k, _)| !KNOWN.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        SettingsFile {
            settings,
            version,
            extra,
        }
    }

    fn default_file() -> SettingsFile {
        SettingsFile::new(Settings::default())
    }

    /// Whether the file was written by a newer OpnTerm.
    pub fn is_newer(&self) -> bool {
        self.version > SETTINGS_VERSION
    }

    pub fn to_json(&self) -> String {
        let s = &self.settings;
        let mut obj = self.extra.clone();
        let mut known = json!({
            "version": self.version.max(SETTINGS_VERSION),
            "ui_font": s.ui_font,
            "terminal_font": s.terminal_font,
            "ui_size": s.ui_size,
            "terminal_size": s.terminal_size,
            "skin": s.skin.key(),
            "system_light": s.system_light.key(),
            "system_dark": s.system_dark.key(),
            "accent": s.accent,
            "terminal_theme": s.terminal_theme.as_ref().map(SkinChoice::key),
            "own_look": s.own_look,
            "plain_wording": s.plain_wording,
            "raise_browser": s.raise_browser,
            "auto_lock_minutes": s.auto_lock_minutes,
            "lock_on_sleep": s.lock_on_sleep,
            "server_notices": s.server_notices,
            "option_as_meta": s.option_as_meta,
            "copy_on_select": s.copy_on_select,
            "right_click_paste": s.right_click_paste,
            "paste_images": s.paste_images,
            "paste_folder": s.paste_folder,
            "files_show_mac": s.files_show_mac,
            "files_grid": s.files_grid,
            "snippets_open": s.snippets_open,
            "log_timestamps": s.log_timestamps,
            "scroll_bar": s.scroll_bar.key(),
            "host_stats": s.host_stats,
            "close_server_tab": s.close_server_tab.key(),
            "server_page_list": s.server_page_list.key(),
            "sidebar_width": s.sidebar_width,
            "sidebar_collapsed": s.sidebar_collapsed,
            "sidebar_scope": s.sidebar_scope.key(),
            "update_check": s.update_check,
            "auto_update": s.auto_update,
            "last_update_check": s.last_update_check,
            "start_screen": s.start_screen.key(),
            "dashboard": s.dashboard.to_json(),
            "discovery": s.discovery.to_json(),
            "unlock_animation": s.unlock_animation.key(),
            "snippet_output": s.snippet_output.to_json(),
            "folder_destinations": s.folder_destinations,
        });
        // Set here: `json!` takes no more fields (its recursion limit).
        known["nmap"] = s.nmap.to_json();
        if let Value::Object(k) = known {
            obj.extend(k);
        }
        // Outside `json!`, which has a recursion limit.
        obj.insert("keep_history".into(), json!(s.keep_history));
        obj.insert("hosts_pinned".into(), json!(s.hosts_pinned));
        obj.insert("warn_multiline_paste".into(), json!(s.warn_multiline_paste));
        obj.insert("serial_plugged".into(), json!(s.serial_plugged.key()));
        obj.insert("serial_always".into(), json!(s.serial_always));
        obj.insert("recent_hosts".into(), json!(s.recent_hosts));
        obj.insert("commands_over".into(), json!(s.commands_over));
        obj.insert("pinned_snippets".into(), json!(s.pinned_snippets));
        obj.insert("login_unlock".into(), json!(s.login_unlock));
        obj.insert(
            "login_unlock_skip".into(),
            json!(
                s.login_unlock_skip
                    .iter()
                    .map(|w| w.0.to_string())
                    .collect::<Vec<_>>()
            ),
        );
        obj.insert("key_rows".into(), json!(s.key_rows));
        obj.insert(
            "sidebar_workspace".into(),
            json!(s.sidebar_workspace.map(|w| w.0.to_string())),
        );
        serde_json::to_string_pretty(&Value::Object(obj)).unwrap_or_default()
    }

    /// Reads `path`; a missing or unreadable file gives the defaults.
    pub fn load(path: &Path) -> SettingsFile {
        match std::fs::read_to_string(path) {
            Ok(t) => SettingsFile::parse(&t),
            Err(_) => SettingsFile::default_file(),
        }
    }

    /// Writes `path` atomically (temporary file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("json.tmp");
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(self.to_json().as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)
    }
}

/// `<data dir>/settings.json`.
pub fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SETTINGS_FILE)
}

/// The sidebar's default width.
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 260.0;

/// A sidebar width the window can show: 180 to 600 points.
pub fn clamp_sidebar_width(w: f32) -> f32 {
    if w.is_finite() {
        w.clamp(180.0, 600.0)
    } else {
        SIDEBAR_DEFAULT_WIDTH
    }
}

impl Settings {
    /// The sidebar's width in points.
    pub fn sidebar_width(&self) -> f32 {
        self.sidebar_width
            .map_or(SIDEBAR_DEFAULT_WIDTH, clamp_sidebar_width)
    }
}

/// The most folder destinations kept.
const MAX_FOLDER_DESTINATIONS: usize = 100;

/// The folder destinations in the file: valid folder ones only.
fn folder_destinations(v: Option<&Value>) -> Vec<opnterm_core::destinations::Destination> {
    use opnterm_core::destinations::{Destination, Place, check};
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| serde_json::from_value::<Destination>(e.clone()).ok())
        .filter(|d| matches!(d.place, Place::Folder { .. }) && check(d).is_ok())
        .take(MAX_FOLDER_DESTINATIONS)
        .collect()
}
