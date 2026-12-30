// SPDX-License-Identifier: GPL-3.0-or-later
//! The on-disk data service, first run, unlock, locking and recovery.
mod common;
use common::*;
use opnterm_core::export::{ConflictPolicy, ExportOptions, Selection, export, read_export};
use opnterm_core::model::*;
use opnterm_core::secret::Secret;
use opnterm_state::*;
use opnterm_vault::{RecoveryKey, VaultError};

const PW: &str = "correct horse battery";

#[test]
fn first_run_then_restart_unlock_keeps_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    let (ws_id, recovery) = {
        let mut data = AppData::open(&db).unwrap();
        assert!(data.needs_setup());
        assert_eq!(startup(data.workspaces()), Startup::FirstRun);
        let (id, rk) = data
            .create_workspace("Local", WorkspaceKind::Local, PW, SMALL_KDF)
            .unwrap();
        let w = data.workspace(id).unwrap().clone();
        data.save_host(&host(&w, None, "sw1", 1)).unwrap();
        (id, rk.to_display())
    };

    // Restart: everything is locked until unlocked.
    let mut data = AppData::open(&db).unwrap();
    assert!(!data.needs_setup());
    assert_eq!(startup(data.workspaces()), Startup::Unlock(ws_id));
    assert!(!data.is_unlocked(ws_id));
    assert!(data.snapshot(ws_id).is_none());
    let header = data.header(ws_id).unwrap().clone();
    assert_eq!(
        header.unlock("wrong password!!").err(),
        Some(VaultError::WrongPassword)
    );
    data.unlock_with(ws_id, header.unlock(PW).unwrap()).unwrap();
    assert_eq!(data.snapshot(ws_id).unwrap().hosts[0].name, "sw1");

    // Lock: no reads, no writes.
    let w = data.workspace(ws_id).unwrap().clone();
    assert!(data.lock_all());
    assert!(!data.any_unlocked());
    assert!(data.snapshot(ws_id).is_none());
    assert_eq!(
        data.save_host(&host(&w, None, "sw2", 2)),
        Err(DataError::Locked)
    );
    assert!(data.views()[0].locked);

    // Recovery key unlock, then a forced new password that persists.
    let rk = RecoveryKey::parse(&recovery).unwrap();
    let vault = header.unlock_with_recovery(&rk).unwrap();
    let new_header = vault
        .change_password(&header, "a whole new password")
        .unwrap();
    data.set_vault_header(ws_id, new_header).unwrap();
    data.unlock_with(ws_id, vault).unwrap();
    drop(data);
    let data = AppData::open(&db).unwrap();
    let h = data.header(ws_id).unwrap();
    assert!(h.unlock(PW).is_err());
    assert!(h.unlock("a whole new password").is_ok());
    // The recovery key still works after the change.
    assert!(h.unlock_with_recovery(&rk).is_ok());
}

#[test]
fn setup_flow_requires_stored_confirmation() {
    let mut f = SetupFlow::default();
    assert!(!f.submit("short", "short"));
    assert_eq!(f.error.as_deref(), Some("Use at least 12 characters."));
    assert!(!f.submit("long enough pw", "different pw!!"));
    assert_eq!(f.error.as_deref(), Some("The two passwords do not match."));
    assert!(f.submit("long enough pw", "long enough pw"));
    assert_eq!(f.step, SetupStep::Creating);
    assert!(!f.can_continue());
    f.created(Ok(()));
    assert_eq!(f.step, SetupStep::Recovery { stored: false });
    assert!(!f.can_continue());
    f.toggle_stored();
    assert!(f.can_continue());
    f.toggle_stored();
    assert!(!f.can_continue());

    let mut g = SetupFlow::default();
    assert!(g.submit("long enough pw", "long enough pw"));
    g.created(Err("disk full".into()));
    assert_eq!(g.step, SetupStep::Password);
    assert!(g.error.unwrap().contains("disk full"));

    let text = recovery_file_text("ABCD-EFGH", "Local");
    assert!(text.contains("ABCD-EFGH") && text.contains("Local"));
}

#[test]
fn unlock_flow_password_and_recovery() {
    let mut f = UnlockFlow::default();
    assert!(!f.submit_password(""));
    assert!(f.error.is_some());
    assert!(f.submit_password("x"));
    assert!(f.busy);
    assert!(!f.submit_password("x"), "busy ignores input");
    assert!(!f.unlock_result(Err(VaultError::WrongPassword)));
    assert_eq!(f.error.as_deref(), Some("Wrong password. Try again."));
    assert!(!f.busy);
    assert!(f.submit_password("y"));
    assert!(f.unlock_result(Ok(())));

    let mut f = UnlockFlow::default();
    f.use_recovery();
    assert_eq!(f.step, UnlockStep::Recovery);
    assert!(f.submit_recovery("not a key").is_none());
    assert!(
        f.error
            .as_deref()
            .unwrap()
            .contains("not a valid recovery key")
    );
    let key = RecoveryKey::generate().to_display();
    assert!(f.submit_recovery(&key.to_lowercase()).is_some());
    assert!(!f.unlock_result(Err(VaultError::WrongPassword)));
    assert_eq!(
        f.error.as_deref(),
        Some("That recovery key does not unlock this vault.")
    );
    assert!(f.submit_recovery(&key).is_some());
    // A recovery unlock never closes the dialog: a new password comes first.
    assert!(!f.unlock_result(Ok(())));
    assert_eq!(f.step, UnlockStep::NewPassword);
    assert!(!f.submit_new_password("short", "short"));
    assert!(f.submit_new_password("long enough pw", "long enough pw"));
    assert!(!f.new_password_result(Err("io".into())));
    assert!(f.error.as_deref().unwrap().contains("io"));
    assert!(f.submit_new_password("long enough pw", "long enough pw"));
    assert!(f.new_password_result(Ok(())));

    let mut f = UnlockFlow::default();
    f.use_recovery();
    f.use_password();
    assert_eq!(f.step, UnlockStep::Password);
    assert_eq!(
        unlock_error_text(&VaultError::Malformed, false),
        "The vault data is damaged and cannot be unlocked."
    );
}

#[test]
fn change_password_flow() {
    let mut f = ChangePasswordFlow::default();
    assert!(!f.submit("", "long enough pw", "long enough pw"));
    assert!(!f.submit("old", "short", "short"));
    assert!(f.submit("old", "long enough pw", "long enough pw"));
    f.result(Err(ChangePasswordError::Vault(VaultError::WrongPassword)));
    assert_eq!(f.error.as_deref(), Some("The current password is wrong."));
    assert!(f.submit("old", "long enough pw", "long enough pw"));
    f.result(Ok(()));
    assert!(f.done);
    assert!(!f.submit("old", "long enough pw", "long enough pw"));
}

#[test]
fn import_round_trip_restores_passwords() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = AppData::open(&dir.path().join(DB_FILE)).unwrap();
    let (id, _) = data
        .create_workspace("Local", WorkspaceKind::Local, PW, SMALL_KDF)
        .unwrap();
    let w = data.workspace(id).unwrap().clone();
    let c = cred(
        &w,
        "fixture",
        "opnterm",
        CredentialKind::VaultPassword {
            password: Secret::from("opnterm"),
        },
    );
    data.save_credential(&c).unwrap();
    let mut h = host(&w, None, "sshd", 1);
    h.settings.credential = CredentialChoice::Saved(c.id);
    data.save_host(&h).unwrap();
    let sel = Selection {
        folders: vec![],
        hosts: vec![h.id],
    };
    let opts = export_options(true, "export passphrase", "export passphrase").unwrap();
    let with = export(data.snapshot(id).unwrap(), &sel, &opts).unwrap();
    let without = export(data.snapshot(id).unwrap(), &sel, &ExportOptions::default()).unwrap();
    data.delete(id, h.id.0).unwrap();
    data.delete(id, c.id.0).unwrap();

    // With credentials: passphrase, preview, apply.
    let mut flow = ImportFlow::default();
    flow.file_read("f", Ok(with.clone()), data.snapshot(id).unwrap(), &|_| None);
    assert_eq!(flow.step, ImportStep::Passphrase);
    assert!(flow.submit_passphrase("wrong passphrase"));
    let r = read_export(flow.bytes(), Some("wrong passphrase"));
    flow.bundle_read(r, data.snapshot(id).unwrap());
    assert_eq!(
        flow.error.as_deref(),
        Some("Wrong passphrase, or the file is damaged. Try again.")
    );
    assert_eq!(flow.step, ImportStep::Passphrase);
    assert!(flow.submit_passphrase("export passphrase"));
    let r = read_export(flow.bytes(), Some("export passphrase"));
    flow.bundle_read(r, data.snapshot(id).unwrap());
    assert_eq!(flow.step, ImportStep::Preview);
    let p = flow.preview().unwrap().clone();
    assert_eq!(preview_counts(&p), "1 host, 0 folders, 1 credential");
    assert!(preview_notes(&p).is_empty());
    let bundle = flow.take_bundle().unwrap();
    let r = data
        .import(id, bundle, None, flow.policy, flow.trust_host_keys)
        .map_err(|e| e.to_string());
    flow.applied(r);
    assert_eq!(
        flow.step,
        ImportStep::Done("Imported 1 host, 0 folders, 1 credential.".into())
    );
    let snap = data.snapshot(id).unwrap();
    match &snap.credentials[0].kind {
        CredentialKind::VaultPassword { password } => assert_eq!(password.expose(), "opnterm"),
        k => panic!("unexpected {k:?}"),
    }

    // Without credentials: no passphrase, preview says "needs secret".
    let mut flow = ImportFlow::default();
    flow.file_read("f", Ok(without), data.snapshot(id).unwrap(), &|_| None);
    assert_eq!(flow.step, ImportStep::Preview);
    let p = flow.preview().unwrap();
    assert_eq!(p.needs_secret, 1);
    assert_eq!(p.conflicts.len(), 1);
    assert!(flow.has_conflicts());
    let notes = preview_notes(p);
    assert!(notes[0].contains("1 host has the same name"));
    assert!(notes[1].contains("needs secret"));
}

#[test]
fn import_errors_are_clear() {
    let snap = Default::default();
    let mut flow = ImportFlow::default();
    let mut newer = b"OPNTERM\0".to_vec();
    newer.extend_from_slice(&99u16.to_be_bytes());
    newer.push(0);
    newer.extend_from_slice(b"{}");
    flow.file_read("f", Ok(newer), &snap, &|_| None);
    assert_eq!(
        flow.error.as_deref(),
        Some("This file was made by a newer version of OpnTerm. Update OpnTerm to import it.")
    );
    assert_eq!(flow.step, ImportStep::PickFile);
    flow.file_read("f", Ok(b"hello".to_vec()), &snap, &|_| None);
    assert_eq!(
        flow.error.as_deref(),
        Some(opnterm_core::import_apps::UNKNOWN_FILE_TEXT)
    );
    flow.file_read(
        "f",
        Err(std::io::Error::new(std::io::ErrorKind::NotFound, "gone")),
        &snap,
        &|_| None,
    );
    assert!(flow.error.as_deref().unwrap().contains("gone"));
    assert!(flow.take_bundle().is_none());
}

#[test]
fn export_options_and_overwrite() {
    let o = export_options(false, "x", "y").unwrap();
    assert!(!o.include_secrets && o.passphrase.is_none());
    assert_eq!(
        export_options(true, "short", "short").err().unwrap(),
        "The passphrase needs at least 12 characters."
    );
    assert_eq!(
        export_options(true, "long enough pw", "long enough px")
            .err()
            .unwrap(),
        "The passphrases do not match."
    );
    let o = export_options(true, "long enough pw", "long enough pw").unwrap();
    assert!(o.include_secrets);
    assert!(needs_overwrite_confirm(true, false));
    assert!(!needs_overwrite_confirm(true, true));
    assert!(!needs_overwrite_confirm(false, false));
    let _ = ConflictPolicy::Skip;
}

#[test]
fn import_summary_counts_skipped() {
    use opnterm_core::ids::HostId;
    let p = opnterm_core::export::ImportPreview {
        snippets: 0,
        snippet_duplicates: 0,
        networks: 0,
        network_duplicates: 0,
        scripts: 0,
        script_duplicates: 0,
        folders: 1,
        hosts: 3,
        credentials: 0,
        conflicts: vec![(HostId::new(), HostId::new())],
        needs_secret: 0,
        known_host_mismatches_skipped: 2,
        new_host_keys: 3,
    };
    assert_eq!(
        import_summary(&p, ConflictPolicy::Skip),
        "Imported 2 hosts, 1 folder, 0 credentials. Skipped 1 existing host."
    );
    assert_eq!(
        import_summary(&p, ConflictPolicy::KeepBoth),
        "Imported 3 hosts, 1 folder, 0 credentials."
    );
    let w = mismatch_warning(&p).unwrap();
    assert!(w.starts_with("2 host keys in the file differ"), "{w}");
    assert_eq!(
        trust_host_keys_label(&p).as_deref(),
        Some("Trust the 3 host keys in this file")
    );
    let none = opnterm_core::export::ImportPreview {
        new_host_keys: 0,
        ..p.clone()
    };
    assert!(trust_host_keys_label(&none).is_none());
    // Host keys are not trusted unless the user asks.
    assert!(!ImportFlow::default().trust_host_keys);
    assert_eq!(policy_label(ConflictPolicy::KeepBoth), "Keep both");

    // Networks show only when the file adds some.
    let nets = opnterm_core::export::ImportPreview {
        networks: 3,
        network_duplicates: 1,
        ..p.clone()
    };
    assert_eq!(
        import_summary(&nets, ConflictPolicy::KeepBoth),
        "Imported 3 hosts, 1 folder, 0 credentials, 2 networks."
    );
}

#[test]
fn lock_is_ignored_during_setup() {
    assert!(!lock_allowed(true, false));
    assert!(!lock_allowed(true, true));
    assert!(!lock_allowed(false, false));
    assert!(lock_allowed(false, true));
}

#[test]
fn setup_saves_nothing_until_continue() {
    // The app stores the workspace only on Continue: a vault created but
    // not yet added leaves the store in first-run state.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    let (_vault, _header, _rk) = opnterm_vault::create_vault(PW, SMALL_KDF).unwrap();
    drop(AppData::open(&db).unwrap());
    assert!(AppData::open(&db).unwrap().needs_setup());
}

#[test]
fn database_files_are_private_and_newer_ones_refused() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    let mut data = AppData::open(&db).unwrap();
    data.create_workspace("Local", WorkspaceKind::Local, PW, SMALL_KDF)
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for f in ["opnterm.db", "opnterm.db-wal", "opnterm.db-shm"] {
            let p = dir.path().join(f);
            if p.exists() {
                let mode = std::fs::metadata(&p).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600, "{f}");
            }
        }
    }
    drop(data);
    let newer = dir.path().join("newer.db");
    rusqlite_set_version(&newer, 42);
    let e = AppData::open(&newer).err().unwrap();
    assert_eq!(
        startup_error_text(&e),
        "This data was made by a newer version of OpnTerm. Update OpnTerm to open it."
    );
}

fn rusqlite_set_version(path: &std::path::Path, v: u32) {
    // A store at version 1, then bumped as a future OpnTerm would.
    drop(opnterm_core::store::Store::open(path).unwrap());
    let s = opnterm_core::store::Store::open(path).unwrap();
    s.conn_for_tests()
        .pragma_update(None, "user_version", v)
        .unwrap();
}

#[test]
fn several_workspaces_are_chosen_on_the_dashboard() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    let (home, lab) = {
        let mut data = AppData::open(&db).unwrap();
        let (home, _) = data
            .create_workspace("Home", WorkspaceKind::Local, PW, SMALL_KDF)
            .unwrap();
        let (lab, _) = data
            .create_workspace("Lab", WorkspaceKind::Local, PW, SMALL_KDF)
            .unwrap();
        (home, lab)
    };

    // Restart: nothing is asked; both are offered, locked.
    let mut data = AppData::open(&db).unwrap();
    assert_eq!(startup(data.workspaces()), Startup::Choose);
    let choices = workspace_choices(&data);
    assert_eq!(
        choices
            .iter()
            .map(|c| (c.id, c.name.as_str()))
            .collect::<Vec<_>>(),
        vec![(home, "Home"), (lab, "Lab")]
    );
    assert!(choices.iter().all(|c| !c.unlocked));
    assert!(
        choices
            .iter()
            .all(|c| c.place == opnterm_core::words::THIS_COMPUTER_TITLE)
    );

    let header = data.header(lab).unwrap().clone();
    data.unlock_with(lab, header.unlock(PW).unwrap()).unwrap();
    let choices = workspace_choices(&data);
    assert!(!choices[0].unlocked && choices[1].unlocked);
}

#[test]
fn a_password_change_forgets_the_login_keychain_item() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = AppData::open(&dir.path().join(DB_FILE)).unwrap();
    let (ws, _) = data
        .create_workspace("Local", WorkspaceKind::Local, PW, SMALL_KDF)
        .unwrap();
    assert_eq!(data.login_unlock_workspaces(&[]), vec![ws]);
    assert!(data.login_unlock_workspaces(&[ws]).is_empty());
    opnterm_vault::login_unlock::store(ws.0, PW).unwrap();
    assert!(opnterm_vault::login_unlock::has(ws.0));

    let header = data.header(ws).unwrap().clone();
    let vault = header.unlock(PW).unwrap();
    let new_header = vault
        .change_password(&header, "another long password")
        .unwrap();
    data.set_vault_header(ws, new_header).unwrap();
    assert!(
        !opnterm_vault::login_unlock::has(ws.0),
        "the old password must not stay in the keychain"
    );
}
