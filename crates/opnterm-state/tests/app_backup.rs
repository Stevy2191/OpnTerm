// SPDX-License-Identifier: GPL-3.0-or-later
//! Backing up the whole app and restoring it: secrets round trip, server
//! workspaces stay out, name collisions, settings, profiles and skins.
mod common;

use common::*;
use opnterm_core::backup::{
    AppBackup, BackupError, BackupFile, BackupProfile, BackupSkin, read_backup, write_backup,
};
use opnterm_core::model::{
    CredentialChoice, CredentialKind, HostSettings, Inheritable, Snippet, WorkspaceKind,
};
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::store::Store;
use opnterm_highlight::{builtin_profiles, to_toml};
use opnterm_state::{
    AppData, BackupContents, BackupSources, ItemAction, MAX_BACKUP_FILE_BYTES, ProfileLibrary,
    Renamed, RestoreOutcome, RestoreVault, Settings, backup_profiles, backup_settings,
    build_backup, plan_restore, read_backup_file, read_skins, restore_profiles, restore_skins,
    restore_workspaces, restored_name, security_setting_changes, write_backup_file,
};
use opnterm_vault::{PasswordUnlocker, Unlocker, create_server_vault, create_vault};
use uuid::Uuid;

const PASS: &str = "backup passphrase 1";
const KDF: opnterm_vault::KdfParams = SMALL_KDF;

/// A Local workspace "Home" with a folder, a host using a saved password,
/// a snippet, a pinned host key and defaults pointing at the credential.
fn home(d: &mut AppData) -> opnterm_core::ids::WorkspaceId {
    let (id, _) = d
        .create_local_workspace("Home", "home password!", KDF)
        .unwrap();
    let w = d.workspace(id).unwrap().clone();
    let c = cred(
        &w,
        "admin",
        "opnterm",
        CredentialKind::VaultPassword {
            password: Secret::from("s3cret-pass"),
        },
    );
    d.save_credential(&c).unwrap();
    let f = folder(&w, None, "Lab", 1);
    d.save_folder(&f).unwrap();
    let mut h = host(&w, Some(f.id), "router", 1);
    h.settings.credential = CredentialChoice::Saved(c.id);
    d.save_host(&h).unwrap();
    d.save_snippet(&Snippet {
        save_output: false,
        hosts: Vec::new(),
        id: opnterm_core::ids::SnippetId::new(),
        workspace: id,
        name: "uptime".into(),
        body: "uptime\n".into(),
        profile: None,
        order_key: key(1),
        folder: String::new(),
    })
    .unwrap();
    d.save_known_host(
        id,
        &KnownHostEntry {
            host: "router.lan".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "abc".into(),
        },
    )
    .unwrap();
    let defaults = HostSettings {
        credential: CredentialChoice::Saved(c.id),
        jump_host: Inheritable::Value(Some(h.id)),
        ..HostSettings::default()
    };
    d.save_workspace_defaults(id, &defaults).unwrap();
    id
}

fn server(d: &mut AppData) {
    let (vault, header, _r, _a) = create_server_vault("server password", KDF).unwrap();
    d.add_server_workspace(
        "Team",
        "https://opnterm.example.net",
        vault,
        header,
        &ServerSessionRecord {
            email: "me@example.com".into(),
            user_id: Uuid::new_v4(),
            refresh_token: Secret::from("refresh-token-xyz"),
            device_name: "Mac".into(),
            sessions_key: None,
        },
    )
    .unwrap();
}

fn backup_of(d: &AppData) -> AppBackup {
    build_backup(
        &BackupSources::from_data(d),
        Some("{\"version\":1,\"terminal_size\":17}".into()),
        Vec::new(),
        Vec::new(),
        1_700_000_000,
    )
}

#[test]
fn round_trip_with_secrets_into_a_fresh_install() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    home(&mut d);
    server(&mut d);
    let bytes = write_backup(&backup_of(&d), PASS).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("s3cret-pass") && !text.contains("refresh-token-xyz"));

    let backup = read_backup(&bytes, PASS).unwrap();
    // The server workspace is only a reminder; no token, no data.
    assert_eq!(backup.workspaces.len(), 1);
    assert_eq!(backup.server_accounts.len(), 1);
    assert_eq!(backup.server_accounts[0].email, "me@example.com");
    assert_eq!(
        backup.server_accounts[0].workspaces,
        vec!["Team".to_string()]
    );
    let json = serde_json::to_string(&backup).unwrap();
    assert!(!json.contains("refresh-token-xyz"));
    assert!(!json.contains("home password!"));

    // A new computer: create the vault, then restore.
    let mut new = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let plan = plan_restore(&backup, &[], &[], &[], true);
    assert!(plan.replace_settings, "on by default on a first launch");
    assert_eq!(
        plan.headline(),
        "1 workspace: 1 host, 1 credential, 1 snippet"
    );
    let (vault, header, _rk) = create_vault("new master password", KDF).unwrap();
    let mut out = RestoreOutcome::default();
    restore_workspaces(
        &mut new,
        &backup,
        &plan,
        RestoreVault::Fresh(vault, header),
        "Personal",
        &mut out,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.workspaces.len(), 1);
    let ws = out.workspaces[0].0;
    assert_eq!(new.workspace(ws).unwrap().name, "Home");
    assert_eq!(new.workspace(ws).unwrap().kind, WorkspaceKind::Local);
    let snap = new.snapshot(ws).unwrap();
    assert_eq!(snap.hosts.len(), 1);
    assert_eq!(snap.folders.len(), 1);
    assert_eq!(snap.snippets.len(), 1);
    match &snap.credentials[0].kind {
        CredentialKind::VaultPassword { password } => assert_eq!(password.expose(), "s3cret-pass"),
        k => panic!("{k:?}"),
    }
    // The host still uses the (new) credential; its key is trusted here.
    assert_eq!(
        snap.hosts[0].settings.credential,
        CredentialChoice::Saved(snap.credentials[0].id)
    );
    assert_eq!(snap.known_hosts.len(), 1);
    // Defaults follow the new ids.
    let defaults = &new.workspace(ws).unwrap().defaults;
    assert_eq!(
        defaults.credential,
        CredentialChoice::Saved(snap.credentials[0].id)
    );
    assert_eq!(
        defaults.jump_host,
        Inheritable::Value(Some(snap.hosts[0].id))
    );
    // Settings come back.
    let s = backup_settings(&backup).unwrap();
    assert_eq!(s.settings.terminal_size, Some(17.0));
}

#[test]
fn locked_workspaces_are_listed_not_included() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let a = home(&mut d);
    d.create_local_workspace("Work", "work password!", KDF)
        .unwrap();
    d.lock(a);
    let s = BackupSources::from_data(&d);
    assert_eq!(s.workspaces.len(), 1);
    assert_eq!(s.workspaces[0].0, "Work");
    assert_eq!(s.locked, vec!["Home".to_string()]);
    let sum = BackupContents::from_data(&d);
    assert_eq!(sum.workspaces, vec!["Work".to_string()]);
    assert_eq!(sum.locked, vec!["Home".to_string()]);
}

#[test]
fn wrong_passphrase_and_newer_major() {
    let d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let mut bytes = write_backup(&backup_of(&d), PASS).unwrap();
    assert_eq!(
        read_backup(&bytes, "another passphrase"),
        Err(BackupError::WrongPassphrase)
    );
    bytes[8..10].copy_from_slice(&9u16.to_be_bytes());
    let e = read_backup(&bytes, PASS).unwrap_err();
    assert!(matches!(e, BackupError::NewerMajor { found: 9, .. }));
    assert!(opnterm_state::backup_error_text(&e).contains("Update OpnTerm"));
}

#[test]
fn name_collision_adds_restored_and_shares_the_password() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let existing = home(&mut d);
    let backup = backup_of(&d);
    let names: Vec<String> = d.workspaces().iter().map(|w| w.name.clone()).collect();
    let plan = plan_restore(&backup, &names, &[], &[], false);
    assert!(!plan.replace_settings, "off unless first launch");
    assert_eq!(plan.workspaces[0].name, "Home (restored)");
    assert_eq!(plan.workspaces[0].renamed, Some(Renamed::Taken));
    assert!(plan.notes()[0].contains("\u{201c}Home\u{201d} is already here"));
    assert!(plan.notes()[0].contains("Home (restored)"));

    let mut out = RestoreOutcome::default();
    restore_workspaces(
        &mut d,
        &backup,
        &plan,
        RestoreVault::Like(existing),
        "Personal",
        &mut out,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let restored = out.workspaces[0].0;
    assert_ne!(restored, existing);
    // Nothing merged into the original.
    assert_eq!(d.snapshot(existing).unwrap().hosts.len(), 1);
    assert_eq!(d.snapshot(restored).unwrap().hosts.len(), 1);
    // Same master password as the workspace it was made like.
    assert_eq!(d.header(restored), d.header(existing));
    d.lock_all();
    let h = d.header(restored).unwrap().clone();
    let v = PasswordUnlocker::new("home password!".into())
        .unlock(&h)
        .unwrap();
    d.unlock_with(restored, v).unwrap();
    assert_eq!(d.snapshot(restored).unwrap().credentials.len(), 1);
}

#[test]
fn restored_names() {
    let taken = vec!["Home".to_string(), "home (restored)".to_string()];
    assert_eq!(restored_name("Lab", &taken), "Lab");
    assert_eq!(restored_name("Home", &taken), "Home (restored 2)");
    let long = "x".repeat(64);
    let n = restored_name(&long, std::slice::from_ref(&long));
    assert_eq!(n.chars().count(), 64);
    assert!(n.ends_with(" (restored)"));
    // Two workspaces with one name in the backup get different names.
    let mut b = AppBackup::new(0);
    for _ in 0..2 {
        b.workspaces.push(opnterm_core::backup::BackupWorkspace {
            name: "Lab".into(),
            defaults: HostSettings::default(),
            bundle: opnterm_core::export::export_bundle(
                &Default::default(),
                &Default::default(),
                true,
            ),
        });
    }
    let plan = plan_restore(&b, &[], &[], &[], false);
    assert_eq!(plan.workspaces[0].name, "Lab");
    assert_eq!(plan.workspaces[1].name, "Lab (restored)");
}

#[test]
fn empty_backup_on_first_launch_still_makes_a_workspace() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let b = AppBackup::new(0);
    let plan = plan_restore(&b, &[], &[], &[], true);
    assert!(!plan.replace_settings, "nothing to replace");
    let (vault, header, _) = create_vault("new master password", KDF).unwrap();
    let mut out = RestoreOutcome::default();
    restore_workspaces(
        &mut d,
        &b,
        &plan,
        RestoreVault::Fresh(vault, header),
        "Personal",
        &mut out,
    );
    assert_eq!(d.workspaces().len(), 1);
    assert_eq!(d.workspaces()[0].name, "Personal");
}

fn profile(id: &str, name: &str) -> opnterm_highlight::Profile {
    let mut p = builtin_profiles()[0].clone();
    p.id = id.into();
    p.name = name.into();
    p
}

#[test]
fn profiles_skip_if_exists_unless_identical() {
    let src = tempfile::tempdir().unwrap();
    let mut lib = ProfileLibrary::load(src.path());
    lib.save(profile("mine", "Mine")).unwrap();
    lib.save(profile("same", "Same")).unwrap();
    lib.save(profile("clash", "Clash A")).unwrap();
    let mut backup = AppBackup::new(0);
    backup.highlight_profiles = backup_profiles(&lib);
    backup.highlight_profiles.push(BackupProfile {
        id: "broken".into(),
        toml: "not toml [[".into(),
    });

    let dst = tempfile::tempdir().unwrap();
    let mut here = ProfileLibrary::load(dst.path());
    here.save(profile("same", "Same")).unwrap();
    here.save(profile("clash", "Clash B")).unwrap();
    let plan = plan_restore(&backup, &[], &backup_profiles(&here), &[], false);
    let action = |id: &str| plan.profiles.iter().find(|p| p.0 == id).unwrap().1.clone();
    assert_eq!(action("mine"), ItemAction::Add);
    assert_eq!(action("same"), ItemAction::AlreadyThere);
    assert_eq!(action("clash"), ItemAction::KeepExisting);
    assert!(matches!(action("broken"), ItemAction::Invalid(_)));

    let mut out = RestoreOutcome::default();
    restore_profiles(&mut here, &backup, &plan, &mut out);
    assert_eq!(out.profiles_added, 1);
    let reloaded = ProfileLibrary::load(dst.path());
    assert_eq!(reloaded.get("mine").unwrap().name, "Mine");
    assert_eq!(reloaded.get("clash").unwrap().name, "Clash B", "kept");
    assert_eq!(
        to_toml(reloaded.get("mine").unwrap()),
        to_toml(&profile("mine", "Mine"))
    );
}

/// A valid skin.toml (the built-in Default Dark) named `name`.
fn skin_toml(name: &str) -> String {
    use opnterm_skin::package::{SkinSource, read_package, write_package};
    let bytes = write_package(&SkinSource::Builtin(opnterm_skin::Builtin::DefaultDark)).unwrap();
    let toml = read_package(&bytes)
        .unwrap()
        .files
        .into_iter()
        .find(|f| f.0 == "skin.toml")
        .map(|f| String::from_utf8(f.1).unwrap())
        .unwrap();
    toml.replacen("name = \"Default Dark\"", &format!("name = \"{name}\""), 1)
}

fn write_skin_dir(root: &std::path::Path, id: &str, name: &str) {
    let d = root.join(id).join("fonts");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(root.join(id).join("skin.toml"), skin_toml(name)).unwrap();
    std::fs::write(d.join("f.ttf"), [0u8, 1, 2]).unwrap();
}

#[test]
fn skins_skip_if_exists_unless_identical() {
    let src = tempfile::tempdir().unwrap();
    for (id, name) in [("neon", "Neon"), ("same", "Same"), ("clash", "Clash one")] {
        write_skin_dir(src.path(), id, name);
    }
    // An install in progress is not a skin; a folder breaking the package
    // rules is left out and reported.
    std::fs::create_dir_all(src.path().join(".installing-x")).unwrap();
    write_skin_dir(src.path(), "junk", "Junk");
    std::fs::write(src.path().join("junk/run.sh"), "rm -rf /").unwrap();
    let (skins, skipped) = read_skins(src.path());
    assert_eq!(skipped, vec!["junk".to_string()]);
    assert_eq!(
        skins.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["clash", "neon", "same"]
    );
    let mut backup = AppBackup::new(0);
    backup.skins = skins;
    let hostile = |id: &str, files: Vec<(&str, Vec<u8>)>| BackupSkin {
        id: id.into(),
        files: files
            .into_iter()
            .map(|(p, d)| BackupFile {
                path: p.into(),
                data: d,
            })
            .collect(),
    };
    let ok_toml = skin_toml("Evil").into_bytes();
    backup.skins.push(hostile(
        "evil",
        vec![("skin.toml", ok_toml.clone()), ("../../outside", vec![1])],
    ));
    backup.skins.push(hostile(
        "evil2",
        vec![
            ("skin.toml", ok_toml.clone()),
            ("fonts/a\u{7}.ttf", vec![1]),
        ],
    ));
    backup.skins.push(hostile(
        "evil3",
        vec![("skin.toml", ok_toml.clone()), ("fonts/c:a.ttf", vec![1])],
    ));
    backup.skins.push(hostile(
        "evil4",
        vec![("skin.toml", ok_toml.clone()), ("payload.dylib", vec![1])],
    ));
    backup.skins.push(hostile(
        "evil5",
        vec![("skin.toml", b"not a skin".to_vec())],
    ));
    let many: Vec<(String, Vec<u8>)> = (0..40)
        .map(|i| (format!("fonts/f{i}.ttf"), vec![0u8]))
        .collect();
    let mut big = hostile("evil6", vec![("skin.toml", ok_toml.clone())]);
    big.files.extend(
        many.into_iter()
            .map(|(p, d)| BackupFile { path: p, data: d }),
    );
    backup.skins.push(big);
    backup.skins.push(hostile(
        "evil7",
        vec![
            ("skin.toml", ok_toml),
            (
                "fonts/huge.ttf",
                vec![0u8; opnterm_skin::package::MAX_FILE_BYTES as usize + 1],
            ),
        ],
    ));

    let dst = tempfile::tempdir().unwrap();
    write_skin_dir(dst.path(), "same", "Same");
    write_skin_dir(dst.path(), "clash", "Clash two");
    let (existing, _) = read_skins(dst.path());
    let plan = plan_restore(&backup, &[], &[], &existing, false);
    let action = |id: &str| plan.skins.iter().find(|p| p.0 == id).unwrap().1.clone();
    assert_eq!(action("neon"), ItemAction::Add);
    assert_eq!(action("same"), ItemAction::AlreadyThere);
    assert_eq!(action("clash"), ItemAction::KeepExisting);
    for id in ["evil", "evil2", "evil3", "evil4", "evil5", "evil6", "evil7"] {
        assert!(matches!(action(id), ItemAction::Invalid(_)), "{id}");
    }

    let mut out = RestoreOutcome::default();
    restore_skins(dst.path(), &backup, &plan, &mut out);
    assert_eq!(out.skins_added, 1, "{:?}", out.errors);
    assert_eq!(
        std::fs::read(dst.path().join("neon/fonts/f.ttf")).unwrap(),
        [0, 1, 2]
    );
    assert!(
        std::fs::read_to_string(dst.path().join("clash/skin.toml"))
            .unwrap()
            .contains("Clash two")
    );
    assert!(!dst.path().parent().unwrap().join("outside").exists());
    for id in ["evil", "evil2", "evil3", "evil4", "evil5", "evil6", "evil7"] {
        assert!(!dst.path().join(id).exists(), "{id}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &str| {
            std::fs::metadata(dst.path().join(p))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode("neon"), 0o700);
        assert_eq!(mode("neon/fonts"), 0o700);
        assert_eq!(mode("neon/skin.toml"), 0o600);
    }
    // Even a plan that says Add never installs a hostile skin.
    let mut forced = plan.clone();
    for s in &mut forced.skins {
        s.1 = ItemAction::Add;
    }
    let mut out = RestoreOutcome::default();
    restore_skins(dst.path(), &backup, &forced, &mut out);
    assert_eq!(out.skins_added, 0);
    assert!(!dst.path().join("evil4").exists());
}

#[test]
fn settings_replace_follows_the_checkbox() {
    let d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let backup = backup_of(&d);
    let first = plan_restore(&backup, &[], &[], &[], true);
    let later = plan_restore(&backup, &[], &[], &[], false);
    assert!(first.has_settings && first.replace_settings);
    assert!(later.has_settings && !later.replace_settings);
    let mut none = backup.clone();
    none.settings = None;
    let p = plan_restore(&none, &[], &[], &[], true);
    assert!(!p.has_settings && !p.replace_settings);
    assert!(p.notes().iter().any(|n| n.contains("no settings")));
}

#[test]
fn invalid_name_is_explained() {
    let mut b = AppBackup::new(0);
    b.workspaces.push(opnterm_core::backup::BackupWorkspace {
        name: "   ".into(),
        defaults: HostSettings::default(),
        bundle: opnterm_core::export::export_bundle(&Default::default(), &Default::default(), true),
    });
    let plan = plan_restore(&b, &[], &[], &[], false);
    assert_eq!(plan.workspaces[0].name, "Restored workspace");
    assert_eq!(plan.workspaces[0].renamed, Some(Renamed::Invalid));
    assert!(plan.notes()[0].contains("cannot use"));
    assert!(!plan.notes()[0].contains("already here"));
}

#[test]
fn failed_import_leaves_no_workspace() {
    let mut src = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    home(&mut src);
    let mut backup = backup_of(&src);
    // A bundle this version cannot import.
    backup.workspaces[0].bundle.format = 999;
    let plan = plan_restore(&backup, &[], &[], &[], true);

    // First launch: the failed workspace is removed, the vault is kept
    // in an empty fallback workspace.
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let (vault, header, _) = create_vault("new master password", KDF).unwrap();
    let mut out = RestoreOutcome::default();
    let left = restore_workspaces(
        &mut d,
        &backup,
        &plan,
        RestoreVault::Fresh(vault, header),
        "Personal",
        &mut out,
    );
    assert!(left.is_none());
    assert!(out.workspaces.is_empty());
    assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
    assert_eq!(
        d.workspaces()
            .iter()
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>(),
        ["Personal"]
    );

    // Later: nothing is added.
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let like = home(&mut d);
    let mut out = RestoreOutcome::default();
    restore_workspaces(
        &mut d,
        &backup,
        &plan,
        RestoreVault::Like(like),
        "Personal",
        &mut out,
    );
    assert!(out.workspaces.is_empty());
    assert_eq!(d.workspaces().len(), 1);
}

#[test]
fn a_new_password_applies_to_every_restored_workspace() {
    let mut d = AppData::new(Store::open_in_memory().unwrap()).unwrap();
    let existing = home(&mut d);
    let other = d
        .create_local_workspace("Other", "other password!", KDF)
        .unwrap()
        .0;
    let backup = backup_of(&d);
    let names: Vec<String> = d.workspaces().iter().map(|w| w.name.clone()).collect();
    let plan = plan_restore(&backup, &names, &[], &[], false);
    let mut out = RestoreOutcome::default();
    restore_workspaces(
        &mut d,
        &backup,
        &plan,
        RestoreVault::Like(existing),
        "Personal",
        &mut out,
    );
    assert_eq!(out.workspaces.len(), 2);
    let other_header = d.header(other).unwrap().clone();

    // Change the password from one restored workspace.
    let restored = out.workspaces[0].0;
    let h = d.header(restored).unwrap().clone();
    let v = PasswordUnlocker::new("home password!".into())
        .unlock(&h)
        .unwrap();
    let new_header = v.change_password(&h, "a brand new password").unwrap();
    d.set_vault_header(restored, new_header).unwrap();
    for w in [existing, restored, out.workspaces[1].0] {
        let h = d.header(w).unwrap();
        assert!(
            h.unlock("home password!").is_err(),
            "old password still works"
        );
        assert!(h.unlock("a brand new password").is_ok());
    }
    // A workspace with its own vault is untouched.
    assert_eq!(d.header(other), Some(&other_header));
}

#[test]
fn backup_file_is_written_atomically_and_privately() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("OpnTerm-backup.opnbackup");
    std::fs::write(&path, b"old").unwrap();
    write_backup_file(&path, b"new contents").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"new contents");
    // No temporary file is left behind.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    // A folder that does not exist: an error, nothing written.
    assert!(write_backup_file(&dir.path().join("missing/x.opnbackup"), b"x").is_err());
    assert_eq!(read_backup_file(&path).unwrap(), b"new contents");
}

#[test]
fn oversized_backup_file_is_refused_before_reading() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("huge.opnbackup");
    let f = std::fs::File::create(&path).unwrap();
    // Sparse: no real disk space is used.
    f.set_len(MAX_BACKUP_FILE_BYTES + 1).unwrap();
    let e = read_backup_file(&path).unwrap_err();
    assert!(e.contains("too large"), "{e}");
}

#[test]
fn security_settings_are_listed() {
    let current = Settings::default();
    assert!(security_setting_changes(&current, &current).is_empty());
    let backup = Settings {
        auto_lock_minutes: 0,
        lock_on_sleep: false,
        update_check: false,
        auto_update: true,
        ..Settings::default()
    };
    let lines = security_setting_changes(&current, &backup);
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines[0].contains("never"));
    assert!(lines[1].contains("sleeps"));
}

#[test]
fn discovery_data_stays_out_of_snapshots_exports_and_backups() {
    use opnterm_core::discovery_store::DiscoveryDb;
    use opnterm_core::export::{ExportOptions, Selection, export};

    // Distinctive values, so a leak anywhere shows up as a substring.
    const MARKS: [&str; 5] = [
        "10.77.66.0/24",
        "de:ad:be:ef:77:66",
        "mark-wifi-7766",
        "mark-device-key-7766",
        "mark-device-name-7766",
    ];
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db.sqlite")).unwrap();
    let path = store.discovery_path().unwrap();
    let mut d = AppData::new(store).unwrap();
    let ws = home(&mut d);

    let db = DiscoveryDb::open(&path).unwrap();
    let net = db
        .add_network(MARKS[0], Some(MARKS[1]), Some(MARKS[2]), 1_700_000_000_000)
        .unwrap();
    db.rename_network(net, Some("mark-network-name-7766"))
        .unwrap();
    db.save_device(net, MARKS[3], &serde_json::json!({ "name": MARKS[4] }))
        .unwrap();
    assert_eq!(db.networks().unwrap()[0].devices, 1);

    let check = |what: &str, text: &str| {
        // The output is not empty: the workspace's own host is there.
        assert!(text.contains("router"), "{what} has the workspace's data");
        for m in MARKS.iter().chain(&["mark-network-name-7766"]) {
            assert!(!text.contains(m), "{what} leaks Discovery data: {m}");
        }
    };

    // The workspace snapshot that sync, export and backup are built from.
    let snap = d.snapshot(ws).unwrap();
    check("snapshot", &format!("{snap:?}"));

    // A workspace export, unencrypted so its bytes can be searched.
    let bytes = export(
        snap,
        &Selection::default(),
        &ExportOptions {
            include_secrets: false,
            passphrase: None,
        },
    )
    .unwrap();
    check("export", &String::from_utf8_lossy(&bytes));

    // The whole-app backup, as written (before encryption) and as read back.
    let backup = backup_of(&d);
    check("backup", &serde_json::to_string(&backup).unwrap());
    let read = read_backup(&write_backup(&backup, PASS).unwrap(), PASS).unwrap();
    check("restored backup", &serde_json::to_string(&read).unwrap());
}
