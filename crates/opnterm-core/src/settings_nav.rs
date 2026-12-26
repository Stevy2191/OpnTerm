// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings as a page (page 5): the groups, the pages in each, their tags
//! and intros, which pages only admins see, and a search index of every
//! setting row each client has, so the desktop, web and phone draw the same
//! structure and find the same settings.
//!
//! The index lists the rows as they are today (label, a few keywords, page).
//! Host defaults takes its rows from [`crate::host_editor`] instead, so the
//! two never drift.

use crate::host_editor::{self, RowId};

/// The three apps. Pages and rows differ a little between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Client {
    Desktop,
    Web,
    Android,
}

impl Client {
    /// The `app` an issue reports: "Desktop", "Web" or "Android".
    pub fn app_label(self) -> &'static str {
        match self {
            Client::Desktop => crate::about_app::APP_DESKTOP,
            Client::Web => crate::about_app::APP_WEB,
            Client::Android => crate::about_app::APP_ANDROID,
        }
    }
}

/// The nav's three groups. About sits below them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingsGroup {
    ThisDevice,
    Synced,
    ServerAdmin,
}

impl SettingsGroup {
    pub const ALL: [SettingsGroup; 3] = [
        SettingsGroup::ThisDevice,
        SettingsGroup::Synced,
        SettingsGroup::ServerAdmin,
    ];

    /// "This device", "Synced", "Server · admin"; on the phone "This phone".
    pub fn label(self, client: Client) -> &'static str {
        match self {
            SettingsGroup::ThisDevice if client == Client::Android => "This phone",
            SettingsGroup::ThisDevice => "This device",
            SettingsGroup::Synced => "Synced",
            SettingsGroup::ServerAdmin => "Server \u{b7} admin",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            SettingsGroup::ThisDevice => "Only here. Each device keeps its own.",
            SettingsGroup::Synced => "Same on every device.",
            SettingsGroup::ServerAdmin => "Your OpnTerm server.",
        }
    }

    /// The chip at the top of each page in the group.
    pub fn tag(self) -> &'static str {
        match self {
            SettingsGroup::ThisDevice => "This device only",
            SettingsGroup::Synced => "Synced to all devices",
            SettingsGroup::ServerAdmin => "Applies to everyone on this server",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            SettingsGroup::ThisDevice => "this-device",
            SettingsGroup::Synced => "synced",
            SettingsGroup::ServerAdmin => "server-admin",
        }
    }
}

/// The note on a row of a Synced page that is kept on this device only.
pub const DEVICE_ONLY_NOTE: &str = "This device only";

/// The Host defaults page's intro.
pub const HOST_DEFAULTS_INTRO: &str = "What every host in this workspace starts with. Folders and hosts show \u{201c}from Host defaults\u{201d} until they override it.";

/// What the search box says when nothing matches.
pub const SEARCH_PLACEHOLDER: &str = "Search settings";
pub const NO_MATCH: &str = "No settings match";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingsPage {
    General,
    Appearance,
    Terminal,
    Dashboard,
    /// Phone only.
    Unlock,
    Workspaces,
    HostDefaults,
    Networks,
    Backups,
    Security,
    /// Phone only.
    Servers,
    /// Phone only: the desktop and web keep the Credentials rail item.
    Credentials,
    UsersInvites,
    Features,
    ServerSessions,
    ServerUpdates,
    /// Below the groups.
    About,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 17] = [
        SettingsPage::General,
        SettingsPage::Appearance,
        SettingsPage::Terminal,
        SettingsPage::Dashboard,
        SettingsPage::Unlock,
        SettingsPage::Workspaces,
        SettingsPage::HostDefaults,
        SettingsPage::Networks,
        SettingsPage::Backups,
        SettingsPage::Security,
        SettingsPage::Servers,
        SettingsPage::Credentials,
        SettingsPage::UsersInvites,
        SettingsPage::Features,
        SettingsPage::ServerSessions,
        SettingsPage::ServerUpdates,
        SettingsPage::About,
    ];

    /// The page name on the desktop and web.
    pub fn label(self) -> &'static str {
        match self {
            SettingsPage::General => "General",
            SettingsPage::Appearance => "Appearance",
            SettingsPage::Terminal => "Terminal",
            SettingsPage::Dashboard => "Dashboard",
            SettingsPage::Unlock => "Unlock",
            SettingsPage::Workspaces => "Workspaces",
            SettingsPage::HostDefaults => "Host defaults",
            SettingsPage::Networks => "Networks",
            SettingsPage::Backups => "Backups",
            SettingsPage::Security => "Security",
            SettingsPage::Servers => "Servers",
            SettingsPage::Credentials => "Credentials",
            SettingsPage::UsersInvites => "Users & invites",
            SettingsPage::Features => "Push notifications",
            SettingsPage::ServerSessions => "Activity & limits",
            SettingsPage::ServerUpdates => "Server & updates",
            SettingsPage::About => "About",
        }
    }

    /// The page name on `client` (the phone's Terminal is "Terminal & keyboard").
    pub fn label_for(self, client: Client) -> &'static str {
        match (self, client) {
            (SettingsPage::Terminal, Client::Android) => "Terminal & keyboard",
            _ => self.label(),
        }
    }

    /// A stable id for deep links, tests and Kotlin ("host-defaults").
    pub fn key(self) -> &'static str {
        match self {
            SettingsPage::General => "general",
            SettingsPage::Appearance => "appearance",
            SettingsPage::Terminal => "terminal",
            SettingsPage::Dashboard => "dashboard",
            SettingsPage::Unlock => "unlock",
            SettingsPage::Workspaces => "workspaces",
            SettingsPage::HostDefaults => "host-defaults",
            SettingsPage::Networks => "networks",
            SettingsPage::Backups => "backups",
            SettingsPage::Security => "security",
            SettingsPage::Servers => "servers",
            SettingsPage::Credentials => "credentials",
            SettingsPage::UsersInvites => "users-invites",
            SettingsPage::Features => "features",
            SettingsPage::ServerSessions => "server-sessions",
            SettingsPage::ServerUpdates => "server-updates",
            SettingsPage::About => "about",
        }
    }

    pub fn from_key(key: &str) -> Option<SettingsPage> {
        SettingsPage::ALL.into_iter().find(|p| p.key() == key)
    }

    /// The group the page sits in; `None` for About.
    pub fn group(self) -> Option<SettingsGroup> {
        match self {
            SettingsPage::General
            | SettingsPage::Appearance
            | SettingsPage::Terminal
            | SettingsPage::Dashboard
            | SettingsPage::Unlock => Some(SettingsGroup::ThisDevice),
            SettingsPage::Workspaces
            | SettingsPage::HostDefaults
            | SettingsPage::Networks
            | SettingsPage::Backups
            | SettingsPage::Security
            | SettingsPage::Servers
            | SettingsPage::Credentials => Some(SettingsGroup::Synced),
            SettingsPage::UsersInvites
            | SettingsPage::Features
            | SettingsPage::ServerSessions
            | SettingsPage::ServerUpdates => Some(SettingsGroup::ServerAdmin),
            SettingsPage::About => None,
        }
    }

    /// The tag chip under the page title (About has none).
    pub fn tag(self) -> Option<&'static str> {
        self.group().map(SettingsGroup::tag)
    }

    /// Only admins of a linked server see it, and it is hidden when there is
    /// no server. Callers must still guard the calls behind it.
    pub fn admin_only(self) -> bool {
        self.group() == Some(SettingsGroup::ServerAdmin)
    }

    /// On the phone only.
    pub fn phone_only(self) -> bool {
        matches!(
            self,
            SettingsPage::Unlock | SettingsPage::Servers | SettingsPage::Credentials
        )
    }

    /// On the desktop and web only.
    pub fn desktop_web_only(self) -> bool {
        matches!(
            self,
            SettingsPage::Dashboard
                | SettingsPage::Security
                | SettingsPage::Backups
                | SettingsPage::UsersInvites
                | SettingsPage::Features
                | SettingsPage::ServerSessions
                | SettingsPage::ServerUpdates
        )
    }

    /// Whether `client` has the page at all (admin pages need an admin: see
    /// [`available`]).
    pub fn on(self, client: Client) -> bool {
        match client {
            Client::Android => !self.desktop_web_only(),
            // The web has no WireGuard Networks page.
            Client::Web => !self.phone_only() && self != SettingsPage::Networks,
            Client::Desktop => !self.phone_only(),
        }
    }

    /// One line under the page title.
    pub fn intro(self) -> &'static str {
        match self {
            SettingsPage::General => "How this app starts and talks to you.",
            SettingsPage::Appearance => "Skin, colours, fonts and highlighting.",
            SettingsPage::Terminal => "How terminals behave, copy, paste and keep history.",
            SettingsPage::Dashboard => {
                "How often hosts are checked, and what shows in the status bar."
            }
            SettingsPage::Unlock => "How this phone unlocks OpnTerm, and when it locks.",
            SettingsPage::Workspaces => "Your workspaces, account, sign-in and two-factor.",
            SettingsPage::HostDefaults => HOST_DEFAULTS_INTRO,
            SettingsPage::Networks => "WireGuard networks hosts can be reached through.",
            SettingsPage::Backups => "Where encrypted backups of your workspaces are saved.",
            SettingsPage::Security => "When the vault locks and how it unlocks.",
            SettingsPage::Servers => "The OpnTerm servers this phone syncs with.",
            SettingsPage::Credentials => "Passwords and keys your hosts share.",
            SettingsPage::UsersInvites => {
                "Who can sign in to this server, invites, sign-in rules and recovery."
            }
            SettingsPage::Features => "What this server offers, and push notifications.",
            SettingsPage::ServerSessions => {
                "Activity, and the sessions this server runs for hosts."
            }
            SettingsPage::ServerUpdates => "Server information, server backups and updates.",
            SettingsPage::About => "Version, links, and how to report a problem.",
        }
    }
}

/// Whether `client` shows `page` to this user.
pub fn available(page: SettingsPage, is_admin: bool, has_server: bool, client: Client) -> bool {
    page.on(client) && (!page.admin_only() || (is_admin && has_server && client != Client::Android))
}

/// `page` if it is there for this user, else General: what a deep link or a
/// palette entry to a hidden admin page lands on.
pub fn resolve_page(
    page: SettingsPage,
    is_admin: bool,
    has_server: bool,
    client: Client,
) -> SettingsPage {
    if available(page, is_admin, has_server, client) {
        page
    } else {
        SettingsPage::General
    }
}

/// The nav: the groups in order, each with its pages. A group with no page
/// for this user is left out (a non-admin never gets Server · admin). About
/// is not in it: it goes below, on every client.
pub fn nav(
    is_admin: bool,
    has_server: bool,
    client: Client,
) -> Vec<(SettingsGroup, Vec<SettingsPage>)> {
    SettingsGroup::ALL
        .into_iter()
        .filter_map(|g| {
            let pages: Vec<SettingsPage> = SettingsPage::ALL
                .into_iter()
                .filter(|p| p.group() == Some(g) && available(*p, is_admin, has_server, client))
                .collect();
            (!pages.is_empty()).then_some((g, pages))
        })
        .collect()
}

/// The five sections of Host defaults and the host-editor rows in each:
/// Connection, Terminal, Monitoring, Routing and Security. These are the
/// rows that inherit; host-only rows (name, address, forwards, host key)
/// are not part of it.
pub fn host_defaults_sections() -> Vec<(&'static str, Vec<RowId>)> {
    let target = host_editor::Target::Defaults;
    host_editor::sections(target)
        .into_iter()
        .map(|s| {
            (
                s.label(),
                host_editor::section_rows(s)
                    .filter(|r| host_editor::applies(target, r.id))
                    .map(|r| r.id)
                    .collect(),
            )
        })
        .collect()
}

/// One search hit: the page to open and the row to scroll to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub page: SettingsPage,
    /// A stable id for the row ("general.check-at-launch").
    pub row_key: String,
    pub label: String,
    /// "This device only" on a row of a Synced page that is not synced.
    pub note: Option<&'static str>,
}

struct Entry {
    page: SettingsPage,
    key: &'static str,
    label: &'static str,
    keywords: &'static str,
    clients: &'static [Client],
    device_only: bool,
}

const ALL: &[Client] = &[Client::Desktop, Client::Web, Client::Android];
const DW: &[Client] = &[Client::Desktop, Client::Web];
const DA: &[Client] = &[Client::Desktop, Client::Android];
const D: &[Client] = &[Client::Desktop];
const W: &[Client] = &[Client::Web];
const A: &[Client] = &[Client::Android];

const fn e(
    page: SettingsPage,
    key: &'static str,
    label: &'static str,
    keywords: &'static str,
    clients: &'static [Client],
) -> Entry {
    Entry {
        page,
        key,
        label,
        keywords,
        clients,
        device_only: false,
    }
}

/// A row on a Synced page that stays on this device.
const fn local(
    page: SettingsPage,
    key: &'static str,
    label: &'static str,
    keywords: &'static str,
    clients: &'static [Client],
) -> Entry {
    Entry {
        device_only: true,
        ..e(page, key, label, keywords, clients)
    }
}

use SettingsPage as P;

/// Every setting row each client has today, on the page it now lives on.
static INDEX: &[Entry] = &[
    // General
    e(
        P::General,
        "general.start-screen",
        "On start, open",
        "start screen startup launch dashboard last tabs local shell",
        D,
    ),
    e(
        P::General,
        "general.server-alerts",
        "Show notifications from the server",
        "alerts notifications server host down disk full",
        D,
    ),
    e(
        P::General,
        "general.check-at-launch",
        "Check for updates at launch",
        "updates automatic launch version",
        D,
    ),
    e(
        P::General,
        "general.auto-install",
        "Install updates automatically",
        "updates automatic install",
        D,
    ),
    e(
        P::General,
        "general.check-now",
        "Check now",
        "update updates check version release",
        D,
    ),
    e(
        P::General,
        "general.check-updates",
        "Check for updates",
        "update updates apk version release",
        A,
    ),
    e(
        P::General,
        "general.plain-wording",
        "Plain wording",
        "labels english wording jargon words",
        DW,
    ),
    e(
        P::General,
        "general.browser-front",
        "Bring the browser to the front when opening links",
        "links browser focus",
        D,
    ),
    e(
        P::General,
        "general.backup",
        "Back up and restore",
        "backup restore export import encrypted file local workspaces settings new computer",
        DW,
    ),
    e(
        P::General,
        "general.notifications",
        "Notifications",
        "ntfy push topic alerts notify test",
        WA,
    ),
    e(
        P::General,
        "general.sign-in-animation",
        "Sign-in animation",
        "unlock animation login motion",
        W,
    ),
    // Appearance
    e(
        P::Appearance,
        "appearance.skin",
        "Skin",
        "look style theme",
        DW,
    ),
    e(
        P::Appearance,
        "appearance.colour-theme",
        "Colour theme",
        "colours palette dark light nord",
        ALL,
    ),
    e(
        P::Appearance,
        "appearance.system-light",
        "In light mode",
        "match system appearance",
        DW,
    ),
    e(
        P::Appearance,
        "appearance.system-dark",
        "In dark mode",
        "match system appearance",
        DW,
    ),
    e(
        P::Appearance,
        "appearance.accent",
        "Accent colour",
        "highlight colour swatch hex",
        ALL,
    ),
    e(
        P::Appearance,
        "appearance.keep-look",
        "Keep this look on this computer",
        "own look skin per device browser",
        DW,
    ),
    e(
        P::Appearance,
        "appearance.skin-files",
        "Skin files",
        "import export delete custom skin",
        D,
    ),
    e(
        P::Appearance,
        "appearance.ui-font",
        "Interface font",
        "typeface text ui",
        D,
    ),
    e(
        P::Appearance,
        "appearance.ui-size",
        "Interface size",
        "text size zoom ui",
        DW,
    ),
    e(
        P::Appearance,
        "appearance.terminal-theme",
        "Terminal theme",
        "terminal colours scheme",
        ALL,
    ),
    e(
        P::Appearance,
        "appearance.terminal-font",
        "Terminal font",
        "monospace typeface",
        DW,
    ),
    e(
        P::Appearance,
        "appearance.terminal-size",
        "Terminal size",
        "text size zoom font",
        DW,
    ),
    e(
        P::Appearance,
        "appearance.unlock-animation",
        "Unlock animation",
        "login motion skin",
        D,
    ),
    e(
        P::Appearance,
        "appearance.highlighting",
        "Highlighting",
        "output highlight profiles rules colour",
        D,
    ),
    e(
        P::Appearance,
        "appearance.host-stats",
        "Host stats",
        "status bar cpu memory",
        A,
    ),
    // Terminal
    e(
        P::Terminal,
        "terminal.scrollback",
        "Scrollback",
        "history lines buffer",
        W,
    ),
    e(
        P::Terminal,
        "terminal.cursor",
        "Cursor",
        "block bar underline",
        W,
    ),
    e(
        P::Terminal,
        "terminal.blinking-cursor",
        "Blinking cursor",
        "blink cursor",
        W,
    ),
    e(
        P::Terminal,
        "terminal.option-as-meta",
        "Use Option as Meta",
        "alt meta key escape",
        D,
    ),
    e(
        P::Terminal,
        "terminal.scroll-bar",
        "Scroll bar",
        "scrollbar always overlay",
        D,
    ),
    e(
        P::Terminal,
        "terminal.copy-on-select",
        "Copy on select",
        "clipboard selection copy",
        D,
    ),
    e(
        P::Terminal,
        "terminal.right-click-pastes",
        "Right-click pastes",
        "mouse paste context menu",
        D,
    ),
    e(
        P::Terminal,
        "terminal.command-history",
        "Keep command history",
        "history commands remember",
        DW,
    ),
    e(
        P::Terminal,
        "terminal.clear-history",
        "Clear all history",
        "history commands delete forget",
        DW,
    ),
    e(
        P::Terminal,
        "terminal.warn-multiline-paste",
        "Warn before pasting several lines",
        "paste multi-line multiline confirm confirmation warning ask commands",
        D,
    ),
    e(
        P::Terminal,
        "terminal.paste-images",
        "Paste images",
        "paste image upload folder host clipboard",
        ALL,
    ),
    e(
        P::Terminal,
        "terminal.serial-plugged",
        "When a serial adapter is plugged in",
        "usb console cable switch router com port",
        D,
    ),
    e(
        P::Terminal,
        "terminal.close-server-tab",
        "When I close a server tab",
        "close detach end server session tab",
        ALL,
    ),
    e(
        P::Terminal,
        "terminal.timestamp-logs",
        "Timestamp log lines",
        "session logs time",
        D,
    ),
    e(
        P::Terminal,
        "terminal.session-logs",
        "Session logs",
        "log folder show logs",
        D,
    ),
    e(
        P::Terminal,
        "terminal.keyboard",
        "Keyboard",
        "key row extra keys ctrl esc tab pages sudo",
        A,
    ),
    // Dashboard
    e(
        P::Dashboard,
        "dashboard.status-interval",
        "Check up/down every",
        "status interval ping seconds",
        D,
    ),
    e(
        P::Dashboard,
        "dashboard.metrics-interval",
        "Collect metrics every",
        "metrics interval seconds",
        D,
    ),
    e(
        P::Dashboard,
        "dashboard.status-parallel",
        "Up/down checks at once",
        "status parallel concurrency",
        D,
    ),
    e(
        P::Dashboard,
        "dashboard.metrics-parallel",
        "Metrics checks at once",
        "metrics parallel concurrency",
        D,
    ),
    e(
        P::Dashboard,
        "dashboard.host-stats",
        "Host stats in the status bar",
        "status bar cpu memory load",
        DW,
    ),
    // Unlock (phone)
    e(
        P::Unlock,
        "unlock.lock-now",
        "Lock now",
        "lock vault sessions keep running",
        A,
    ),
    e(
        P::Unlock,
        "unlock.auto-lock",
        "Auto-lock",
        "lock after minutes timeout inactivity",
        A,
    ),
    e(
        P::Unlock,
        "unlock.fingerprint",
        "Unlock with fingerprint",
        "biometric fingerprint face",
        A,
    ),
    // Workspaces
    e(
        P::Workspaces,
        "workspaces.list",
        "Workspaces",
        "workspace list local synced add remove rename move copy",
        ALL,
    ),
    e(
        P::Workspaces,
        "workspaces.account",
        "Account",
        "email user name server sign in status",
        ALL,
    ),
    e(
        P::Workspaces,
        "workspaces.sync",
        "Sync",
        "sync now conflicts",
        DW,
    ),
    e(
        P::Workspaces,
        "workspaces.two-factor",
        "Two-factor sign-in",
        "2fa totp authenticator code",
        DW,
    ),
    e(
        P::Workspaces,
        "workspaces.master-password",
        "Master password",
        "change password vault recovery key",
        DW,
    ),
    e(
        P::Workspaces,
        "workspaces.sign-out",
        "Sign out",
        "log out remove from this computer",
        DW,
    ),
    e(
        P::Workspaces,
        "workspaces.link-phone",
        "Link a phone",
        "qr code scan android pair",
        W,
    ),
    // Host defaults rows come from host_editor, see `search`.
    // Networks
    e(
        P::Networks,
        "networks.list",
        "Networks",
        "wireguard vpn tunnel peers qr conf",
        DA,
    ),
    // Backups
    e(
        P::Backups,
        "backups.destinations",
        "Backup destinations",
        "sftp smb folder where backups saved",
        DW,
    ),
    // Security
    local(
        P::Security,
        "security.lock-after",
        "Lock the vault after",
        "auto lock minutes inactivity timeout",
        DW,
    ),
    local(
        P::Security,
        "security.lock-on-sleep",
        "Lock when the computer sleeps",
        "sleep lid lock",
        D,
    ),
    local(
        P::Security,
        "security.touch-id",
        "Unlock with Touch ID",
        "biometric fingerprint keychain",
        D,
    ),
    e(
        P::Security,
        "security.master-password",
        "Master password",
        "change password vault recovery key",
        D,
    ),
    e(
        P::Security,
        "security.lock-now",
        "Lock now",
        "lock vault shortcut",
        D,
    ),
    local(
        P::Security,
        "security.lock-inactivity",
        "Lock after inactivity",
        "browser lock background timeout",
        W,
    ),
    // Servers (phone)
    e(
        P::Servers,
        "servers.list",
        "Servers",
        "link server sync scan qr signed in",
        A,
    ),
    // Credentials (phone)
    e(
        P::Credentials,
        "credentials.list",
        "Credentials",
        "passwords keys ssh share hosts",
        A,
    ),
    // Users & invites
    e(
        P::UsersInvites,
        "users.users",
        "Users",
        "accounts members admin remove",
        DW,
    ),
    e(
        P::UsersInvites,
        "users.invites",
        "Invites",
        "invite link create register",
        DW,
    ),
    e(
        P::UsersInvites,
        "users.register",
        "Allow new users to register",
        "signup registration",
        DW,
    ),
    e(
        P::UsersInvites,
        "users.require-2fa",
        "Require two-factor for everyone",
        "2fa mandatory",
        DW,
    ),
    e(
        P::UsersInvites,
        "users.remember-me",
        "\u{201c}Remember me\u{201d} lasts at most",
        "sign in session lifetime days",
        DW,
    ),
    e(
        P::UsersInvites,
        "users.signin-animation",
        "Default sign-in animation",
        "login motion",
        DW,
    ),
    e(
        P::UsersInvites,
        "users.recovery",
        "Recovery",
        "recover account reset password key",
        DW,
    ),
    // Push notifications
    e(
        P::Features,
        "features.push",
        "Push with ntfy",
        "push notifications ntfy server topic token",
        DW,
    ),
    // Activity & limits
    e(
        P::ServerSessions,
        "sessions.activity",
        "Activity",
        "log audit events tunnels approvals rules",
        DW,
    ),
    e(
        P::ServerSessions,
        "sessions.limits",
        "Limits",
        "sessions open per person idle hours tmux",
        DW,
    ),
    e(
        P::ServerSessions,
        "sessions.run-history",
        "Keep run history for",
        "runs history retention days",
        DW,
    ),
    // Server & updates
    e(
        P::ServerUpdates,
        "server.info",
        "Server information",
        "version info address",
        DW,
    ),
    e(
        P::ServerUpdates,
        "server.backups",
        "Server backups",
        "backup now where and when kept backup key",
        DW,
    ),
    e(
        P::ServerUpdates,
        "server.updates",
        "Server updates",
        "update upgrade version",
        DW,
    ),
    // About
    e(
        P::About,
        "about.version",
        "Version",
        "copy platform build",
        ALL,
    ),
    e(
        P::About,
        "about.star",
        "Star on GitHub",
        "github star repository",
        ALL,
    ),
    e(
        P::About,
        "about.report",
        "Report a problem",
        "bug issue github report",
        ALL,
    ),
    e(
        P::About,
        "about.feature",
        "Suggest a feature",
        "idea request github",
        ALL,
    ),
    e(
        P::About,
        "about.links",
        "Source code, release notes and licences",
        "source documentation licenses licences links",
        ALL,
    ),
    e(
        P::About,
        "about.colour-themes",
        "Colour themes",
        "credits licences authors palettes",
        ALL,
    ),
];

/// How many index rows `client` has, Host defaults included (for tests and
/// "N settings" counts).
pub fn index_len(client: Client) -> usize {
    INDEX.iter().filter(|r| r.clients.contains(&client)).count() + host_default_hits(client).len()
}

/// Every searchable row for `client`: (page, row key, label), Host defaults
/// rows included. No admin filtering; see [`search`].
pub fn rows_for(client: Client) -> Vec<SearchHit> {
    let mut out: Vec<SearchHit> = INDEX
        .iter()
        .filter(|r| r.clients.contains(&client))
        .map(hit)
        .collect();
    out.extend(host_default_hits(client));
    out
}

fn hit(r: &Entry) -> SearchHit {
    SearchHit {
        page: r.page,
        row_key: r.key.to_string(),
        label: r.label.to_string(),
        note: r.device_only.then_some(DEVICE_ONLY_NOTE),
    }
}

fn row_slug(id: RowId) -> String {
    format!("host-defaults.{}", format!("{id:?}").to_lowercase())
}

fn host_default_hits(client: Client) -> Vec<SearchHit> {
    if !SettingsPage::HostDefaults.on(client) {
        return Vec::new();
    }
    host_defaults_sections()
        .into_iter()
        .flat_map(|(_, ids)| ids)
        .filter(|id| client == Client::Desktop || !host_editor::serial_only(*id))
        .filter_map(|id| host_editor::rows().iter().find(|r| r.id == id))
        .map(|r| SearchHit {
            page: SettingsPage::HostDefaults,
            row_key: row_slug(r.id),
            label: r.label.to_string(),
            note: None,
        })
        .collect()
}

/// The rows matching `query` (every word of it, in the label, the keywords
/// or the page name), label matches first, for the pages `client` shows this
/// user. A blank query matches nothing: the page is shown instead.
pub fn search(query: &str, is_admin: bool, client: Client) -> Vec<SearchHit> {
    search_with(query, is_admin, true, client)
}

/// [`search`] when the server may not be there: with `has_server` false the
/// admin pages never match, even for an admin.
pub fn search_with(
    query: &str,
    is_admin: bool,
    has_server: bool,
    client: Client,
) -> Vec<SearchHit> {
    let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u8, SearchHit)> = Vec::new();
    let mut consider = |hit: SearchHit, keywords: &str| {
        if !available(hit.page, is_admin, has_server, client) {
            return;
        }
        let label = hit.label.to_lowercase();
        let hay = format!(
            "{label} {} {}",
            keywords.to_lowercase(),
            hit.page.label().to_lowercase()
        );
        if words.iter().all(|w| hay.contains(w.as_str())) {
            let rank = if words.iter().all(|w| label.contains(w.as_str())) {
                0
            } else {
                1
            };
            scored.push((rank, hit));
        }
    };
    for r in INDEX.iter().filter(|r| r.clients.contains(&client)) {
        consider(hit(r), r.keywords);
    }
    for h in host_default_hits(client) {
        let id_help = host_editor::rows()
            .iter()
            .find(|r| row_slug(r.id) == h.row_key)
            .map_or("", |r| r.help);
        consider(h, id_help);
    }
    scored.sort_by_key(|(rank, _)| *rank);
    scored.into_iter().map(|(_, h)| h).collect()
}

const WA: &[Client] = &[Client::Web, Client::Android];
