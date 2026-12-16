// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::about_app::*;
use opnterm_core::host_editor;
use opnterm_core::ids::*;
use opnterm_core::inherit::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::settings_nav::*;

const CLIENTS: [Client; 3] = [Client::Desktop, Client::Web, Client::Android];

fn pages_of(client: Client, admin: bool, server: bool) -> Vec<SettingsPage> {
    nav(admin, server, client)
        .into_iter()
        .flat_map(|(_, p)| p)
        .collect()
}

fn first_page(q: &str, client: Client) -> Option<SettingsPage> {
    search(q, true, client).first().map(|h| h.page)
}

#[test]
fn group_copy_is_verbatim() {
    assert_eq!(
        SettingsGroup::ThisDevice.label(Client::Desktop),
        "This device"
    );
    assert_eq!(
        SettingsGroup::ThisDevice.label(Client::Android),
        "This phone"
    );
    assert_eq!(SettingsGroup::Synced.label(Client::Web), "Synced");
    assert_eq!(
        SettingsGroup::ServerAdmin.label(Client::Web),
        "Server \u{b7} admin"
    );
    assert_eq!(
        SettingsGroup::ThisDevice.help(),
        "Only here. Each device keeps its own."
    );
    assert_eq!(SettingsGroup::Synced.help(), "Same on every device.");
    assert_eq!(SettingsGroup::ServerAdmin.help(), "Your OpnTerm server.");
    assert_eq!(SettingsGroup::ThisDevice.tag(), "This device only");
    assert_eq!(SettingsGroup::Synced.tag(), "Synced to all devices");
    assert_eq!(
        SettingsGroup::ServerAdmin.tag(),
        "Applies to everyone on this server"
    );
    assert_eq!(SettingsPage::UsersInvites.label(), "Users & invites");
    assert_eq!(SettingsPage::ServerUpdates.label(), "Server & updates");
    assert_eq!(
        SettingsPage::Terminal.label_for(Client::Android),
        "Terminal & keyboard"
    );
    assert_eq!(
        SettingsPage::Terminal.label_for(Client::Desktop),
        "Terminal"
    );
    assert_eq!(SettingsPage::About.tag(), None);
    assert_eq!(SettingsPage::Security.tag(), Some("Synced to all devices"));
}

#[test]
fn page_lists_per_client() {
    use SettingsPage::*;
    assert_eq!(
        pages_of(Client::Desktop, true, true),
        [
            General,
            Appearance,
            Terminal,
            Dashboard,
            Workspaces,
            HostDefaults,
            Networks,
            Backups,
            Security,
            UsersInvites,
            Features,
            ServerSessions,
            ServerUpdates
        ]
    );
    assert_eq!(
        pages_of(Client::Web, true, true),
        [
            General,
            Appearance,
            Terminal,
            Dashboard,
            Workspaces,
            HostDefaults,
            Backups,
            Security,
            UsersInvites,
            Features,
            ServerSessions,
            ServerUpdates
        ]
    );
    assert_eq!(
        pages_of(Client::Android, true, true),
        [
            General,
            Appearance,
            Terminal,
            Unlock,
            Workspaces,
            HostDefaults,
            Networks,
            Servers,
            Credentials
        ]
    );
    for c in CLIENTS {
        assert!(!SettingsGroup::ThisDevice.label(c).is_empty());
    }
}

#[test]
fn admin_pages_hidden_for_non_admins_and_without_a_server() {
    for c in CLIENTS {
        for (admin, server) in [(false, true), (true, false), (false, false)] {
            assert!(
                nav(admin, server, c)
                    .iter()
                    .all(|(g, _)| *g != SettingsGroup::ServerAdmin),
                "{c:?} admin={admin} server={server}"
            );
            for p in SettingsPage::ALL.into_iter().filter(|p| p.admin_only()) {
                assert!(!available(p, admin, server, c));
                assert_eq!(resolve_page(p, admin, server, c), SettingsPage::General);
            }
        }
    }
    assert!(
        nav(true, true, Client::Desktop)
            .iter()
            .any(|(g, _)| *g == SettingsGroup::ServerAdmin)
    );
    assert!(search("invite", false, Client::Web).is_empty());
    assert!(search_with("invite", true, false, Client::Web).is_empty());
    assert!(!search("invite", true, Client::Web).is_empty());
    assert_eq!(
        resolve_page(SettingsPage::Features, true, true, Client::Web),
        SettingsPage::Features
    );
    assert_eq!(
        resolve_page(SettingsPage::Credentials, true, true, Client::Desktop),
        SettingsPage::General
    );
}

#[test]
fn search_finds_rows_by_label_and_keyword() {
    assert_eq!(
        first_page("touch id", Client::Desktop),
        Some(SettingsPage::Security)
    );
    assert_eq!(
        first_page("scrollback", Client::Web),
        Some(SettingsPage::Terminal)
    );
    assert_eq!(
        first_page("ntfy", Client::Android),
        Some(SettingsPage::General)
    );
    assert_eq!(
        first_page("KEEPALIVE", Client::Desktop),
        Some(SettingsPage::HostDefaults)
    );
    assert_eq!(
        first_page("sudo", Client::Android),
        Some(SettingsPage::HostDefaults)
    );
    assert!(search("", true, Client::Desktop).is_empty());
    assert!(search("zzzz-no-such", true, Client::Desktop).is_empty());
    // Label hits come before keyword hits.
    let hits = search("lock", true, Client::Desktop);
    assert!(hits[0].label.to_lowercase().contains("lock"));
    // A synced page's local-only row says so.
    let h = &search("lock the vault after", true, Client::Desktop)[0];
    assert_eq!(
        (h.page, h.note),
        (SettingsPage::Security, Some("This device only"))
    );
    // Phone-only pages are not found on the desktop.
    assert_eq!(
        first_page("fingerprint", Client::Desktop).map(|p| p != SettingsPage::Unlock),
        Some(true)
    );
    assert_eq!(
        first_page("fingerprint", Client::Android),
        Some(SettingsPage::Unlock)
    );
}

#[test]
fn every_row_of_the_plan_table_maps_to_a_page() {
    use SettingsPage::*;
    // (client, a row it has today, the page the plan puts it on)
    let table: &[(Client, &str, SettingsPage)] = &[
        // Desktop General, web General
        (Client::Desktop, "On start, open", General),
        (Client::Desktop, "Plain wording", General),
        (Client::Desktop, "Check for updates at launch", General),
        (Client::Web, "Plain wording", General),
        (Client::Web, "Back up and restore", General),
        // Notifications
        (
            Client::Desktop,
            "Show notifications from the server",
            General,
        ),
        (Client::Web, "Notifications", General),
        (Client::Android, "Notifications", General),
        // Appearance
        (Client::Desktop, "Colour theme", Appearance),
        (Client::Desktop, "Skin", Appearance),
        (Client::Web, "Accent colour", Appearance),
        (Client::Android, "Terminal theme", Appearance),
        (Client::Android, "Colour theme", Appearance),
        // Terminal
        (Client::Desktop, "Copy on select", Terminal),
        (Client::Desktop, "Paste images", Terminal),
        (Client::Web, "Blinking cursor", Terminal),
        (Client::Android, "Keyboard", Terminal),
        (Client::Android, "Paste images", Terminal),
        (Client::Android, "When I close a server tab", Terminal),
        // Dashboard
        (Client::Desktop, "Check up/down every", Dashboard),
        (Client::Web, "Host stats in the status bar", Dashboard),
        (Client::Android, "Host stats", Appearance),
        // Phone Security -> Unlock
        (Client::Android, "Lock now", Unlock),
        (Client::Android, "Auto-lock", Unlock),
        (Client::Android, "Unlock with fingerprint", Unlock),
        // Workspaces
        (Client::Desktop, "Workspaces", Workspaces),
        (Client::Desktop, "Two-factor sign-in", Workspaces),
        (Client::Desktop, "Sign out", Workspaces),
        (Client::Web, "Master password", Workspaces),
        (Client::Web, "Account", Workspaces),
        (Client::Android, "Workspaces", Workspaces),
        // Host defaults (from the host editor)
        (Client::Desktop, "Scrollback", HostDefaults),
        (Client::Web, "Sign in as", HostDefaults),
        (Client::Android, "Jump hosts", HostDefaults),
        // Networks, Backups, Security
        (Client::Desktop, "Networks", Networks),
        (Client::Android, "Networks", Networks),
        (Client::Desktop, "Backup destinations", Backups),
        (Client::Web, "Backup destinations", Backups),
        (Client::Desktop, "Lock the vault after", Security),
        (Client::Desktop, "Unlock with Touch ID", Security),
        (Client::Web, "Lock after inactivity", Security),
        // Phone Servers, Credentials
        (Client::Android, "Servers", Servers),
        (Client::Android, "Credentials", Credentials),
        // Admin
        (Client::Web, "Users", UsersInvites),
        (Client::Web, "Invites", UsersInvites),
        (Client::Web, "Recovery", UsersInvites),
        (Client::Desktop, "Allow new users to register", UsersInvites),
        (Client::Web, "Browser terminals", Features),
        (Client::Web, "Push with ntfy", Features),
        (Client::Web, "Activity", ServerSessions),
        (Client::Desktop, "Server sessions", ServerSessions),
        (Client::Web, "Server information", ServerUpdates),
        (Client::Web, "Server backups", ServerUpdates),
        (Client::Web, "Server updates", ServerUpdates),
        // About
        (Client::Desktop, "Colour themes", About),
        (Client::Android, "Colour themes", About),
        (Client::Desktop, "Version", About),
        (Client::Android, "Check for updates", General),
        (Client::Desktop, "Check now", General),
    ];
    for (client, label, page) in table {
        let hits = search(label, true, *client);
        assert!(
            hits.iter()
                .any(|h| h.page == *page && h.label.eq_ignore_ascii_case(label)),
            "{client:?} {label:?} should be on {page:?}, got {:?}",
            hits.iter()
                .map(|h| (h.page, h.label.clone()))
                .collect::<Vec<_>>()
        );
        assert!(
            available(*page, true, true, *client),
            "{client:?} has no {page:?}"
        );
    }
    // Every page a client lists has at least one row.
    for c in CLIENTS {
        let rows = rows_for(c);
        for p in SettingsPage::ALL
            .into_iter()
            .filter(|p| available(*p, true, true, c))
        {
            assert!(rows.iter().any(|r| r.page == p), "{c:?} {p:?} has no rows");
        }
        assert!(rows.iter().all(|r| available(r.page, true, true, c)));
        assert_eq!(rows.len(), index_len(c));
    }
}

#[test]
fn row_keys_are_unique_per_client() {
    for c in CLIENTS {
        let mut keys: Vec<String> = rows_for(c).into_iter().map(|r| r.row_key).collect();
        let n = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), n, "{c:?}");
    }
}

#[test]
fn page_keys_round_trip() {
    for p in SettingsPage::ALL {
        assert_eq!(SettingsPage::from_key(p.key()), Some(p));
    }
    assert_eq!(SettingsPage::from_key("nope"), None);
}

#[test]
fn host_defaults_sections_are_the_inheriting_rows() {
    let s = host_defaults_sections();
    let names: Vec<&str> = s.iter().map(|(n, _)| *n).collect();
    assert_eq!(
        names,
        [
            "Connection",
            "Terminal",
            "Monitoring",
            "Routing",
            "Security"
        ]
    );
    let ids: Vec<_> = s.iter().flat_map(|(_, r)| r.iter().copied()).collect();
    assert!(!ids.is_empty());
    // Every row that inherits is in one of the five sections: none is lost.
    let inheriting = host_editor::rows()
        .iter()
        .filter(|r| r.field.is_some())
        .count();
    assert_eq!(ids.len(), inheriting);
    for (_, rows) in &s {
        assert!(!rows.is_empty());
    }
}

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Home".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn host(w: &Workspace) -> Host {
    Host {
        id: HostId::new(),
        workspace: w.id,
        folder: None,
        name: "h".into(),
        protocol: Protocol::Ssh,
        address: "h.example".into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

#[test]
fn host_defaults_show_as_from_host_defaults() {
    let mut w = ws();
    let mut h = host(&w);
    // Before any default is set the app's value shows.
    let eff = resolve(&h, &[], &w, &[]);
    assert_eq!(eff.scrollback.source, Source::App);
    assert_eq!(
        host_editor::from_text(&eff.scrollback.source, &[]),
        "from app default"
    );
    // A workspace default shows on the host as "from Host defaults".
    w.defaults.scrollback = Inheritable::Value(4000);
    let eff = resolve(&h, &[], &w, &[]);
    assert_eq!(
        (eff.scrollback.value, eff.scrollback.source),
        (4000, Source::Workspace)
    );
    assert_eq!(
        host_editor::from_text(&eff.scrollback.source, &[]),
        "from Host defaults"
    );
    // The host's own value wins; "Use inherited" goes back to Host defaults.
    h.settings.scrollback = Inheritable::Value(100);
    assert_eq!(resolve(&h, &[], &w, &[]).scrollback.source, Source::Host);
    h.settings.scrollback = Inheritable::Inherit;
    assert_eq!(
        resolve(&h, &[], &w, &[]).scrollback.source,
        Source::Workspace
    );
    // Saving Host defaults with no change leaves the record as it was.
    let before = serde_json::to_string(&w.defaults).unwrap();
    let again: HostSettings = serde_json::from_str(&before).unwrap();
    assert_eq!(serde_json::to_string(&again).unwrap(), before);
}

fn keys(url: &str) -> Vec<String> {
    let (base, q) = url.split_once('?').unwrap();
    assert_eq!(base, "https://github.com/Stevy2191/OpnTerm/issues/new");
    q.split('&')
        .map(|kv| kv.split_once('=').unwrap().0.to_string())
        .collect()
}

#[test]
fn issue_url_has_exactly_four_keys_and_encodes() {
    let u = issue_url(IssueKind::Bug, "0.5.0", "macOS, Apple silicon", "Desktop");
    assert_eq!(keys(&u), ["template", "version", "platform", "app"]);
    assert_eq!(
        u,
        "https://github.com/Stevy2191/OpnTerm/issues/new?template=bug.yml&version=0.5.0&platform=macOS%2C%20Apple%20silicon&app=Desktop"
    );
    let f = issue_url(
        IssueKind::Feature,
        "0.5.0-rc.1",
        "Android 15, Pixel 8",
        "Android",
    );
    assert!(f.contains("template=feature.yml&"));
    assert_eq!(keys(&f), ["template", "version", "platform", "app"]);
    // Nothing a value holds can add a key or break out.
    let evil = issue_url(IssueKind::Bug, "1&x=2", "a b#c?d=e\u{e9}", "W&app=x");
    assert_eq!(keys(&evil), ["template", "version", "platform", "app"]);
    assert!(!evil.contains(' ') && !evil.contains('#') && evil.is_ascii());
    assert!(evil.contains("%C3%A9"));
}

#[test]
fn platform_labels() {
    assert_eq!(
        desktop_platform_label("macos", "aarch64"),
        "macOS, Apple silicon"
    );
    assert_eq!(desktop_platform_label("macos", "x86_64"), "macOS, Intel");
    assert_eq!(desktop_platform_label("linux", "x86_64"), "Linux, x86_64");
    assert_eq!(desktop_platform_label("windows", "x86_64"), "Windows");
    assert_eq!(
        android_platform_label("15", "Pixel 8"),
        "Android 15, Pixel 8"
    );
    assert_eq!(android_platform_label("", ""), "Android");
    assert_eq!(web_platform_label("Firefox"), "Firefox");
    assert_eq!(web_platform_label(" "), "Browser");
    assert_eq!(
        browser_family("Mozilla/5.0 (X11; Linux) Gecko/20100101 Firefox/130.0"),
        "Firefox"
    );
    assert_eq!(
        browser_family("Mozilla/5.0 Chrome/120 Safari/537.36 Edg/120"),
        "Edge"
    );
    assert_eq!(
        browser_family("Mozilla/5.0 Chrome/120 Safari/537.36"),
        "Chrome"
    );
    assert_eq!(
        browser_family("Mozilla/5.0 Version/17 Safari/605.1.15"),
        "Safari"
    );
    assert!(!platform_label().is_empty());
    assert_eq!(Client::Android.app_label(), "Android");
}

#[test]
fn issue_templates_have_the_prefill_ids() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.github/ISSUE_TEMPLATE");
    for f in ["bug.yml", "feature.yml"] {
        let t = std::fs::read_to_string(format!("{dir}/{f}")).unwrap();
        for id in ["version", "platform", "app"] {
            assert!(t.contains(&format!("    id: {id}\n")), "{f} lacks {id}");
        }
    }
    let cfg = std::fs::read_to_string(format!("{dir}/config.yml")).unwrap();
    assert!(cfg.contains("blank_issues_enabled: true"));
    assert_eq!(source_links().len(), 4);
}
