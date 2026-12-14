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
    ] {
        clear_override(&mut h, field);
    }
    // Ignore mounts has no editor field yet (no `InheritField`).
    h.settings.ignore_mounts = Inheritable::Inherit;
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
