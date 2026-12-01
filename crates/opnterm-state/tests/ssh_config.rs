// SPDX-License-Identifier: GPL-3.0-or-later
//! "Import SSH config": reading a real config tree from a temporary home
//! folder, then the rows and the credentials and hosts they turn into.
mod common;
use common::*;
use opnterm_core::forward::PortForward;
use opnterm_core::model::{CredentialChoice, CredentialKind, Inheritable};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::secret::Secret;
use opnterm_state::*;
use std::path::{Path, PathBuf};

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A home folder with `~/.ssh/config` holding `text`.
fn home_with(text: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    write(&home.path().join(".ssh/config"), text);
    home
}

fn read(home: &Path) -> SshConfig {
    read_ssh_config(&home.join(".ssh/config"), home, "me").unwrap()
}

fn get<'a>(c: &'a SshConfig, alias: &str) -> &'a SshConfigHost {
    c.hosts.iter().find(|h| h.alias == alias).unwrap()
}

#[test]
fn hosts_with_first_value_winning() {
    let home = home_with(
        "# my hosts\n\
         Host web db\n\
         \x20 HostName=%h.example.com\n\
         \x20 User deploy\n\
         Host db\n\
         \x20 Port 2200\n\
         \x20 User ignored-db-user\n\
         Host *.lan nas\n\
         \x20 Port 2222\n\
         Host *\n\
         \x20 User fallback\n\
         \x20 Port 22\n\
         \x20 IdentityFile ~/.ssh/%h_key\n\
         \x20 IdentityFile ~/.ssh/%h_key\n",
    );
    let c = read(home.path());
    let aliases: Vec<&str> = c.hosts.iter().map(|h| h.alias.as_str()).collect();
    assert_eq!(
        aliases,
        ["web", "db", "nas"],
        "wildcard patterns are not hosts"
    );

    let web = get(&c, "web");
    assert_eq!(web.address, "web.example.com");
    assert_eq!(web.user.as_deref(), Some("deploy"));
    assert_eq!(web.port, Some(22), "from Host *");
    // %h is the host name after HostName; the same file once.
    assert_eq!(
        web.identity_files,
        [home.path().join(".ssh/web.example.com_key")]
    );
    let db = get(&c, "db");
    assert_eq!(db.port, Some(2200));
    assert_eq!(db.user.as_deref(), Some("deploy"), "the first User wins");
    let nas = get(&c, "nas");
    assert_eq!((nas.address.as_str(), nas.port), ("nas", Some(2222)));
    assert_eq!(nas.user.as_deref(), Some("fallback"));
    assert!(c.notes.is_empty(), "{:?}", c.notes);
}

#[test]
fn wildcard_first_wins_and_negation() {
    // A `Host *` block before a specific one wins, as in OpenSSH.
    let home = home_with(
        "Host * !bastion\n  User everyone\n  ProxyJump bastion\n\
         Host bastion app\n  User admin\n\
         Host direct\n  ProxyJump none\n",
    );
    let c = read(home.path());
    assert_eq!(get(&c, "app").user.as_deref(), Some("everyone"));
    assert_eq!(get(&c, "app").proxy_jump.as_deref(), Some("bastion"));
    assert_eq!(get(&c, "bastion").user.as_deref(), Some("admin"));
    assert_eq!(get(&c, "bastion").proxy_jump, None, "excluded by !bastion");
    // `Host *` set ProxyJump first, so `none` later does not undo it.
    assert_eq!(get(&c, "direct").proxy_jump.as_deref(), Some("bastion"));
}

#[test]
fn includes_match_blocks_and_problems() {
    let home = home_with(
        "Include config.d/*.conf missing.conf\n\
         Host outer\n  Include extra\n  User outer-user\n\
         Match host matched\n  User from-match\n  Include never-read\n\
         Host matched\n\
         Host weird\n  HostName %z\n\
         Host badport\n  Port nope\n  IdentityFile ~/keys/%Q\n\
         Include config\n",
    );
    let ssh = home.path().join(".ssh");
    write(&ssh.join("config.d/b.conf"), "Host from-b\n  Port 2002\n");
    write(&ssh.join("config.d/a.conf"), "Host from-a\n  Port 2001\n");
    write(&ssh.join("config.d/ignored.txt"), "Host not-included\n");
    // An included file's Host line ends at the end of that file: `outer`
    // keeps its own block afterwards.
    write(
        &ssh.join("extra"),
        "Port 2003\nHost other\n  User other-user\n",
    );
    let c = read(home.path());
    let aliases: Vec<&str> = c.hosts.iter().map(|h| h.alias.as_str()).collect();
    // `other` is only named inside outer's Include, which applies to outer
    // alone: like `ssh -G other`, it is not a host of its own.
    assert_eq!(aliases, ["from-a", "from-b", "outer", "matched", "badport"]);
    assert_eq!(get(&c, "from-a").port, Some(2001));
    // Settings at the top of the included file apply to outer; after it,
    // outer's own block continues.
    assert_eq!(get(&c, "outer").user.as_deref(), Some("outer-user"));
    assert_eq!(get(&c, "outer").port, Some(2003));
    assert_eq!(get(&c, "matched").user, None, "Match blocks are skipped");
    assert_eq!(get(&c, "badport").port, None);
    assert!(get(&c, "badport").identity_files.is_empty());

    let notes = c.notes.join("\n");
    for want in [
        "missing.conf",
        "1 Match block was skipped",
        "weird was skipped",
        "\u{201c}nope\u{201d} is not a number",
        "%Q uses a token",
        "includes itself",
    ] {
        assert!(notes.contains(want), "{want:?} not in:\n{notes}");
    }
}

#[test]
fn missing_config_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    assert!(read_ssh_config(&home.path().join(".ssh/config"), home.path(), "me").is_err());
}

fn config_host(alias: &str, identity_files: Vec<PathBuf>) -> SshConfigHost {
    SshConfigHost {
        alias: alias.into(),
        address: format!("{alias}.lan"),
        port: None,
        user: None,
        identity_files,
        proxy_jump: None,
        proxy_command: None,
        forwards: Vec::new(),
    }
}

#[test]
fn rows_pick_the_sign_in_ssh_would_use() {
    let home = tempfile::tempdir().unwrap();
    let ssh = home.path().join(".ssh");
    let plain = ssh.join("plain");
    let locked = ssh.join("locked");
    let check = |p: &Path| -> Option<KeyCheck> {
        let name = p.file_name()?.to_str()?;
        match name {
            "plain" | "id_rsa" => Some(KeyCheck::NoPassphrase),
            "locked" => Some(KeyCheck::NeedsPassphrase),
            "notakey" => Some(KeyCheck::NotAKey),
            _ => None, // missing
        }
    };
    let config = SshConfig {
        hosts: vec![
            // The first usable key wins; a file that is not a key is skipped.
            config_host(
                "a",
                vec![ssh.join("notakey"), plain.clone(), locked.clone()],
            ),
            config_host("b", vec![locked.clone()]),
            // Listed keys that are all missing: no default keys are tried.
            config_host("c", vec![ssh.join("gone")]),
            // None listed: the first default key that exists (id_ed25519 and
            // id_ecdsa are missing here).
            config_host("d", vec![]),
            SshConfigHost {
                port: Some(2222),
                user: Some("root".into()),
                proxy_command: Some("connect %C".into()),
                ..config_host("e", vec![])
            },
        ],
        notes: vec![],
    };
    let w = ws();
    let mut snap = WorkspaceSnapshot::default();
    let mut saved = host(&w, None, "saved-d", 1);
    saved.address = "D.LAN".into();
    snap.hosts.push(saved);

    let rows = config_rows(&config, &snap, home.path(), "me", check);
    let sign_ins: Vec<&SignIn> = rows.iter().map(|r| &r.sign_in).collect();
    assert_eq!(
        sign_ins,
        [
            &SignIn::VaultKey(plain),
            &SignIn::Agent(locked),
            &SignIn::Password,
            &SignIn::VaultKey(ssh.join("id_rsa")),
            &SignIn::VaultKey(ssh.join("id_rsa")),
        ]
    );
    assert_eq!(rows[0].user, "me", "no User: the local user, as ssh");
    assert_eq!(rows[3].existing.as_deref(), Some("saved-d"));
    assert!(!rows[3].selected && rows[0].selected);
    assert_eq!(rows[4].target_text(), "root@e.lan:2222");
    assert_eq!(rows[0].target_text(), "me@a.lan");
    assert_eq!(rows[0].sign_in_text(), "Key plain, copied into the vault");
    assert_eq!(
        rows[1].sign_in_text(),
        "SSH agent (locked has a passphrase)"
    );
    assert!(
        rows[4]
            .sign_in_text()
            .ends_with("Its ProxyCommand uses %C, which OpnTerm cannot fill in: connects directly")
    );
    assert_eq!(config_found_text(&rows), "Found 5 hosts (1 already saved).");
    assert_eq!(config_add_label(&rows), "Add 4 hosts");
}

#[test]
fn plan_shares_and_reuses_credentials() {
    let w = ws();
    let key_a = PathBuf::from("/keys/a");
    let key_b = PathBuf::from("/keys/b");
    let row = |alias: &str, user: &str, sign_in: SignIn| ConfigRow {
        host: SshConfigHost {
            port: Some(22),
            ..config_host(alias, vec![])
        },
        user: user.into(),
        sign_in,
        existing: None,
        selected: true,
        jump: RowJump::None,
    };
    let mut skipped = row("skipped", "x", SignIn::Password);
    skipped.selected = false;
    let rows = vec![
        row("h1", "deploy", SignIn::VaultKey(key_a.clone())),
        row("h2", "deploy", SignIn::VaultKey(key_a.clone())),
        row("h3", "admin", SignIn::VaultKey(key_a.clone())),
        row("h4", "deploy", SignIn::VaultKey(key_b.clone())),
        row("h5", "deploy", SignIn::Agent(PathBuf::from("/keys/locked"))),
        row("h6", "deploy", SignIn::Password),
        skipped,
    ];
    // A saved credential with key b for deploy is reused.
    let mut snap = WorkspaceSnapshot::default();
    let existing = cred(
        &w,
        "my key",
        "deploy",
        CredentialKind::VaultKey {
            private_key: Secret::from("KEY-B\n"),
            passphrase: None,
        },
    );
    snap.credentials.push(existing.clone());
    let read = |p: &Path| -> std::io::Result<String> {
        Ok(if p == key_a { "KEY-A" } else { "KEY-B" }.to_string())
    };
    let (creds, hosts) = ssh_config_plan(&rows, w.id, None, &snap, read).unwrap();

    let names: Vec<&str> = creds.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "deploy (a)",
            "admin (a)",
            "deploy (SSH agent)",
            "deploy (password)"
        ]
    );
    assert!(matches!(
        &creds[0].kind,
        CredentialKind::VaultKey { private_key, passphrase: None } if private_key.expose() == "KEY-A"
    ));
    assert!(matches!(
        &creds[2].kind,
        CredentialKind::Agent { socket: None, key_hint: Some(k) } if k == "locked"
    ));
    assert!(matches!(creds[3].kind, CredentialKind::AskEveryTime));

    assert_eq!(hosts.len(), 6, "unticked rows are left out");
    let cred_of = |i: usize| match &hosts[i].settings.credential {
        CredentialChoice::Saved(id) => *id,
        c => panic!("{c:?}"),
    };
    assert_eq!(cred_of(0), creds[0].id);
    assert_eq!(cred_of(1), creds[0].id, "same user and key: shared");
    assert_eq!(cred_of(2), creds[1].id);
    assert_eq!(cred_of(3), existing.id, "an existing credential is reused");
    assert_eq!(hosts[0].port, None, "port 22 is the default");
    assert_eq!(hosts[0].address, "h1.lan");
    assert!(hosts[0].order_key < hosts[1].order_key);

    // A key that cannot be read stops the import with its name.
    let fail = |_: &Path| -> std::io::Result<String> { Err(std::io::Error::other("denied")) };
    let err = ssh_config_plan(&rows, w.id, None, &snap, fail).unwrap_err();
    assert!(err.contains("/keys/a") && err.contains("denied"), "{err}");
}

#[test]
fn proxy_jump_becomes_connect_through() {
    let home = home_with(
        "Host bastion\n  HostName 203.0.113.5\n  Port 2200\n\
         Host app\n  ProxyJump admin@bastion\n\
         Host db\n  ProxyJump gw.example:22\n\
         Host far\n  ProxyJump edge,bastion\n\
         Host lost\n  ProxyJump nowhere\n\
         Host old\n  ProxyCommand ssh -W %h:%p gw\n\
         Host named\n  ProxyCommand \"cloudflared\" access ssh --hostname %n -l %u # 100%%\n",
    );
    let config = read(home.path());
    let w = ws();
    // "gw" is already saved (matched by address); "bastion" is in the file.
    let mut snap = WorkspaceSnapshot::default();
    let mut gw = host(&w, None, "gateway", 1);
    gw.address = "gw.example".into();
    snap.hosts.push(gw.clone());
    let rows = config_rows(&config, &snap, home.path(), "me", |_| None);
    let row = |a: &str| rows.iter().find(|r| r.host.alias == a).unwrap();
    assert_eq!(
        row("app").jump,
        RowJump::Through {
            name: "bastion".into(),
            alias: Some("bastion".into()),
            saved: None,
        }
    );
    assert!(
        row("app")
            .sign_in_text()
            .ends_with("Connects through bastion")
    );
    assert_eq!(
        row("db").jump,
        RowJump::Through {
            name: "gateway".into(),
            alias: None,
            saved: Some(gw.id),
        }
    );
    assert_eq!(row("far").jump, RowJump::Several("edge,bastion".into()));
    assert_eq!(row("lost").jump, RowJump::Unknown("nowhere".into()));
    assert!(
        row("lost")
            .sign_in_text()
            .contains("neither saved nor in this file")
    );
    assert_eq!(row("old").jump, RowJump::Command("ssh -W %h:%p gw".into()));
    // Written as is (quotes kept); %n and %u filled in now.
    assert_eq!(
        row("named").jump,
        RowJump::Command("\"cloudflared\" access ssh --hostname named -l me # 100%%".into())
    );
    assert!(
        row("old")
            .sign_in_text()
            .ends_with("Connects through its ProxyCommand (asks before running it the first time)")
    );
    assert_eq!(row("bastion").jump, RowJump::None);

    // Imported together, app points at the new bastion; db at the saved gw.
    let (_, hosts) = ssh_config_plan(&rows, w.id, None, &snap, |_| Ok(String::new())).unwrap();
    let new = |a: &str| hosts.iter().find(|h| h.name == a).unwrap();
    assert_eq!(
        new("app").settings.jump_host,
        Inheritable::Value(Some(new("bastion").id))
    );
    assert_eq!(
        new("db").settings.jump_host,
        Inheritable::Value(Some(gw.id))
    );
    for a in ["far", "lost", "old", "bastion"] {
        assert_eq!(new(a).settings.jump_host, Inheritable::Inherit, "{a}");
    }
    assert_eq!(
        new("old").settings.proxy_command,
        Inheritable::Value(Some("ssh -W %h:%p gw".into()))
    );
    assert_eq!(new("app").settings.proxy_command, Inheritable::Inherit);

    // Without importing bastion, but with it saved already: the saved one.
    let mut snap2 = snap.clone();
    let mut saved_bastion = host(&w, None, "my bastion", 2);
    saved_bastion.address = "203.0.113.5".into();
    saved_bastion.port = Some(2200);
    snap2.hosts.push(saved_bastion.clone());
    let mut rows = config_rows(&config, &snap2, home.path(), "me", |_| None);
    for r in &mut rows {
        r.selected = r.host.alias == "app";
    }
    let (_, hosts) = ssh_config_plan(&rows, w.id, None, &snap2, |_| Ok(String::new())).unwrap();
    assert_eq!(
        hosts[0].settings.jump_host,
        Inheritable::Value(Some(saved_bastion.id))
    );
}

#[test]
fn forward_lines_come_along_and_never_start() {
    let home = home_with(
        "Host *\n  LocalForward 9000 shared:9000\n\
         Host db\n  LocalForward 5433 db.internal:5432\n  DynamicForward 1080\n\
         \x20 RemoteForward 8080 localhost:3000\n  RemoteForward 2222\n\
         \x20 LocalForward 5433 other:1\n  DynamicForward *:1081\n",
    );
    let config = read(home.path());
    let db = get(&config, "db");
    assert_eq!(
        db.forwards,
        [
            PortForward::local(9000, "shared", 9000),
            PortForward::local(5433, "db.internal", 5432),
            PortForward::socks(1080),
            PortForward::remote(8080, "localhost", 3000),
            PortForward::socks(1081),
        ]
    );
    assert!(config.notes.contains(
        &"db: RemoteForward 2222 was left out: a remote SOCKS forward is not supported.".into()
    ));
    assert!(
        config.notes.contains(
            &"db: Local 5433 -> other:1 was left out: Port 5433 is used by more than one forward."
                .into()
        )
    );
    assert!(config.notes.contains(
        &"db: SOCKS 1081 listens on this computer only (OpnTerm never opens a SOCKS port to other computers)."
            .to_string()
    ));
    let w = ws();
    let snap = WorkspaceSnapshot::default();
    let rows = config_rows(&config, &snap, home.path(), "me", |_| None);
    let row = rows.iter().find(|r| r.host.alias == "db").unwrap();
    assert!(
        row.sign_in_text().ends_with(". 5 forwards"),
        "{}",
        row.sign_in_text()
    );
    let (_, hosts) = ssh_config_plan(&rows, w.id, None, &snap, |_| Ok(String::new())).unwrap();
    let h = hosts.iter().find(|h| h.name == "db").unwrap();
    assert_eq!(h.settings.forwards, db.forwards);
    assert!(!h.settings.start_tunnels);
}
