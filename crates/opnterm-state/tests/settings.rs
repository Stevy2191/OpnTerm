// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings file, data paths, status bar, fonts, changed host keys.
mod common;
use common::*;
use opnterm_core::inherit::ResolvedCredential;
use opnterm_core::model::*;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_state::*;

#[test]
fn settings_round_trip_and_defaults() {
    let d = Settings::default();
    assert_eq!(d.auto_lock_minutes, 15);
    assert!(d.update_check && d.option_as_meta && !d.plain_wording);
    assert!(
        !d.raise_browser,
        "links leave the browser behind by default"
    );
    assert_eq!(d.auto_lock(), std::time::Duration::from_secs(900));
    assert!(d.lock_on_sleep, "locking on sleep is on by default");
    assert!(d.server_notices, "server notifications are on by default");
    assert_eq!(d.sidebar_workspace, None);
    assert!(d.keep_history, "command history is kept by default");

    let dir = tempfile::tempdir().unwrap();
    let path = settings_path(dir.path());
    assert_eq!(SettingsFile::load(&path).settings, d, "missing file");
    let mut s = d.clone();
    s.ui_font = Some("Helvetica".into());
    s.terminal_font = Some("Menlo".into());
    s.terminal_size = Some(14.0);
    s.skin = SkinChoice::MatchSystem;
    s.auto_lock_minutes = 1;
    s.lock_on_sleep = false;
    s.server_notices = false;
    s.keep_history = false;
    s.sidebar_workspace = Some(opnterm_core::ids::WorkspaceId::new());
    s.option_as_meta = false;
    s.auto_update = true;
    s.raise_browser = true;
    s.set_last_update_check(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000));
    SettingsFile::new(s.clone()).save(&path).unwrap();
    let back = SettingsFile::load(&path);
    assert_eq!(back.settings, s);
    assert_eq!(back.version, SETTINGS_VERSION);
    assert_eq!(
        back.settings.last_update_check_time(),
        Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000))
    );
    let p = s.terminal_prefs();
    assert_eq!(p.font_family.as_deref(), Some("Menlo"));
    assert_eq!(p.font_size, Some(14.0));
    assert!(!p.option_as_meta);
}

#[test]
fn settings_parse_is_lenient_and_keeps_unknown_fields() {
    assert_eq!(
        SettingsFile::parse("not json").settings,
        Settings::default()
    );
    assert_eq!(SettingsFile::parse("[1,2]").settings, Settings::default());
    let f = SettingsFile::parse(
        r#"{"version": 7, "skin": "default-light", "auto_lock_minutes": 9999,
            "ui_size": 400, "terminal_size": 15, "plain_wording": "yes",
            "update_check": false, "future_thing": {"a": 1}}"#,
    );
    assert!(f.is_newer());
    assert_eq!(f.settings.skin, SkinChoice::DefaultLight);
    assert_eq!(f.settings.auto_lock_minutes, 15, "out of range → default");
    // 0 is "Never": kept, and the timeout is zero (the timer ignores it).
    let never = SettingsFile::parse(r#"{"auto_lock_minutes": 0}"#).settings;
    assert_eq!(never.auto_lock_minutes, 0);
    assert!(never.auto_lock().is_zero());
    assert_eq!(f.settings.ui_size, None, "out of range → default");
    assert_eq!(f.settings.terminal_size, Some(15.0));
    assert!(!f.settings.plain_wording, "wrong type → default");
    assert!(!f.settings.update_check);
    // Automatic updates are off unless turned on.
    assert!(!f.settings.auto_update);
    // A file from before the setting existed: on.
    assert!(f.settings.lock_on_sleep);
    assert!(
        !SettingsFile::parse(r#"{"lock_on_sleep": false}"#)
            .settings
            .lock_on_sleep
    );
    let json: serde_json::Value = serde_json::from_str(&f.to_json()).unwrap();
    assert_eq!(json["version"], 7, "a newer version number is kept");
    assert_eq!(json["future_thing"]["a"], 1, "unknown fields are kept");
    assert_eq!(json["skin"], "default-light");
    assert!(SkinChoice::MatchSystem.is_dark(true));
    assert!(!SkinChoice::MatchSystem.is_dark(false));
    assert!(SkinChoice::DefaultDark.is_dark(false));
}

#[test]
fn data_dir_resolution() {
    use std::path::PathBuf;
    assert_eq!(
        resolve_data_dir(Some("/tmp/x".into()), Some("/data".into()), true),
        Some(PathBuf::from("/tmp/x"))
    );
    assert_eq!(
        resolve_data_dir(Some("".into()), Some("/data".into()), true),
        Some(PathBuf::from("/data/OpnTerm"))
    );
    assert_eq!(
        resolve_data_dir(None, Some("/data".into()), false),
        Some(PathBuf::from("/data/opnterm"))
    );
    assert_eq!(resolve_data_dir(None, None, false), None);
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("a/b");
    ensure_private_dir(&d).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&d).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}

#[test]
fn status_bar_auth_labels() {
    let w = ws();
    let agent = |socket: Option<&str>| {
        ResolvedCredential::Saved(cred(
            &w,
            "a",
            "u",
            CredentialKind::Agent {
                socket: socket.map(Into::into),
                key_hint: None,
            },
        ))
    };
    assert_eq!(
        auth_source_label(&agent(Some("/Users/me/.bitwarden-ssh-agent.sock"))),
        "key from Bitwarden"
    );
    assert_eq!(auth_source_label(&agent(None)), "agent");
    let pw = ResolvedCredential::Own(cred(
        &w,
        "p",
        "u",
        CredentialKind::VaultPassword {
            password: Secret::from("x"),
        },
    ));
    assert_eq!(auth_source_label(&pw), "password");
    assert_eq!(
        auth_source_label(&ResolvedCredential::AskEveryTime),
        "password"
    );
    let key = ResolvedCredential::Own(cred(
        &w,
        "k",
        "u",
        CredentialKind::VaultKey {
            private_key: Secret::from("x"),
            passphrase: None,
        },
    ));
    assert_eq!(auth_source_label(&key), "key");

    let line = status_line(
        StatusSource::Remote {
            protocol: Protocol::Ssh,
            credential: &agent(Some("/x/bitwarden.sock")),
            via: &[],
        },
        120,
        38,
    );
    assert_eq!(line.connection, "SSH \u{b7} key from Bitwarden");
    assert_eq!(line.size, "120\u{d7}38");
    assert_eq!(line.encoding, "UTF-8");
    let telnet = status_line(
        StatusSource::Remote {
            protocol: Protocol::Telnet,
            credential: &pw,
            via: &[],
        },
        80,
        24,
    );
    assert_eq!(telnet.connection, "Telnet");
    // Through jump hosts.
    let hops = ["edge".to_string(), "bastion".to_string()];
    let line = status_line(
        StatusSource::Remote {
            protocol: Protocol::Ssh,
            credential: &pw,
            via: &hops[1..],
        },
        80,
        24,
    );
    assert_eq!(line.connection, "SSH via bastion \u{b7} password");
    let line = status_line(
        StatusSource::Remote {
            protocol: Protocol::Telnet,
            credential: &pw,
            via: &hops,
        },
        80,
        24,
    );
    assert_eq!(line.connection, "Telnet via edge, bastion");
    // A network used "Only when away" that was not needed.
    let direct = ["direct".to_string(), "bastion".to_string()];
    let line = status_line(
        StatusSource::Remote {
            protocol: Protocol::Ssh,
            credential: &pw,
            via: &direct[..1],
        },
        80,
        24,
    );
    assert_eq!(line.connection, "SSH direct \u{b7} password");
    let line = status_line(
        StatusSource::Remote {
            protocol: Protocol::Telnet,
            credential: &pw,
            via: &direct,
        },
        80,
        24,
    );
    assert_eq!(line.connection, "Telnet direct via bastion");
    assert_eq!(
        status_line(StatusSource::Local, 80, 24).connection,
        "Local shell"
    );
}

#[test]
fn monospace_filter() {
    assert!(is_monospace(7.8, 7.8));
    assert!(is_monospace(7.80, 7.85));
    assert!(!is_monospace(3.1, 11.2));
    assert!(!is_monospace(0.0, 0.0));
    assert!(!is_monospace(f32::NAN, 7.0));
    let fams = mono_families([
        ("Menlo".to_string(), Some((7.2, 7.2))),
        ("Helvetica".to_string(), Some((3.0, 11.0))),
        ("menlo".to_string(), Some((7.2, 7.2))),
        ("Broken".to_string(), None),
        (".SF Mono".to_string(), Some((7.0, 7.0))),
        ("Courier".to_string(), Some((7.0, 7.0))),
    ]);
    assert_eq!(fams, vec!["Courier".to_string(), "Menlo".to_string()]);
    assert_eq!(font_choice_label(None, "Inter"), "Skin default (Inter)");
    assert_eq!(font_choice_label(Some("Menlo"), "Inter"), "Menlo");
}

#[test]
fn changed_host_key_replacement() {
    let known = vec![
        KnownHostEntry {
            host: "Switch.lan".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "SHA256:old".into(),
        },
        KnownHostEntry {
            host: "other".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "SHA256:old".into(),
        },
    ];
    let r = mismatch_replacement(&known, "switch.lan", 22, "SHA256:old", "SHA256:new").unwrap();
    assert_eq!(r.host, "Switch.lan");
    assert_eq!(r.algorithm, "ssh-ed25519");
    assert_eq!(r.fingerprint_sha256, "SHA256:new");
    assert!(mismatch_replacement(&known, "switch.lan", 2222, "SHA256:old", "x").is_none());
    assert!(mismatch_replacement(&known, "switch.lan", 22, "SHA256:other", "x").is_none());
}

#[test]
fn skin_choice_keys_roundtrip_and_unknown_kept() {
    for c in SkinChoice::ALL {
        assert_eq!(SkinChoice::from_key(&c.key()), c);
    }
    let user = SkinChoice::from_key("user:cursed-copy");
    assert_eq!(user, SkinChoice::User("cursed-copy".into()));
    assert_eq!(user.key(), "user:cursed-copy");
    // A skin from a newer OpnTerm: the default is used, the value is kept.
    let f = SettingsFile::parse(r#"{"version":1,"skin":"aurora"}"#);
    assert_eq!(f.settings.skin, SkinChoice::Unknown("aurora".into()));
    assert!(f.settings.skin.is_dark(false));
    assert!(f.to_json().contains("\"aurora\""));
}

#[test]
fn a_saved_steampunk_skin_loads_default_dark_and_saves_it() {
    assert_eq!(SkinChoice::from_key("steampunk"), SkinChoice::DefaultDark);
    for key in ["skin", "system_light", "system_dark", "terminal_theme"] {
        let f = SettingsFile::parse(&format!(r#"{{"version":1,"{key}":"steampunk"}}"#));
        assert!(!f.to_json().contains("steampunk"), "{key}");
    }
    let f = SettingsFile::parse(r#"{"version":1,"skin":"steampunk"}"#);
    assert_eq!(f.settings.skin, SkinChoice::DefaultDark);
    assert!(f.to_json().contains(r#""skin": "default-dark""#));
    // The synced look does the same, both ways.
    let mut s = Settings::default();
    s.set_look(&opnterm_core::look::Look {
        theme: "steampunk".into(),
        ..opnterm_core::look::Look::default()
    });
    assert_eq!(s.skin, SkinChoice::DefaultDark);
    assert_eq!(s.look().theme, "default-dark");
    // In the light slot of a pair it is Default Light, in the dark one Default Dark.
    for (key, want) in [
        ("system_light", SkinChoice::DefaultLight),
        ("system_dark", SkinChoice::DefaultDark),
    ] {
        let f = SettingsFile::parse(&format!(r#"{{"version":1,"{key}":"steampunk"}}"#));
        let got = if key == "system_light" {
            f.settings.system_light
        } else {
            f.settings.system_dark
        };
        assert_eq!(got, want, "{key}");
    }
    let mut s = Settings::default();
    s.set_look(&opnterm_core::look::Look {
        light: "steampunk".into(),
        dark: "steampunk".into(),
        ..opnterm_core::look::Look::default()
    });
    assert_eq!(s.system_light, SkinChoice::DefaultLight);
    assert_eq!(s.system_dark, SkinChoice::DefaultDark);
    // Steampunk is no longer offered.
    assert!(SkinChoice::ALL.iter().all(|c| c.key() != "steampunk"));
}

#[test]
fn removed_unlock_animations_read_as_match_skin_and_save_so() {
    use opnterm_skin::UnlockAnimation;
    for old in ["molten_pour", "torn_open", "pressure_release", "live_wire"] {
        let f = SettingsFile::parse(&format!(r#"{{"version":1,"unlock_animation":"{old}"}}"#));
        assert_eq!(
            f.settings.unlock_animation,
            UnlockAnimation::MatchSkin,
            "{old}"
        );
        assert!(f.to_json().contains(r#""unlock_animation": "match_skin""#));
    }
}

#[test]
fn sidebar_width_saved_and_clamped() {
    let f = SettingsFile::parse(r#"{"version":1,"sidebar_width":9000,"sidebar_collapsed":true}"#);
    assert_eq!(f.settings.sidebar_width(), 600.0);
    assert!(f.settings.sidebar_collapsed);
    assert_eq!(Settings::default().sidebar_width(), SIDEBAR_DEFAULT_WIDTH);
    let mut f = SettingsFile::parse("{}");
    f.settings.sidebar_width = Some(320.0);
    let back = SettingsFile::parse(&f.to_json());
    assert_eq!(back.settings.sidebar_width(), 320.0);
}

#[test]
fn the_pinned_host_drawer_is_remembered() {
    assert!(!SettingsFile::parse("{}").settings.hosts_pinned);
    let mut f = SettingsFile::parse("{}");
    f.settings.hosts_pinned = true;
    f.settings.sidebar_collapsed = true;
    let back = SettingsFile::parse(&f.to_json()).settings;
    assert!(back.hosts_pinned && back.sidebar_collapsed);
}

#[test]
fn classic_skin_choice_round_trips() {
    assert_eq!(SkinChoice::from_key("classic"), SkinChoice::Classic);
    assert_eq!(SkinChoice::Classic.label(), "Classic");
    assert!(SkinChoice::ALL.contains(&SkinChoice::Classic));
}

#[test]
fn unlock_animation_saved_and_read_leniently() {
    use opnterm_skin::{UnlockAnimation, UnlockStyle};
    // Default: Match skin, also for a file without the field.
    assert_eq!(
        Settings::default().unlock_animation,
        UnlockAnimation::MatchSkin
    );
    assert_eq!(
        SettingsFile::parse(r#"{"version":1}"#)
            .settings
            .unlock_animation,
        UnlockAnimation::MatchSkin
    );
    // Every choice round-trips through the file.
    let dir = tempfile::tempdir().unwrap();
    let path = settings_path(dir.path());
    for a in UnlockAnimation::ALL {
        let s = Settings {
            unlock_animation: a,
            ..Settings::default()
        };
        SettingsFile::new(s.clone()).save(&path).unwrap();
        assert_eq!(SettingsFile::load(&path).settings.unlock_animation, a);
    }
    let f = SettingsFile::parse(r#"{"version":1,"unlock_animation":"real_blood"}"#);
    assert_eq!(
        f.settings.unlock_animation,
        UnlockAnimation::Specific(UnlockStyle::RealBlood)
    );
    assert!(f.to_json().contains(r#""unlock_animation": "real_blood""#));
    // Invalid values fall back to Match skin without touching the rest.
    for bad in [r#""confetti""#, "7", "null", r#"{"a":1}"#] {
        let f = SettingsFile::parse(&format!(
            r#"{{"version":1,"unlock_animation":{bad},"auto_lock_minutes":5}}"#
        ));
        assert_eq!(
            f.settings.unlock_animation,
            UnlockAnimation::MatchSkin,
            "{bad}"
        );
        assert_eq!(f.settings.auto_lock_minutes, 5);
    }
}

#[test]
fn close_server_tab_defaults_to_end_and_round_trips() {
    assert_eq!(Settings::default().close_server_tab, CloseServerTab::End);
    assert_eq!(
        SettingsFile::parse(r#"{"version":1}"#)
            .settings
            .close_server_tab,
        CloseServerTab::End
    );
    let dir = tempfile::tempdir().unwrap();
    let path = settings_path(dir.path());
    for c in CloseServerTab::ALL {
        let s = Settings {
            close_server_tab: c,
            ..Settings::default()
        };
        SettingsFile::new(s.clone()).save(&path).unwrap();
        assert_eq!(SettingsFile::load(&path).settings.close_server_tab, c);
    }
    assert_eq!(
        SettingsFile::parse(r#"{"version":1,"close_server_tab":"someday"}"#)
            .settings
            .close_server_tab,
        CloseServerTab::End
    );
}

#[test]
fn colour_themes_the_system_pair_and_the_accent_round_trip() {
    use opnterm_skin::Builtin;
    let dir = tempfile::tempdir().unwrap();
    let path = settings_path(dir.path());
    let mut s = Settings::default();
    assert!(!s.own_look && s.accent.is_none() && s.terminal_theme.is_none());
    s.skin = SkinChoice::MatchSystem;
    s.system_light = SkinChoice::Theme(Builtin::SolarizedLight);
    s.system_dark = SkinChoice::Theme(Builtin::Nord);
    s.accent = Some("#3d7fe0".into());
    s.terminal_theme = Some(SkinChoice::Theme(Builtin::Dracula));
    s.own_look = true;
    SettingsFile::new(s.clone()).save(&path).unwrap();
    assert_eq!(SettingsFile::load(&path).settings, s);

    assert_eq!(s.current_skin(true), &SkinChoice::Theme(Builtin::Nord));
    assert_eq!(
        s.current_skin(false),
        &SkinChoice::Theme(Builtin::SolarizedLight)
    );
    for c in SkinChoice::themes() {
        assert_eq!(SkinChoice::from_key(&c.key()), c);
        assert!(!c.label().is_empty());
    }
    assert_eq!(SkinChoice::themes().len(), opnterm_skin::themes().len());
}

#[test]
fn the_look_goes_to_and_from_the_account() {
    use opnterm_skin::Builtin;
    let s = Settings {
        skin: SkinChoice::MatchSystem,
        system_dark: SkinChoice::Theme(Builtin::TokyoNight),
        accent: Some("#e0a82e".into()),
        terminal_theme: Some(SkinChoice::User("mine".into())),
        ..Settings::default()
    };
    let look = s.look();
    assert_eq!(look.theme, "system");
    assert_eq!(look.dark, "tokyo-night");
    assert_eq!(look.light, "default-light");
    assert_eq!(look.accent.as_deref(), Some("#e0a82e"));
    assert_eq!(look.terminal.as_deref(), Some("user:mine"));

    let mut other = Settings {
        own_look: true,
        ..Settings::default()
    };
    other.set_look(&look);
    assert_eq!(other.look(), look);
    // The device's own switch is not part of the look.
    assert!(other.own_look);

    // A bad accent or a "system" pair entry from elsewhere is not taken.
    let mut odd = look.clone();
    odd.accent = Some("tomato".into());
    odd.light = "system".into();
    odd.theme = "aurora".into();
    other.set_look(&odd);
    assert_eq!(other.accent, None);
    assert_eq!(other.system_light, SkinChoice::DefaultLight);
    assert_eq!(other.skin, SkinChoice::Unknown("aurora".into()));
    assert_eq!(other.look().theme, "aurora", "an unknown theme is kept");
}

/// Folder backup destinations (#21) are kept in the settings file; others
/// (and broken ones) are not.
#[test]
fn folder_destinations_round_trip() {
    use opnterm_core::destinations::{Keep, Place, new_destination};
    use opnterm_core::ids::WorkspaceId;
    let mut f = SettingsFile::parse("{}");
    let mut d = new_destination(
        WorkspaceId::new(),
        "Mounted NAS",
        Place::Folder {
            path: "/Volumes/backups".into(),
        },
    );
    d.keep = Keep::Days(90);
    f.settings.folder_destinations = vec![d.clone()];
    let back = SettingsFile::parse(&f.to_json());
    assert_eq!(back.settings.folder_destinations, [d.clone()]);

    let smb = new_destination(
        WorkspaceId::new(),
        "SMB",
        Place::Smb {
            server: "nas".into(),
            share: "b".into(),
            path: String::new(),
            credential: None,
        },
    );
    let mut relative = d.clone();
    relative.place = Place::Folder {
        path: "relative".into(),
    };
    let text = serde_json::json!({
        "folder_destinations": [smb, relative, d, 7]
    })
    .to_string();
    assert_eq!(
        SettingsFile::parse(&text)
            .settings
            .folder_destinations
            .len(),
        1
    );
}

#[test]
fn old_one_workspace_key_still_loads() {
    let f = SettingsFile::parse(r#"{"one_workspace": true, "auto_lock_minutes": 5}"#);
    assert_eq!(f.settings.auto_lock_minutes, 5, "the rest still loads");
    let json: serde_json::Value = serde_json::from_str(&f.to_json()).unwrap();
    assert_eq!(json["one_workspace"], true, "the old key is kept");
}

#[test]
fn key_rows_are_a_device_setting_that_round_trips() {
    assert_eq!(Settings::default().key_rows, None);
    let mut f = SettingsFile::new(Settings::default());
    f.settings.key_rows = Some(r#"{"pages":{"main":["Esc","Tab"]}}"#.into());
    let back = SettingsFile::parse(&f.to_json());
    assert_eq!(back.settings.key_rows, f.settings.key_rows);
    // Never part of the account's synced look.
    assert!(!format!("{:?}", f.settings.look()).contains("main"));
}

#[test]
fn the_several_lines_paste_warning_is_on_by_default_and_turns_off() {
    assert!(Settings::default().terminal_prefs().warn_multiline_paste);
    let mut f = SettingsFile::new(Settings::default());
    f.settings.warn_multiline_paste = false;
    let back = SettingsFile::parse(&f.to_json()).settings;
    assert!(!back.terminal_prefs().warn_multiline_paste);
}

#[test]
fn unlock_with_the_computer_login_is_off_by_default_and_persists() {
    let d = Settings::default();
    assert!(!d.login_unlock, "opt in only");
    // A settings file from before the field existed loads, as off.
    assert!(
        !SettingsFile::parse(r#"{"lock_on_sleep": true}"#)
            .settings
            .login_unlock
    );
    assert!(
        SettingsFile::parse(r#"{"login_unlock": true}"#)
            .settings
            .login_unlock
    );
    // A wrong type falls back to the default.
    assert!(
        !SettingsFile::parse(r#"{"login_unlock": "yes"}"#)
            .settings
            .login_unlock
    );

    let dir = tempfile::tempdir().unwrap();
    let path = settings_path(dir.path());
    let mut f = SettingsFile::default();
    f.settings.login_unlock = true;
    f.save(&path).unwrap();
    assert!(SettingsFile::load(&path).settings.login_unlock);
}

#[test]
fn workspaces_left_out_of_the_computer_login_unlock_persist() {
    assert!(Settings::default().login_unlock_skip.is_empty());
    let ws = opnterm_core::ids::WorkspaceId(uuid::Uuid::new_v4());
    let dir = tempfile::tempdir().unwrap();
    let path = settings_path(dir.path());
    let mut f = SettingsFile::default();
    f.settings.login_unlock_skip = vec![ws];
    f.save(&path).unwrap();
    assert_eq!(
        SettingsFile::load(&path).settings.login_unlock_skip,
        vec![ws]
    );
    // Junk in the list is dropped, not the whole list.
    let id = ws.0.to_string();
    let parsed = SettingsFile::parse(&format!(r#"{{"login_unlock_skip": ["nope", 3, "{id}"]}}"#));
    assert_eq!(parsed.settings.login_unlock_skip, vec![ws]);
}

#[test]
fn nmap_scans_survive_a_restart() {
    use opnterm_core::nmap::SavedBody;
    let dir = tempfile::tempdir().unwrap();
    let path = settings_path(dir.path());
    let mut f = SettingsFile::load(&path);
    assert!(f.settings.nmap.saved.is_empty());
    f.settings
        .nmap
        .save("Mine", SavedBody::Typed("nmap -sn {target}".into()))
        .unwrap();
    let want = f.settings.nmap.clone();
    f.save(&path).unwrap();
    assert_eq!(SettingsFile::load(&path).settings.nmap, want);
}

#[test]
fn serial_settings_round_trip_and_ask_by_default() {
    use opnterm_core::serial::PluggedSetting;
    let mut f = SettingsFile::parse("{}");
    assert_eq!(f.settings.serial_plugged, PluggedSetting::Ask);
    f.settings.serial_plugged = PluggedSetting::Off;
    f.settings.serial_always = vec!["0403:6001:A10K".into()];
    assert_eq!(SettingsFile::parse(&f.to_json()).settings, f.settings);
}
