// SPDX-License-Identifier: GPL-3.0-or-later
//! What the web page does without the app's store: reading an SSH config
//! from its text, and planning a workspace import against the records it
//! already has.
use opnterm_core::export::{
    ConflictPolicy, ExportOptions, Selection, export, plan_import, read_export,
};
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::{CredentialChoice, Folder, Host, HostSettings, Protocol, SortMode};
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::secret::Secret;
use opnterm_core::ssh_config::read_ssh_config_text;
use opnterm_core::ssh_config_import::{SignIn, config_rows, ssh_config_plan};
use std::path::Path;

fn host(ws: WorkspaceId, name: &str, address: &str, folder: Option<FolderId>) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: address.into(),
        port: None,
        order_key: OrderKey::between(None, None),
        settings: HostSettings::default(),
    }
}

#[test]
fn config_text_lists_includes_instead_of_reading_them() {
    let text = "Include config.d/*\n\
                Host web\n  HostName 10.0.0.5\n  User admin\n  Port 2222\n\
                Host db\n  HostName db.example.com\n  ProxyJump web\n\
                Host *\n  IdentityFile ~/.ssh/id_work\n";
    let c = read_ssh_config_text(text, Path::new("~"), "me");
    let names: Vec<&str> = c.hosts.iter().map(|h| h.alias.as_str()).collect();
    assert_eq!(names, ["web", "db"]);
    assert_eq!(c.hosts[0].port, Some(2222));
    assert!(
        c.notes
            .iter()
            .any(|n| n.starts_with("Include config.d/* was not read"))
    );

    // In the browser no key file can be read: every row asks for the
    // password, and the jump host in the file is used.
    let ws = WorkspaceId::new();
    let snap = WorkspaceSnapshot {
        hosts: vec![host(ws, "old", "db.example.com", None)],
        ..Default::default()
    };
    let rows = config_rows(&c, &snap, Path::new("~"), "me", |_| None);
    assert!(rows.iter().all(|r| r.sign_in == SignIn::Password));
    assert_eq!(rows[1].user, "me");
    assert_eq!(rows[1].existing.as_deref(), Some("old"));
    assert!(rows[0].selected && !rows[1].selected);
    let (creds, hosts) =
        ssh_config_plan(&rows, ws, None, &snap, |_| unreachable!("no key file")).unwrap();
    assert_eq!(creds.len(), 1);
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].name, "web");
    assert!(hosts[0].order_key > snap.hosts[0].order_key);
    assert_eq!(
        hosts[0].settings.credential,
        CredentialChoice::Saved(creds[0].id)
    );
}

#[test]
fn an_export_plans_into_another_workspace() {
    let from = WorkspaceId::new();
    let folder = Folder {
        id: FolderId::new(),
        workspace: from,
        parent: None,
        name: "Lab".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::between(None, None),
        defaults: HostSettings::default(),
    };
    let snap = WorkspaceSnapshot {
        hosts: vec![
            host(from, "web", "10.0.0.5", Some(folder.id)),
            host(from, "db", "10.0.0.6", None),
        ],
        folders: vec![folder.clone()],
        ..Default::default()
    };
    let opts = ExportOptions {
        include_secrets: false,
        passphrase: Some(Secret::from("a long passphrase")),
    };
    let bytes = export(&snap, &Selection::default(), &opts).unwrap();
    assert!(read_export(&bytes, None).is_err());
    let bundle = read_export(&bytes, Some("a long passphrase")).unwrap();

    // Into a workspace that already has "db" at the same address.
    let to = WorkspaceId::new();
    let existing = WorkspaceSnapshot {
        hosts: vec![host(to, "db", "10.0.0.6", None)],
        ..Default::default()
    };
    let plan = plan_import(
        bundle.clone(),
        &existing,
        to,
        None,
        ConflictPolicy::KeepBoth,
        false,
    )
    .unwrap();
    assert_eq!(plan.preview.conflicts.len(), 1);
    assert_eq!(plan.folders.len(), 1);
    assert_ne!(plan.folders[0].id, folder.id);
    let mut names: Vec<&str> = plan.hosts.iter().map(|h| h.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["db (imported)", "web"]);
    assert!(plan.hosts.iter().all(|h| h.workspace == to));
    let web = plan.hosts.iter().find(|h| h.name == "web").unwrap();
    assert_eq!(web.folder, Some(plan.folders[0].id));

    let skip = plan_import(bundle, &existing, to, None, ConflictPolicy::Skip, false).unwrap();
    assert_eq!(skip.hosts.len(), 1);
}

/// The web page's browser test (`tests/web/w15_import.py`) imports this
/// file, made by the app's export code: a folder "App lab" with two hosts
/// (one with its own saved password) and a snippet, sealed with
/// [`FIXTURE_PASSPHRASE`]. Run with `OPNTERM_WRITE_FIXTURE=1` to make it
/// again.
const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/web/fixtures/app-workspace.opnterm"
);
const FIXTURE_PASSPHRASE: &str = "app export passphrase";

#[test]
fn the_app_made_export_for_the_browser_test() {
    use opnterm_core::model::{Credential, CredentialKind, Snippet};
    if std::env::var_os("OPNTERM_WRITE_FIXTURE").is_some() {
        let ws = WorkspaceId::new();
        let folder = Folder {
            id: FolderId::new(),
            workspace: ws,
            parent: None,
            name: "App lab".into(),
            sort_mode: SortMode::Custom,
            order_key: OrderKey::between(None, None),
            defaults: HostSettings::default(),
        };
        let web = host(ws, "app-web", "10.20.0.5", Some(folder.id));
        let mut db = host(ws, "app-db", "10.20.0.6", Some(folder.id));
        db.order_key = OrderKey::between(Some(&web.order_key), None);
        db.settings.credential = CredentialChoice::Own(Box::new(Credential {
            notes: String::new(),
            id: Default::default(),
            workspace: ws,
            name: "Just this host".into(),
            username: "dba".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: Secret::from("app db password"),
            },
        }));
        let snap = WorkspaceSnapshot {
            folders: vec![folder],
            hosts: vec![web, db],
            snippets: vec![Snippet {
                save_output: false,
                hosts: Vec::new(),
                id: Default::default(),
                workspace: ws,
                name: "disk usage".into(),
                body: "df -h".into(),
                profile: None,
                order_key: OrderKey::between(None, None),
                folder: String::new(),
            }],
            ..Default::default()
        };
        let opts = ExportOptions {
            include_secrets: true,
            passphrase: Some(Secret::from(FIXTURE_PASSPHRASE)),
        };
        let bytes = export(&snap, &Selection::default(), &opts).unwrap();
        std::fs::create_dir_all(Path::new(FIXTURE).parent().unwrap()).unwrap();
        std::fs::write(FIXTURE, bytes).unwrap();
    }
    let bytes = std::fs::read(FIXTURE).unwrap();
    let b = read_export(&bytes, Some(FIXTURE_PASSPHRASE)).unwrap();
    assert_eq!(b.folders[0].name, "App lab");
    let mut names: Vec<&str> = b.hosts.iter().map(|h| h.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["app-db", "app-web"]);
    assert_eq!(b.snippets[0].body, "df -h");
    assert!(b.needs_secret.is_empty());
}

/// The browser test `tests/web/w16_backup.py` restores this backup, made
/// by the app's backup code: "Lab" (a name the test account has, so it
/// comes back as "Lab (restored)") with a host that signs in to the SSH
/// fixture through a saved credential, and "Field kit"; with a
/// highlighting profile and settings, which the page leaves out. Sealed
/// with [`BACKUP_PASSPHRASE`]; `OPNTERM_WRITE_FIXTURE=1` makes it again.
const BACKUP_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/web/fixtures/app-backup.opnbackup"
);
const BACKUP_PASSPHRASE: &str = "app backup passphrase";

#[test]
fn the_app_made_backup_for_the_browser_test() {
    use opnterm_core::backup::{
        AppBackup, BackupProfile, BackupWorkspace, read_backup, write_backup,
    };
    use opnterm_core::export::export_bundle;
    use opnterm_core::ids::CredentialId;
    use opnterm_core::model::{Credential, CredentialKind, Inheritable};
    if std::env::var_os("OPNTERM_WRITE_FIXTURE").is_some() {
        let lab = WorkspaceId::new();
        let login = Credential {
            notes: String::new(),
            id: CredentialId::new(),
            workspace: lab,
            name: "Fixture login".into(),
            username: "opnterm".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: Secret::from("opnterm"),
            },
        };
        let mut modern = host(lab, "backup-modern", "127.0.0.1", None);
        modern.port = Some(2222);
        modern.settings.credential = CredentialChoice::Saved(login.id);
        let lab_snap = WorkspaceSnapshot {
            hosts: vec![modern],
            credentials: vec![login],
            ..Default::default()
        };
        let kit = WorkspaceId::new();
        let kit_snap = WorkspaceSnapshot {
            hosts: vec![host(kit, "field-router", "10.40.0.1", None)],
            ..Default::default()
        };
        let mut b = AppBackup::new(1_764_806_400);
        b.workspaces = vec![
            BackupWorkspace {
                name: "Lab".into(),
                defaults: HostSettings {
                    scrollback: Inheritable::Value(4000),
                    ..HostSettings::default()
                },
                bundle: export_bundle(&lab_snap, &Selection::default(), true),
            },
            BackupWorkspace {
                name: "Field kit".into(),
                defaults: HostSettings::default(),
                bundle: export_bundle(&kit_snap, &Selection::default(), true),
            },
        ];
        b.settings = Some("{\"version\":1}".into());
        b.highlight_profiles.push(BackupProfile {
            id: "mine".into(),
            toml: "id = \"mine\"\nname = \"Mine\"\n".into(),
        });
        let bytes = write_backup(&b, BACKUP_PASSPHRASE).unwrap();
        std::fs::write(BACKUP_FIXTURE, bytes).unwrap();
    }
    let b = read_backup(&std::fs::read(BACKUP_FIXTURE).unwrap(), BACKUP_PASSPHRASE).unwrap();
    let names: Vec<&str> = b.workspaces.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["Lab", "Field kit"]);
    assert_eq!(b.workspaces[0].bundle.hosts[0].name, "backup-modern");
    assert_eq!(b.highlight_profiles.len(), 1);
}

/// The browser test `tests/web/w17_dead_ends.py` restores this backup,
/// made by the app's backup code, for what used to send people to the app:
/// "Dead ends" has "cred-gone", signing in with the saved credential "Soon
/// gone" that the test deletes, and "old-switch" with a custom SSH
/// algorithm set (legacy on, only diffie-hellman-group1-sha1 for key
/// exchange) that the SSH fixture refuses; "Key changed" has "old-key",
/// whose saved host key is not the fixture's. Sealed with
/// [`DEAD_ENDS_PASSPHRASE`]; `OPNTERM_WRITE_FIXTURE=1` makes it again.
const DEAD_ENDS_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/web/fixtures/dead-ends.opnbackup"
);
const DEAD_ENDS_PASSPHRASE: &str = "dead ends passphrase";

#[test]
fn the_dead_ends_backup_for_the_browser_test() {
    use opnterm_core::algorithms::{AlgKind, AlgorithmPolicy, SshAlgorithm};
    use opnterm_core::backup::{AppBackup, BackupWorkspace, read_backup, write_backup};
    use opnterm_core::export::export_bundle;
    use opnterm_core::ids::CredentialId;
    use opnterm_core::model::{Credential, CredentialKind, Inheritable};
    use opnterm_core::repo::KnownHostEntry;
    if std::env::var_os("OPNTERM_WRITE_FIXTURE").is_some() {
        let password = |ws: WorkspaceId, name: &str| Credential {
            notes: String::new(),
            id: CredentialId::new(),
            workspace: ws,
            name: name.into(),
            username: "opnterm".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: Secret::from("opnterm"),
            },
        };
        let fixture = |ws: WorkspaceId, name: &str| {
            let mut h = host(ws, name, "127.0.0.1", None);
            h.port = Some(2222);
            h
        };
        let ends = WorkspaceId::new();
        let (gone, login) = (password(ends, "Soon gone"), password(ends, "Fixture login"));
        let mut cred_gone = fixture(ends, "cred-gone");
        cred_gone.settings.credential = CredentialChoice::Saved(gone.id);
        let mut old_switch = fixture(ends, "old-switch");
        old_switch.order_key = OrderKey::between(Some(&cred_gone.order_key), None);
        old_switch.settings.credential = CredentialChoice::Saved(login.id);
        let mut set = AlgorithmPolicy::with_legacy();
        set.enabled
            .retain(|a| a.kind() != AlgKind::Kex || *a == SshAlgorithm::DhGroup1Sha1);
        old_switch.settings.algorithms = Inheritable::Value(set);
        let ends_snap = WorkspaceSnapshot {
            hosts: vec![cred_gone, old_switch],
            credentials: vec![gone, login],
            ..Default::default()
        };
        let changed = WorkspaceId::new();
        let own = password(changed, "Just this host");
        let mut old_key = fixture(changed, "old-key");
        old_key.settings.credential = CredentialChoice::Own(Box::new(own));
        let changed_snap = WorkspaceSnapshot {
            hosts: vec![old_key],
            known_hosts: vec![KnownHostEntry {
                host: "127.0.0.1".into(),
                port: 2222,
                algorithm: "ssh-ed25519".into(),
                fingerprint_sha256: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            }],
            ..Default::default()
        };
        let mut b = AppBackup::new(1_764_806_400);
        b.workspaces = vec![
            BackupWorkspace {
                name: "Dead ends".into(),
                defaults: HostSettings::default(),
                bundle: export_bundle(&ends_snap, &Selection::default(), true),
            },
            BackupWorkspace {
                name: "Key changed".into(),
                defaults: HostSettings::default(),
                bundle: export_bundle(&changed_snap, &Selection::default(), true),
            },
        ];
        let bytes = write_backup(&b, DEAD_ENDS_PASSPHRASE).unwrap();
        std::fs::write(DEAD_ENDS_FIXTURE, bytes).unwrap();
    }
    let b = read_backup(
        &std::fs::read(DEAD_ENDS_FIXTURE).unwrap(),
        DEAD_ENDS_PASSPHRASE,
    )
    .unwrap();
    let names: Vec<&str> = b.workspaces.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["Dead ends", "Key changed"]);
    assert_eq!(b.workspaces[1].bundle.known_hosts.len(), 1);
}
