// SPDX-License-Identifier: GPL-3.0-or-later
//! The Credentials page's shared model: rows, filter, detail, duplicate
//! name, notes, and the install-on-a-host command.

use opnterm_core::credentials::*;
use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::secret::Secret;
use std::path::PathBuf;

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Home".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn cred(w: &Workspace, name: &str, user: &str, kind: CredentialKind) -> Credential {
    Credential {
        id: CredentialId::new(),
        workspace: w.id,
        name: name.into(),
        username: user.into(),
        domain: None,
        kind,
        notes: String::new(),
    }
}

fn password() -> CredentialKind {
    CredentialKind::VaultPassword {
        password: Secret::from("pw"),
    }
}

fn key(passphrase: bool) -> CredentialKind {
    CredentialKind::VaultKey {
        private_key: Secret::from("PRIVATE"),
        passphrase: passphrase.then(|| Secret::from("pp")),
    }
}

fn folder(w: &Workspace, name: &str, default: Option<CredentialId>) -> Folder {
    let mut defaults = HostSettings::default();
    if let Some(id) = default {
        defaults.credential = CredentialChoice::Saved(id);
    }
    Folder {
        id: FolderId::new(),
        workspace: w.id,
        parent: None,
        name: name.into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults,
    }
}

fn host(w: &Workspace, name: &str, folder: Option<FolderId>, own: Option<CredentialId>) -> Host {
    let mut settings = HostSettings::default();
    if let Some(id) = own {
        settings.credential = CredentialChoice::Saved(id);
    }
    Host {
        id: HostId::new(),
        workspace: w.id,
        folder,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: format!("{name}.example"),
        port: None,
        order_key: OrderKey::first(),
        settings,
    }
}

fn fake_info(private: &str) -> Option<KeyInfo> {
    (private == "PRIVATE").then(|| KeyInfo {
        public_key: "ssh-ed25519 AAAA test".into(),
        algorithm: "ED25519".into(),
        fingerprint: "SHA256:k9Qe\u{2026}2mWx".into(),
    })
}

struct Fixture {
    w: Workspace,
    snap: WorkspaceSnapshot,
    deploy: CredentialId,
    root: CredentialId,
    agent: CredentialId,
    ask: CredentialId,
}

fn fixture() -> Fixture {
    let w = ws();
    let deploy = cred(&w, "deploy-key", "deploy", key(true));
    let root = cred(&w, "Root password", "root", password());
    let agent = cred(
        &w,
        "agent",
        "me",
        CredentialKind::Agent {
            socket: Some(PathBuf::from("/tmp/bitwarden-ssh-agent.sock")),
            key_hint: None,
        },
    );
    let ask = cred(&w, "Ask", "ops", CredentialKind::AskEveryTime);
    let servers = folder(&w, "Servers", Some(deploy.id));
    let hosts = (0..11)
        .map(|i| host(&w, &format!("web-{i:02}"), Some(servers.id), None))
        .chain([host(&w, "db", None, Some(root.id))])
        .collect();
    let (d, r, a, k) = (deploy.id, root.id, agent.id, ask.id);
    Fixture {
        snap: WorkspaceSnapshot {
            credentials: vec![deploy, root, agent, ask],
            folders: vec![servers],
            hosts,
            ..Default::default()
        },
        w,
        deploy: d,
        root: r,
        agent: a,
        ask: k,
    }
}

fn names(rows: &[CredentialRow]) -> Vec<&str> {
    rows.iter().map(|r| r.name.as_str()).collect()
}

#[test]
fn rows_are_sorted_and_subtitled() {
    let f = fixture();
    let rows = credential_rows(&f.snap, &f.w, CredentialFilter::All, "", &fake_info);
    assert_eq!(
        names(&rows),
        ["agent", "Ask", "deploy-key", "Root password"]
    );
    let sub = |n: &str| rows.iter().find(|r| r.name == n).unwrap().subtitle.clone();
    assert_eq!(
        sub("deploy-key"),
        "Key \u{b7} ED25519 \u{b7} 11 hosts \u{b7} default for Servers"
    );
    assert_eq!(sub("Root password"), "Password \u{b7} 1 host");
    assert_eq!(sub("agent"), "SSH agent \u{b7} Not used");
    assert_eq!(sub("Ask"), "Asks when you connect \u{b7} Not used");
}

#[test]
fn subtitle_forms_from_the_design() {
    let w = ws();
    let unused_rsa = cred(&w, "old", "u", key(false));
    let info = |_: &str| {
        Some(KeyInfo {
            public_key: "ssh-rsa AAAA".into(),
            algorithm: "RSA 2048".into(),
            fingerprint: "SHA256:x".into(),
        })
    };
    let snap = WorkspaceSnapshot {
        credentials: vec![unused_rsa],
        ..Default::default()
    };
    let rows = credential_rows(&snap, &w, CredentialFilter::All, "", &info);
    assert_eq!(rows[0].subtitle, "Key \u{b7} RSA 2048 \u{b7} Not used");
    // A key that can't be read still says it is a key.
    let rows = credential_rows(&snap, &w, CredentialFilter::All, "", &|_: &str| None);
    assert_eq!(rows[0].subtitle, "Key \u{b7} Not used");
}

#[test]
fn filter_chips_pick_kinds_and_ask_is_only_under_all() {
    let f = fixture();
    let of = |flt| {
        names(&credential_rows(&f.snap, &f.w, flt, "", &fake_info))
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
    };
    assert_eq!(of(CredentialFilter::Passwords), ["Root password"]);
    assert_eq!(of(CredentialFilter::Keys), ["deploy-key"]);
    assert_eq!(of(CredentialFilter::Agent), ["agent"]);
    assert_eq!(of(CredentialFilter::All).len(), 4);
}

#[test]
fn search_matches_name_or_username_ignoring_case() {
    let f = fixture();
    let q = |s: &str| {
        credential_rows(&f.snap, &f.w, CredentialFilter::All, s, &fake_info)
            .into_iter()
            .map(|r| r.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(q("ROOT"), ["Root password"]);
    assert_eq!(q("deploy"), ["deploy-key"]); // name and username
    assert_eq!(q("ops"), ["Ask"]); // username only
    assert_eq!(q("  me "), ["agent"]);
    assert!(q("nothing").is_empty());
    // The filter and the query combine.
    assert!(credential_rows(&f.snap, &f.w, CredentialFilter::Keys, "root", &fake_info).is_empty());
}

#[test]
fn detail_for_each_kind() {
    let f = fixture();
    let d = credential_detail(&f.snap, &f.w, f.deploy, &fake_info).unwrap();
    assert_eq!(d.username, "deploy");
    assert_eq!(
        d.signs_in_with,
        "ED25519 SHA256:k9Qe\u{2026}2mWx \u{b7} passphrase saved"
    );
    assert_eq!(d.public_key.as_deref(), Some("ssh-ed25519 AAAA test"));
    assert_eq!(d.default_for.len(), 1);
    assert_eq!(d.default_for[0].1, "Servers");
    assert!(matches!(d.default_for[0].0, DefaultFor::Folder(_)));
    assert_eq!(d.used_by.len(), 8);
    assert_eq!(d.used_by_more, 3);
    assert_eq!(d.used_by[0].1, "web-00");

    let r = credential_detail(&f.snap, &f.w, f.root, &fake_info).unwrap();
    assert_eq!(r.signs_in_with, "Password saved");
    assert_eq!(r.public_key, None);
    assert_eq!(r.used_by.len(), 1);
    assert_eq!(r.used_by[0].1, "db");
    assert_eq!(r.used_by_more, 0);
    assert!(r.default_for.is_empty());

    let a = credential_detail(&f.snap, &f.w, f.agent, &fake_info).unwrap();
    assert_eq!(a.signs_in_with, "SSH agent \u{b7} Bitwarden");
    let k = credential_detail(&f.snap, &f.w, f.ask, &fake_info).unwrap();
    assert_eq!(k.signs_in_with, "Asks when you connect");
    assert!(credential_detail(&f.snap, &f.w, CredentialId::new(), &fake_info).is_none());
}

#[test]
fn detail_default_for_workspace_and_unreadable_key() {
    let mut f = fixture();
    f.w.defaults.credential = CredentialChoice::Saved(f.root);
    let r = credential_detail(&f.snap, &f.w, f.root, &fake_info).unwrap();
    assert_eq!(r.default_for.len(), 1);
    assert_eq!(r.default_for[0].0, DefaultFor::Workspace);
    assert_eq!(r.default_for[0].1, "Home");
    let d = credential_detail(&f.snap, &f.w, f.deploy, &|_: &str| None).unwrap();
    assert_eq!(d.signs_in_with, "Key in vault \u{b7} passphrase saved");
    assert_eq!(d.public_key, None);
}

#[test]
fn notes_show_in_the_detail_and_the_draft_round_trips_them() {
    let mut f = fixture();
    f.snap.credentials[1].notes = "Rotated in March".into();
    let d = credential_detail(&f.snap, &f.w, f.root, &fake_info).unwrap();
    assert_eq!(d.notes, "Rotated in March");
    let c = &f.snap.credentials[1];
    let mut draft = CredentialDraft::from_credential(c);
    assert_eq!(draft.notes, "Rotated in March");
    draft.notes = "Rotated in June".into();
    let saved = draft.to_credential(Some(c), f.w.id).unwrap();
    assert_eq!(saved.notes, "Rotated in June");
}

#[test]
fn duplicate_names_count_up() {
    let n = |v: &[&str], name: &str| {
        duplicate_name(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>(), name)
    };
    assert_eq!(n(&["Prod"], "Prod"), "Prod copy");
    assert_eq!(n(&["Prod", "Prod copy"], "Prod"), "Prod copy 2");
    assert_eq!(
        n(&["Prod", "prod copy", "Prod copy 2"], "Prod"),
        "Prod copy 3"
    );
}

/// A record saved by 0.5, with no `notes`.
const RECORD_05: &str = r#"{"id":"00000000-0000-0000-0000-000000000001","workspace":"00000000-0000-0000-0000-000000000002","name":"web","username":"root","domain":null,"kind":{"VaultPassword":{"password":"hunter2"}}}"#;

#[test]
fn a_05_credential_round_trips_without_a_notes_key() {
    let c: Credential = serde_json::from_str(RECORD_05).unwrap();
    assert_eq!(c.notes, "");
    let back = serde_json::to_string(&c).unwrap();
    let v1: serde_json::Value = serde_json::from_str(RECORD_05).unwrap();
    let v2: serde_json::Value = serde_json::from_str(&back).unwrap();
    // It gains `"notes":""` and nothing else changes.
    let mut expected = v1.clone();
    expected["notes"] = "".into();
    assert_eq!(v2, expected);
    // Editing through the dialog's draft (nothing changed) keeps it so.
    let draft = CredentialDraft::from_credential(&c);
    let saved = draft.to_credential(Some(&c), c.workspace).unwrap();
    assert_eq!(saved, c);
    // With notes, the key appears and reads back.
    let mut with = c.clone();
    with.notes = "n".into();
    let j = serde_json::to_string(&with).unwrap();
    assert!(j.contains(r#""notes":"n""#));
    assert_eq!(serde_json::from_str::<Credential>(&j).unwrap(), with);
}

const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEXAMPLE me@host";

#[test]
fn install_command_quotes_the_key() {
    let cmd = install_command(KEY);
    assert!(cmd.starts_with("sh -c '"), "{cmd}");
    assert!(cmd.contains("authorized_keys"));
    assert!(cmd.contains("chmod 700"));
    assert!(cmd.contains("chmod 600"));
    assert!(cmd.contains("grep -qxF"));
    assert!(cmd.contains("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEXAMPLE me@host"));
    // Only the public key is in it.
    assert!(!cmd.contains("PRIVATE"));
}

#[cfg(unix)]
mod on_a_shell {
    use super::*;
    use std::process::Command;

    fn run(home: &std::path::Path, cmd: &str) -> (i32, String) {
        let out = Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .env("HOME", home)
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )
    }

    fn mode(p: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn adds_once_and_is_idempotent() {
        let home = tempfile::tempdir().unwrap();
        let cmd = install_command(KEY);
        assert_eq!(run(home.path(), &cmd), (0, "added".into()));
        assert_eq!(run(home.path(), &cmd), (0, "present".into()));
        let ak = home.path().join(".ssh/authorized_keys");
        let text = std::fs::read_to_string(&ak).unwrap();
        assert_eq!(text.lines().filter(|l| *l == KEY).count(), 1, "{text}");
        assert_eq!(mode(&home.path().join(".ssh")), 0o700);
        assert_eq!(mode(&ak), 0o600);
    }

    #[test]
    fn keeps_existing_keys_and_a_missing_final_newline() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        let ak = home.path().join(".ssh/authorized_keys");
        std::fs::write(&ak, "ssh-rsa OLD one").unwrap(); // no newline
        assert_eq!(run(home.path(), &install_command(KEY)), (0, "added".into()));
        let text = std::fs::read_to_string(&ak).unwrap();
        assert_eq!(text, format!("ssh-rsa OLD one\n{KEY}\n"));
    }

    #[test]
    fn comments_with_quotes_and_dollars_survive() {
        for comment in [
            "it's me",
            "a \"b\" $HOME `id` $(id) \\ end",
            "two  spaces and ' and '' quotes",
        ] {
            let key = format!("ssh-ed25519 AAAAC3Nza {comment}");
            let home = tempfile::tempdir().unwrap();
            let cmd = install_command(&key);
            assert_eq!(run(home.path(), &cmd), (0, "added".into()), "{comment}");
            assert_eq!(run(home.path(), &cmd), (0, "present".into()), "{comment}");
            let text = std::fs::read_to_string(home.path().join(".ssh/authorized_keys")).unwrap();
            assert_eq!(text, format!("{key}\n"), "{comment}");
        }
    }
}

#[test]
fn install_result_reads_the_reply() {
    assert_eq!(
        install_result(Some(0), b"added\n", b""),
        Ok(InstallOutcome::Added)
    );
    assert_eq!(
        install_result(Some(0), b"present\n", b""),
        Ok(InstallOutcome::AlreadyThere)
    );
    // Motd noise before the word is fine.
    assert_eq!(
        install_result(Some(0), b"Welcome\nadded\n", b""),
        Ok(InstallOutcome::Added)
    );
}

#[test]
fn install_result_failures_are_one_line() {
    let e = install_result(
        Some(1),
        b"",
        b"mkdir: cannot create directory '/home/x/.ssh':\n  Permission denied\n\n",
    )
    .unwrap_err();
    assert_eq!(
        e,
        "mkdir: cannot create directory '/home/x/.ssh': Permission denied"
    );
    assert!(!e.contains('\n'));
    assert_eq!(
        install_result(Some(127), b"", b""),
        Err("The host answered with exit status 127.".into())
    );
    assert_eq!(
        install_result(None, b"", b""),
        Err("The host closed the connection without an answer.".into())
    );
    assert!(install_result(Some(0), b"hello", b"").is_err());
    let long = "x ".repeat(400);
    assert!(
        install_result(Some(1), b"", long.as_bytes())
            .unwrap_err()
            .chars()
            .count()
            <= 241
    );
}

#[test]
fn a_new_key_with_an_empty_passphrase_drops_the_old_passphrase() {
    let f = fixture();
    let base = &f.snap.credentials[0];
    // Unchanged key and passphrase fields: the stored passphrase stays.
    let draft = CredentialDraft::from_credential(base);
    let same = draft.to_credential(Some(base), base.workspace).unwrap();
    assert_eq!(same.kind, key(true));
    // A new key with an empty passphrase field has no passphrase.
    let mut draft = CredentialDraft::from_credential(base);
    draft.private_key = "NEWKEY".into();
    draft.key_passphrase.clear();
    let saved = draft.to_credential(Some(base), base.workspace).unwrap();
    match saved.kind {
        CredentialKind::VaultKey {
            private_key,
            passphrase,
        } => {
            assert_eq!(private_key, Secret::from("NEWKEY"));
            assert!(passphrase.is_none());
        }
        k => panic!("{k:?}"),
    }
}
