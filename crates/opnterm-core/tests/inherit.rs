// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::ids::*;
use opnterm_core::inherit::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Home".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn folder(w: &Workspace, name: &str, parent: Option<FolderId>) -> Folder {
    Folder {
        id: FolderId::new(),
        workspace: w.id,
        parent,
        name: name.into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    }
}

fn host(w: &Workspace, folder: Option<FolderId>) -> Host {
    Host {
        id: HostId::new(),
        workspace: w.id,
        folder,
        name: "h".into(),
        protocol: Protocol::Ssh,
        address: "h.example".into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn cred(w: &Workspace, name: &str, kind: CredentialKind) -> Credential {
    Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: w.id,
        name: name.into(),
        username: "root".into(),
        domain: None,
        kind,
    }
}

#[test]
fn host_value_wins() {
    let w = ws();
    let mut f = folder(&w, "Network", None);
    f.defaults.scrollback = Inheritable::Value(2000);
    let mut h = host(&w, Some(f.id));
    h.settings.scrollback = Inheritable::Value(500);
    let e = resolve(&h, &[&f], &w, &[]);
    assert_eq!(e.scrollback.value, 500);
    assert_eq!(e.scrollback.source, Source::Host);
}

#[test]
fn nearest_folder_wins() {
    let w = ws();
    let mut network = folder(&w, "Network", None);
    network.defaults.keepalive_secs = Inheritable::Value(60);
    network.defaults.font_size = Inheritable::Value(15.0);
    let mut legacy = folder(&w, "Legacy", Some(network.id));
    legacy.defaults.keepalive_secs = Inheritable::Value(10);
    let h = host(&w, Some(legacy.id));
    let folders = vec![network.clone(), legacy.clone()];
    let chain = folder_chain(&folders, h.folder);
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[0].id, legacy.id);
    let e = resolve(&h, &chain, &w, &[]);
    assert_eq!(e.keepalive_secs.value, 10);
    assert_eq!(e.keepalive_secs.source, Source::Folder(legacy.id));
    assert_eq!(e.font_size.value, 15.0);
    assert_eq!(e.font_size.source, Source::Folder(network.id));
}

#[test]
fn falls_to_workspace_then_app() {
    let mut w = ws();
    w.defaults.route = Inheritable::Value(Route::ViaServer);
    let h = host(&w, None);
    let e = resolve(&h, &[], &w, &[]);
    assert_eq!(e.route.value, Route::ViaServer);
    assert_eq!(e.route.source, Source::Workspace);
    assert_eq!(e.scrollback.value, 10_000);
    assert_eq!(e.scrollback.source, Source::App);
    assert_eq!(e.keepalive_secs.value, 30);
    assert_eq!(e.device_profile.value, DeviceProfile::Auto);
    assert!(!e.log_session.value);
    assert_eq!(e.algorithms.value, AlgorithmPolicy::modern());
    assert_eq!(e.credential.value, ResolvedCredential::AskEveryTime);
    assert_eq!(e.credential.source, Source::App);
}

#[test]
fn saved_credential_resolves_by_id() {
    let w = ws();
    let c = cred(
        &w,
        "key",
        CredentialKind::VaultPassword {
            password: "pw".into(),
        },
    );
    let mut f = folder(&w, "Network", None);
    f.defaults.credential = CredentialChoice::Saved(c.id);
    let h = host(&w, Some(f.id));
    let e = resolve(&h, &[&f], &w, std::slice::from_ref(&c));
    assert_eq!(e.credential.value, ResolvedCredential::Saved(c));
    assert_eq!(e.credential.source, Source::Folder(f.id));
}

#[test]
fn own_credential_resolves() {
    let w = ws();
    let c = cred(
        &w,
        "own",
        CredentialKind::Agent {
            socket: None,
            key_hint: None,
        },
    );
    let mut h = host(&w, None);
    h.settings.credential = CredentialChoice::Own(Box::new(c.clone()));
    let e = resolve(&h, &[], &w, &[]);
    assert_eq!(e.credential.value, ResolvedCredential::Own(c));
    assert_eq!(e.credential.source, Source::Host);
}

#[test]
fn missing_saved_credential_reported() {
    let w = ws();
    let id = CredentialId::new();
    let mut h = host(&w, None);
    h.settings.credential = CredentialChoice::Saved(id);
    let e = resolve(&h, &[], &w, &[]);
    assert_eq!(e.credential.value, ResolvedCredential::MissingSaved(id));
    assert_eq!(e.credential.source, Source::Host);
}

#[test]
fn ask_every_time_kind_resolves_to_ask() {
    let w = ws();
    // App default (Own, AskEveryTime kind).
    let e = resolve(&host(&w, None), &[], &w, &[]);
    assert_eq!(e.credential.value, ResolvedCredential::AskEveryTime);
    // Saved credential whose kind is AskEveryTime.
    let c = cred(&w, "ask", CredentialKind::AskEveryTime);
    let mut h = host(&w, None);
    h.settings.credential = CredentialChoice::Saved(c.id);
    let e = resolve(&h, &[], &w, std::slice::from_ref(&c));
    assert_eq!(e.credential.value, ResolvedCredential::AskEveryTime);
    assert_eq!(e.credential.source, Source::Host);
    // Own credential whose kind is AskEveryTime.
    h.settings.credential = CredentialChoice::Own(Box::new(c));
    let e = resolve(&h, &[], &w, &[]);
    assert_eq!(e.credential.value, ResolvedCredential::AskEveryTime);
}

#[test]
fn source_label_texts() {
    let w = ws();
    let f = folder(&w, "Network", None);
    let folders = vec![f.clone()];
    assert_eq!(source_label(&Source::Host, &folders), "Set on this host");
    assert_eq!(
        source_label(&Source::Folder(f.id), &folders),
        "From folder “Network”"
    );
    assert_eq!(
        source_label(&Source::Workspace, &folders),
        "From workspace defaults"
    );
    assert_eq!(source_label(&Source::App, &folders), "App default");
}

#[test]
fn clear_override_makes_host_inherit() {
    let w = ws();
    let mut h = host(&w, None);
    h.settings = HostSettings::app_defaults();
    for field in [
        InheritField::Credential,
        InheritField::DeviceProfile,
        InheritField::Route,
        InheritField::Algorithms,
        InheritField::Keepalive,
        InheritField::Scrollback,
        InheritField::FontSize,
        InheritField::LogSession,
        InheritField::Tmux,
        InheritField::SudoAutofill,
        InheritField::Metrics,
        InheritField::JumpHost,
        InheritField::ProxyCommand,
        InheritField::ServerSessions,
        InheritField::Network,
        InheritField::IgnoreMounts,
        InheritField::KeepaliveMaxMisses,
        InheritField::AgentForwarding,
        InheritField::UseAgent,
        InheritField::CommandHistory,
        InheritField::OnDrop,
        InheritField::OnExit,
        InheritField::StartupSnippet,
        InheritField::SuAutofill,
        InheritField::StatusCheckSecs,
        InheritField::MainMount,
        InheritField::ContainerAlerts,
        InheritField::JobAlerts,
    ] {
        clear_override(&mut h, field);
    }
    // The host-only lists are not inheritable: they have no field, so clear them by hand.
    h.settings.env.clear();
    h.settings.quick_actions.clear();
    h.settings.watch_paths.clear();
    assert_eq!(h.settings, HostSettings::default());
}

#[test]
fn folder_cycle_does_not_loop() {
    let w = ws();
    let mut a = folder(&w, "A", None);
    let b = folder(&w, "B", Some(a.id));
    a.parent = Some(b.id);
    let folders = vec![a.clone(), b.clone()];
    let chain = folder_chain(&folders, Some(a.id));
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[0].id, a.id);
    assert_eq!(chain[1].id, b.id);
    assert!(folder_chain(&folders, None).is_empty());
}

#[test]
fn settings_saved_before_tmux_load_and_inherit() {
    let mut v = serde_json::to_value(HostSettings::default()).unwrap();
    v.as_object_mut().unwrap().remove("tmux");
    let s: HostSettings = serde_json::from_value(v).unwrap();
    assert_eq!(s.tmux, Inheritable::Inherit);
    assert_eq!(HostSettings::app_defaults().tmux, Inheritable::Value(false));
}

#[test]
fn server_sessions_are_off_unless_set_and_folders_pass_them_down() {
    let mut v = serde_json::to_value(HostSettings::default()).unwrap();
    v.as_object_mut().unwrap().remove("server_sessions");
    let s: HostSettings = serde_json::from_value(v).unwrap();
    assert_eq!(s.server_sessions, Inheritable::Inherit);

    let w = ws();
    let h = host(&w, None);
    let e = resolve(&h, &[], &w, &[]);
    assert_eq!(e.server_sessions.value, ServerSessions::Off);
    assert_eq!(e.server_sessions.source, Source::App);

    let mut f = folder(&w, "Lab", None);
    f.defaults.server_sessions = Inheritable::Value(ServerSessions::PerSession);
    let h = host(&w, Some(f.id));
    let e = resolve(&h, &[&f], &w, &[]);
    assert_eq!(e.server_sessions.value, ServerSessions::PerSession);
    assert_eq!(e.server_sessions.source, Source::Folder(f.id));
}

#[test]
fn turning_server_sessions_up_asks_and_turning_down_does_not() {
    use opnterm_core::model::ServerSessions::{Off, PerSession, Stored};
    assert!(PerSession.hands_over_more(Off));
    assert!(Stored.hands_over_more(PerSession));
    assert!(!Off.hands_over_more(Stored));
    assert!(!PerSession.hands_over_more(PerSession));
    assert!(Off.confirmation(false).is_none());
    let (title, body, _) = Stored.confirmation(true).unwrap();
    assert!(title.contains("hosts in this folder") && body.contains("compromised"));
    assert_eq!(Off.badge(), None);
    assert_eq!(PerSession.badge(), Some("Server"));
}

fn with_sudo(mut f: Folder, pw: &str) -> Folder {
    f.defaults.about.sudo_password = Some(opnterm_core::secret::Secret::from(pw));
    f
}

fn sudo(h: &Host, folders: &[Folder]) -> Option<String> {
    sudo_password_in(h, folders).map(|s| s.expose().to_string())
}

#[test]
fn sudo_password_nearest_folder_beats_outer() {
    let w = ws();
    let outer = with_sudo(folder(&w, "outer", None), "outer");
    let inner = with_sudo(folder(&w, "inner", Some(outer.id)), "inner");
    let h = host(&w, Some(inner.id));
    assert_eq!(sudo(&h, &[outer, inner]).as_deref(), Some("inner"));
}

#[test]
fn sudo_password_host_beats_both() {
    let w = ws();
    let outer = with_sudo(folder(&w, "outer", None), "outer");
    let inner = with_sudo(folder(&w, "inner", Some(outer.id)), "inner");
    let mut h = host(&w, Some(inner.id));
    h.settings.about.sudo_password = Some(opnterm_core::secret::Secret::from("own"));
    assert_eq!(sudo(&h, &[outer, inner]).as_deref(), Some("own"));
}

#[test]
fn sudo_password_outer_folder_passes_down() {
    let w = ws();
    let outer = with_sudo(folder(&w, "outer", None), "outer");
    let inner = folder(&w, "inner", Some(outer.id));
    let h = host(&w, Some(inner.id));
    assert_eq!(sudo(&h, &[outer, inner]).as_deref(), Some("outer"));
    assert_eq!(sudo(&host(&w, None), &[]), None);
}

#[test]
fn ignore_mounts_inherit_host_folder_defaults() {
    let w = ws();
    let mut f = folder(&w, "Routers", None);
    let h = host(&w, Some(f.id));
    let defaults = HostSettings {
        ignore_mounts: Inheritable::Value(vec!["/boot".into()]),
        ..HostSettings::default()
    };
    // Everything inherits: the defaults.
    assert_eq!(
        ignore_mounts(&h, std::slice::from_ref(&f), &defaults),
        ["/boot"]
    );
    // The folder wins over the defaults.
    f.defaults.ignore_mounts = Inheritable::Value(vec!["/rom".into()]);
    assert_eq!(
        ignore_mounts(&h, std::slice::from_ref(&f), &defaults),
        ["/rom"]
    );
    // The host wins over both, and an empty list means none.
    let mut own = h.clone();
    own.settings.ignore_mounts = Inheritable::Value(Vec::new());
    assert!(ignore_mounts(&own, std::slice::from_ref(&f), &defaults).is_empty());
    // Nothing set anywhere: none.
    assert!(ignore_mounts(&h, &[], &HostSettings::default()).is_empty());
}

#[test]
fn metrics_on_follows_host_then_folders() {
    let w = ws();
    let mut f = folder(&w, "Routers", None);
    let mut h = host(&w, Some(f.id));
    assert!(
        metrics_on(&h, std::slice::from_ref(&f)),
        "app default is on"
    );
    f.defaults.metrics = Inheritable::Value(false);
    assert!(!metrics_on(&h, std::slice::from_ref(&f)));
    h.settings.metrics = Inheritable::Value(true);
    assert!(metrics_on(&h, std::slice::from_ref(&f)));
}

#[test]
fn ignore_mounts_round_trips_and_old_records_inherit() {
    let s = HostSettings {
        ignore_mounts: Inheritable::Value(vec!["/rom".into(), "squashfs".into()]),
        ..HostSettings::default()
    };
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(
        serde_json::from_value::<HostSettings>(json.clone()).unwrap(),
        s
    );
    // A record written before the field existed reads as Inherit.
    let mut old = json;
    old.as_object_mut()
        .unwrap()
        .remove("ignore_mounts")
        .unwrap();
    let back: HostSettings = serde_json::from_value(old).unwrap();
    assert_eq!(back.ignore_mounts, Inheritable::Inherit);
}

/// A settings value with every new field set to its "A"/"B"/"C" variant.
macro_rules! layer_table {
    ($(($name:literal, $field:ident, $a:expr, $b:expr, $c:expr)),* $(,)?) => {
        #[test]
        fn new_fields_inherit_folder_then_defaults() {
            $({
                let w = ws();
                let mut f = folder(&w, "F", None);
                let mut wd = w.clone();
                let mut h = host(&w, Some(f.id));
                // Only the workspace default: it wins over the app default.
                wd.defaults.$field = Inheritable::Value($a);
                let e = resolve(&h, &folder_chain(std::slice::from_ref(&f), h.folder), &wd, &[]);
                assert_eq!(e.$field.value, $a, "{}: workspace", $name);
                assert_eq!(e.$field.source, Source::Workspace, "{}", $name);
                // A folder value beats the workspace default.
                f.defaults.$field = Inheritable::Value($b);
                let e = resolve(&h, &folder_chain(std::slice::from_ref(&f), h.folder), &wd, &[]);
                assert_eq!(e.$field.value, $b, "{}: folder", $name);
                assert_eq!(e.$field.source, Source::Folder(f.id), "{}", $name);
                // The host's own value beats both.
                h.settings.$field = Inheritable::Value($c);
                let e = resolve(&h, &folder_chain(std::slice::from_ref(&f), h.folder), &wd, &[]);
                assert_eq!(e.$field.value, $c, "{}: host", $name);
                assert_eq!(e.$field.source, Source::Host, "{}", $name);
            })*
        }
    };
}

layer_table!(
    (
        "ignore_mounts",
        ignore_mounts,
        vec!["/a".to_string()],
        vec!["/b".to_string()],
        vec!["/c".to_string()]
    ),
    ("keepalive_max_misses", keepalive_max_misses, 4, 5, 6),
    ("agent_forwarding", agent_forwarding, true, false, true),
    ("use_agent", use_agent, true, false, true),
    ("command_history", command_history, false, true, false),
    (
        "on_drop",
        on_drop,
        OnDrop::Reconnect,
        OnDrop::ShowReconnect,
        OnDrop::Reconnect
    ),
    (
        "on_exit",
        on_exit,
        OnExit::KeepTab,
        OnExit::CloseTab,
        OnExit::KeepTab
    ),
    (
        "startup_snippet",
        startup_snippet,
        Some(SnippetId(uuid::Uuid::from_u128(1))),
        None,
        Some(SnippetId(uuid::Uuid::from_u128(3)))
    ),
    ("su_autofill", su_autofill, true, false, true),
    (
        "status_check_secs",
        status_check_secs,
        Some(60),
        Some(300),
        None
    ),
    (
        "main_mount",
        main_mount,
        Some("/a".to_string()),
        Some("/b".to_string()),
        None
    ),
    ("container_alerts", container_alerts, false, true, false),
    ("job_alerts", job_alerts, true, false, true),
);

#[test]
fn app_defaults_of_the_new_fields() {
    let e = resolve(&host(&ws(), None), &[], &ws(), &[]);
    assert_eq!(e.keepalive_max_misses.value, 3);
    assert!(!e.agent_forwarding.value);
    assert!(!e.use_agent.value);
    assert!(e.command_history.value);
    assert_eq!(e.on_drop.value, OnDrop::ShowReconnect);
    assert_eq!(e.on_exit.value, OnExit::CloseTab);
    assert_eq!(e.startup_snippet.value, None);
    assert!(!e.su_autofill.value);
    assert_eq!(
        e.status_check_secs.value,
        Some(60),
        "on, every 60 s, as before"
    );
    assert_eq!(e.main_mount.value, None);
    assert!(e.container_alerts.value);
    assert!(!e.job_alerts.value);
    assert!(e.ignore_mounts.value.is_empty());
}

#[test]
fn host_only_lists_do_not_inherit() {
    let w = ws();
    let mut f = folder(&w, "F", None);
    f.defaults.env = vec![("A".into(), "1".into())];
    f.defaults.quick_actions = vec![QuickAction {
        label: "l".into(),
        command: "c".into(),
    }];
    f.defaults.watch_paths = vec!["/srv".into()];
    let mut d = w.clone();
    d.defaults = f.defaults.clone();
    let h = host(&w, Some(f.id));
    // Nothing in the resolver carries them: a host's lists are its own.
    let _ = resolve(
        &h,
        &folder_chain(std::slice::from_ref(&f), h.folder),
        &d,
        &[],
    );
    assert!(h.settings.env.is_empty());
    assert!(h.settings.quick_actions.is_empty());
    assert!(h.settings.watch_paths.is_empty());
}

fn all_set() -> HostSettings {
    HostSettings {
        ignore_mounts: Inheritable::Value(vec!["/rom".into()]),
        keepalive_max_misses: Inheritable::Value(9),
        agent_forwarding: Inheritable::Value(true),
        use_agent: Inheritable::Value(true),
        command_history: Inheritable::Value(false),
        on_drop: Inheritable::Value(OnDrop::Reconnect),
        on_exit: Inheritable::Value(OnExit::KeepTab),
        startup_snippet: Inheritable::Value(Some(SnippetId(uuid::Uuid::from_u128(7)))),
        su_autofill: Inheritable::Value(true),
        status_check_secs: Inheritable::Value(Some(900)),
        main_mount: Inheritable::Value(Some("/data".into())),
        container_alerts: Inheritable::Value(false),
        job_alerts: Inheritable::Value(true),
        env: vec![("LANG".into(), "C".into())],
        quick_actions: vec![QuickAction {
            label: "Disk".into(),
            command: "df -h".into(),
        }],
        watch_paths: vec!["/var/log".into()],
        ..HostSettings::default()
    }
}

#[test]
fn new_fields_round_trip() {
    let s = all_set();
    let rec = HostSettingsRecord::from(s.clone());
    assert_eq!(HostSettings::from(rec.clone()), s);
    assert_eq!(
        HostSettingsRecord::from(HostSettings::from(rec.clone())),
        rec
    );
    // Through JSON too, with the enums as snake_case strings.
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json["on_drop"], serde_json::json!({"Value": "reconnect"}));
    assert_eq!(json["on_exit"], serde_json::json!({"Value": "keep_tab"}));
    assert_eq!(serde_json::from_value::<HostSettings>(json).unwrap(), s);
}

#[test]
fn old_record_reads_new_fields_as_inherit() {
    // A page 2 era record: no key of the new fields.
    let old = serde_json::json!({
        "credential": "Inherit", "device_profile": "Inherit", "route": "Inherit",
        "algorithms": "Inherit", "keepalive_secs": "Inherit", "scrollback": "Inherit",
        "font_size": "Inherit", "log_session": "Inherit", "tmux": "Inherit",
        "sudo_autofill": "Inherit", "metrics": "Inherit",
        "ignore_mounts": {"Value": ["/rom"]},
        "forwards": [], "remote_forwards": [], "start_tunnels": false,
        "jump_host": "Inherit", "proxy_command": "Inherit",
        "server_sessions": "Inherit", "network": "Inherit"
    });
    let s: HostSettings = serde_json::from_value(old).unwrap();
    let expected = HostSettings {
        ignore_mounts: Inheritable::Value(vec!["/rom".into()]),
        ..HostSettings::default()
    };
    assert_eq!(s, expected);
    // Written back, no new field carries an override.
    let json = serde_json::to_value(&s).unwrap();
    for key in [
        "keepalive_max_misses",
        "agent_forwarding",
        "use_agent",
        "command_history",
        "on_drop",
        "on_exit",
        "startup_snippet",
        "su_autofill",
        "status_check_secs",
        "main_mount",
        "container_alerts",
        "job_alerts",
    ] {
        assert_eq!(json[key], "Inherit", "{key}");
    }
    for key in ["env", "quick_actions", "watch_paths"] {
        assert_eq!(json[key], serde_json::json!([]), "{key}");
    }
}

#[test]
fn monitor_scope_resolves_host_folder_defaults_app() {
    let w = ws();
    let mut f = folder(&w, "Lab", None);
    f.defaults.container_alerts = Inheritable::Value(false);
    f.defaults.main_mount = Inheritable::Value(Some("/data".into()));
    f.defaults.status_check_secs = Inheritable::Value(Some(900));
    let mut h = host(&w, Some(f.id));
    h.settings.watch_paths = vec!["/srv".into()];
    let s = monitor_scope(&h, std::slice::from_ref(&f), &w.defaults);
    assert!(s.metrics, "app default");
    assert!(!s.containers);
    assert_eq!(s.main_mount.as_deref(), Some("/data"));
    assert_eq!(s.status_check_secs, Some(900));
    assert_eq!(s.watch_paths, ["/srv"]);
    // The host's own value beats the folder's; workspace defaults sit
    // between the folders and the app.
    h.settings.status_check_secs = Inheritable::Value(None);
    assert_eq!(monitor_scope(&h, &[f], &w.defaults).status_check_secs, None);
    let mut w2 = w.clone();
    w2.defaults.status_check_secs = Inheritable::Value(Some(30));
    let plain = host(&w2, None);
    assert_eq!(
        monitor_scope(&plain, &[], &w2.defaults).status_check_secs,
        Some(30)
    );
    assert_eq!(
        monitor_scope(&plain, &[], &w.defaults).status_check_secs,
        Some(60),
        "the app default is on, every 60 s"
    );
}

fn kept_host(w: &Workspace, f: Option<FolderId>) -> Host {
    let mut h = host(w, f);
    h.settings.server_sessions = Inheritable::Value(ServerSessions::Stored);
    h
}

fn ids(v: &[(HostId, MonitorScope)]) -> Vec<HostId> {
    v.iter().map(|(h, _)| *h).collect()
}

#[test]
fn changed_scopes_folder_change_reaches_inheriting_kept_hosts() {
    let w = ws();
    let lab = folder(&w, "Lab", None);
    let inner = folder(&w, "Inner", Some(lab.id));
    let other = folder(&w, "Other", None);
    let a = kept_host(&w, Some(inner.id));
    let b = kept_host(&w, Some(other.id));
    let hosts = vec![a.clone(), b];
    let before = vec![lab.clone(), inner.clone(), other.clone()];
    let mut lab2 = lab;
    lab2.defaults.metrics = Inheritable::Value(false);
    lab2.defaults.ignore_mounts = Inheritable::Value(vec!["/rom".into()]);
    let after = vec![lab2, inner, other];
    let d = w.defaults.clone();
    let got = changed_scopes(
        &ScopeSnapshot::new(&hosts, &before, &d),
        (&hosts, &after, &d),
    );
    assert_eq!(ids(&got), [a.id]);
    assert!(!got[0].1.metrics);
    assert_eq!(got[0].1.ignore_mounts, ["/rom"]);
}

#[test]
fn changed_scopes_defaults_change_reaches_inheriting_kept_hosts() {
    let w = ws();
    let f = folder(&w, "F", None);
    let a = kept_host(&w, None);
    let b = kept_host(&w, Some(f.id));
    let hosts = vec![a.clone(), b.clone()];
    let folders = vec![f];
    let before = w.defaults.clone();
    let mut after = w.defaults.clone();
    after.metrics = Inheritable::Value(false);
    let got = changed_scopes(
        &ScopeSnapshot::new(&hosts, &folders, &before),
        (&hosts, &folders, &after),
    );
    assert_eq!(ids(&got), [a.id, b.id]);
    // Nothing changed: nothing to send.
    assert!(
        changed_scopes(
            &ScopeSnapshot::new(&hosts, &folders, &before),
            (&hosts, &folders, &before)
        )
        .is_empty()
    );
}

#[test]
fn changed_scopes_skips_overriding_and_unrelated_settings() {
    let w = ws();
    let f = folder(&w, "F", None);
    let mut overrides = kept_host(&w, Some(f.id));
    overrides.settings.metrics = Inheritable::Value(true);
    overrides.settings.ignore_mounts = Inheritable::Value(vec![]);
    let inherits = kept_host(&w, Some(f.id));
    let hosts = vec![overrides, inherits.clone()];
    let before = vec![f.clone()];
    let mut f2 = f;
    f2.defaults.metrics = Inheritable::Value(false);
    f2.defaults.ignore_mounts = Inheritable::Value(vec!["/x".into()]);
    let after = vec![f2];
    let d = w.defaults.clone();
    let got = changed_scopes(
        &ScopeSnapshot::new(&hosts, &before, &d),
        (&hosts, &after, &d),
    );
    assert_eq!(ids(&got), [inherits.id]);
    // A change to something the scope pushes but this does not track.
    let mut f3 = before[0].clone();
    f3.defaults.container_alerts = Inheritable::Value(false);
    assert!(
        changed_scopes(
            &ScopeSnapshot::new(&hosts, &before, &d),
            (&hosts, &[f3], &d)
        )
        .is_empty()
    );
}

#[test]
fn changed_scopes_skips_hosts_the_server_does_not_keep() {
    let w = ws();
    let f = folder(&w, "F", None);
    let mut off = host(&w, Some(f.id));
    off.settings.server_sessions = Inheritable::Value(ServerSessions::Off);
    let hosts = vec![off];
    let before = vec![f.clone()];
    let mut f2 = f;
    f2.defaults.metrics = Inheritable::Value(false);
    let d = w.defaults.clone();
    assert!(
        changed_scopes(
            &ScopeSnapshot::new(&hosts, &before, &d),
            (&hosts, &[f2], &d)
        )
        .is_empty()
    );
}

#[test]
fn changed_scopes_includes_a_host_that_just_became_kept() {
    let w = ws();
    let f = folder(&w, "F", None);
    let mut off = host(&w, Some(f.id));
    off.settings.server_sessions = Inheritable::Value(ServerSessions::Off);
    let mut on = off.clone();
    on.settings.server_sessions = Inheritable::Value(ServerSessions::Stored);
    let folders = vec![f];
    let d = w.defaults.clone();
    let got = changed_scopes(
        &ScopeSnapshot::new(&[off], &folders, &d),
        (&[on.clone()], &folders, &d),
    );
    assert_eq!(ids(&got), [on.id]);
}
