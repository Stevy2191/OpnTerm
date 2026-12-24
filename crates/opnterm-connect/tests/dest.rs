// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving to backup destinations (#21) against the fixtures of
//! `tests/fixtures/compose.yml`: Samba on 4445 (shares `backups` and
//! `full`, a 256 KiB disk) and the sshd on 2222; opnterm / opnterm.

use std::sync::Arc;

use futures::future::BoxFuture;
use opnterm_connect::dest::{Access, open};
use opnterm_connect::{CredentialPrompter, NeverPrompt, Target, open_client};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::destinations::{Destination, Keep, Place, Saved, new_destination};
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::output_name::NameVars;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;
use zeroize::Zeroizing;

const SMB: &str = "127.0.0.1:4445";

fn smb_dest(share: &str, path: &str, pattern: &str, keep: Keep, only_changed: bool) -> Destination {
    Destination {
        pattern: pattern.into(),
        keep,
        only_changed,
        ..new_destination(
            WorkspaceId::new(),
            "NAS",
            Place::Smb {
                server: SMB.into(),
                share: share.into(),
                path: path.into(),
                credential: None,
            },
        )
    }
}

fn smb_login(password: &str) -> Access {
    Access::Smb {
        username: "opnterm".into(),
        domain: String::new(),
        password: Zeroizing::new(password.into()),
    }
}

fn vars(host: &str, time: &str) -> NameVars {
    NameVars {
        host: host.into(),
        folder: vec![],
        date: "2026-12-09".into(),
        time: time.into(),
        job: "Backup".into(),
        file: "running-config.txt".into(),
    }
}

/// The names in a folder of the share, sorted.
async fn smb_ls(share: &str, dir: &str) -> Vec<String> {
    let mut c = smb2::connect(SMB, "opnterm", "opnterm").await.unwrap();
    let mut t = c.connect_share(share).await.unwrap();
    let mut v: Vec<String> = c
        .list_directory(&mut t, dir)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .filter(|n| n != "." && n != "..")
        .collect();
    v.sort();
    v
}

async fn smb_read(share: &str, path: &str) -> Vec<u8> {
    let mut c = smb2::connect(SMB, "opnterm", "opnterm").await.unwrap();
    let mut t = c.connect_share(share).await.unwrap();
    c.read_file_pipelined(&mut t, path).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs docker"]
async fn smb_saves_keeps_the_last_two_and_skips_an_unchanged_config() {
    let root = format!("run-{}", DestinationId::new().0.simple());
    let d = smb_dest(
        "backups",
        &format!("{root}/switches"),
        "{job}/{host}/{date}_{time}.cfg",
        Keep::Last(2),
        true,
    );
    let mut c = open(&d, smb_login("opnterm")).await.unwrap();
    for (i, t) in ["10-00-00", "11-00-00", "12-00-00"].iter().enumerate() {
        let s = c
            .save(
                &vars("core-1", t),
                format!("hostname core-1\n! {i}\n").as_bytes(),
            )
            .await
            .unwrap();
        assert!(matches!(s, Saved::Written { .. }), "{s:?}");
    }
    // The same config again: nothing written.
    let s = c
        .save(&vars("core-1", "13-00-00"), b"hostname core-1\n! 2\n")
        .await
        .unwrap();
    assert_eq!(
        s,
        Saved::Unchanged {
            same_as: "Backup/core-1/2026-12-09_12-00-00.cfg".into()
        }
    );
    // Another switch beside it.
    c.save(&vars("core-2", "10-00-00"), b"hostname core-2\n")
        .await
        .unwrap();
    c.close().await;

    let dir = format!("{root}/switches/Backup");
    assert_eq!(smb_ls("backups", &dir).await, ["core-1", "core-2"]);
    assert_eq!(
        smb_ls("backups", &format!("{dir}/core-1")).await,
        ["2026-12-09_11-00-00.cfg", "2026-12-09_12-00-00.cfg"]
    );
    assert_eq!(
        smb_read("backups", &format!("{dir}/core-1/2026-12-09_12-00-00.cfg")).await,
        b"hostname core-1\n! 2\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs docker"]
async fn smb_a_wrong_password_and_a_full_disk_say_so_and_keep_the_files() {
    let d = smb_dest("backups", "", "{host}.cfg", Keep::All, false);
    let e = open(&d, smb_login("wrong")).await.err().unwrap();
    assert_eq!(e, "The server refused the user name or password.");

    let d = smb_dest("nope", "", "{host}.cfg", Keep::All, false);
    let e = open(&d, smb_login("opnterm")).await.err().unwrap();
    assert!(e.contains("no share named nope"), "{e}");

    let name = format!("full-{}", DestinationId::new().0.simple());
    let d = smb_dest("full", "", &format!("{name}.cfg"), Keep::All, false);
    let mut c = open(&d, smb_login("opnterm")).await.unwrap();
    c.save(&vars("x", "10-00-00"), b"good config\n")
        .await
        .unwrap();
    // Bigger than the 256 KiB disk.
    let big = vec![b'x'; 512 * 1024];
    let e = c.save(&vars("x", "11-00-00"), &big).await.unwrap_err();
    assert_eq!(e, "The destination is full; the earlier files are kept.");
    c.close().await;
    // The good file is there, unchanged, and no half-written one.
    let left: Vec<String> = smb_ls("full", "")
        .await
        .into_iter()
        .filter(|n| n.contains(&name))
        .collect();
    assert_eq!(left, [format!("{name}.cfg")]);
    assert_eq!(
        smb_read("full", &format!("{name}.cfg")).await,
        b"good config\n"
    );
}

/// Trusts every host key, to learn the fixture's key.
struct TrustAll;

impl Prompter for TrustAll {
    fn keyboard_interactive(
        &self,
        _: String,
        _: String,
        _: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        Box::pin(async { None })
    }
    fn confirm_host_key(&self, _: HostKeyStatus) -> BoxFuture<'static, bool> {
        Box::pin(async { true })
    }
}

impl CredentialPrompter for TrustAll {
    fn ask_credentials(
        &self,
        _: &Host,
        _: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }
}

fn target(known_hosts: Vec<KnownHostEntry>) -> Target {
    fn v<T>(value: T) -> Sourced<T> {
        Sourced {
            value,
            source: Source::App,
        }
    }
    let credential = ResolvedCredential::Saved(Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: WorkspaceId::new(),
        name: "c".into(),
        username: "opnterm".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: Secret::from("opnterm"),
        },
    });
    Target::Remote {
        host: Host {
            id: HostId::new(),
            workspace: WorkspaceId::new(),
            folder: None,
            name: "nas".into(),
            protocol: Protocol::Ssh,
            address: "127.0.0.1".into(),
            port: Some(2222),
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        },
        settings: EffectiveSettings {
            credential: v(credential),
            device_profile: v(DeviceProfile::Auto),
            route: v(Route::Direct),
            algorithms: v(AlgorithmPolicy::modern()),
            keepalive_secs: v(30),
            scrollback: v(10_000),
            font_size: v(13.0),
            log_session: v(false),
            tmux: v(false),
            sudo_autofill: v(false),
            metrics: v(true),
            jump_host: v(None),
            serial_line: v(Default::default()),
            proxy_command: v(None),
            network: v(None),
            ignore_mounts: v(Vec::new()),
            keepalive_max_misses: v(3),
            agent_forwarding: v(false),
            use_agent: v(false),
            command_history: v(true),
            on_drop: v(opnterm_core::model::OnDrop::ShowReconnect),
            on_exit: v(opnterm_core::model::OnExit::CloseTab),
            startup_snippet: v(None),
            config_save: v(None),
            su_autofill: v(false),
            status_check_secs: v(None),
            main_mount: v(None),
            container_alerts: v(true),
            job_alerts: v(false),
        },
        known_hosts,
        command: None,
        forwards: Vec::new(),
        jumps: Ok(Vec::new()),
        dialer: Default::default(),
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs docker"]
async fn sftp_replaces_a_file_and_applies_retention() {
    let (client, key) = open_client(&target(Vec::new()), Arc::new(TrustAll))
        .await
        .unwrap();
    client.close().await;
    let t = target(vec![key.expect("a new key")]);
    let root = format!("backups-{}", DestinationId::new().0.simple());
    let mut d = new_destination(
        WorkspaceId::new(),
        "NAS",
        Place::Sftp {
            host: HostId::new(),
            path: format!("~/{root}"),
        },
    );
    d.pattern = "{host}/latest.cfg".into();
    let access = || Access::Sftp {
        target: Box::new(t.clone()),
        prompter: Arc::new(NeverPrompt::new()),
    };
    let mut c = open(&d, access()).await.unwrap();
    c.save(&vars("sw", "10-00-00"), b"one\n").await.unwrap();
    // Replaced in place (SFTP refuses to rename over a file).
    c.save(&vars("sw", "11-00-00"), b"two\n").await.unwrap();
    c.close().await;

    d.pattern = "{host}/{date}_{time}.cfg".into();
    d.keep = Keep::Last(1);
    let mut c = open(&d, access()).await.unwrap();
    c.save(&vars("sw", "10-00-00"), b"a\n").await.unwrap();
    let s = c.save(&vars("sw", "11-00-00"), b"b\n").await.unwrap();
    assert_eq!(
        s,
        Saved::Written {
            path: "sw/2026-12-09_11-00-00.cfg".into(),
            removed: vec!["2026-12-09_10-00-00.cfg".into()],
        }
    );
    c.close().await;

    let (c, _) = open_client(&t, Arc::new(NeverPrompt::new())).await.unwrap();
    let out = c
        .exec_output(&format!(
            "cd ~/{root}/sw && ls -A && cat latest.cfg && cd && rm -rf ~/{root}"
        ))
        .await
        .unwrap();
    c.close().await;
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "2026-12-09_11-00-00.cfg\nlatest.cfg\ntwo\n"
    );
}

#[tokio::test]
async fn a_folder_destination_writes_and_refuses_a_missing_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = new_destination(
        WorkspaceId::new(),
        "Here",
        Place::Folder {
            path: dir.path().to_string_lossy().into_owned(),
        },
    );
    d.pattern = "{job}/{host}.cfg".into();
    let mut c = open(&d, Access::Folder).await.unwrap();
    c.save(&vars("sw", "10-00-00"), b"one").await.unwrap();
    c.save(&vars("sw", "11-00-00"), b"two").await.unwrap();
    c.close().await;
    let p = dir.path().join("Backup").join("sw.cfg");
    assert_eq!(std::fs::read(p).unwrap(), b"two");
    assert_eq!(
        std::fs::read_dir(dir.path().join("Backup"))
            .unwrap()
            .count(),
        1
    );

    d.place = Place::Folder {
        path: dir.path().join("gone").to_string_lossy().into_owned(),
    };
    let e = open(&d, Access::Folder).await.err().unwrap();
    assert!(e.contains("is not there"), "{e}");
}
