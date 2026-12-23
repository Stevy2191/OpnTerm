// SPDX-License-Identifier: GPL-3.0-or-later
//! AppData, credentials library, folder panel and host editor glue.
mod common;
use common::*;
use opnterm_core::inherit::{InheritField, Source};
use opnterm_core::model::*;
use opnterm_core::repo::{KnownHostEntry, WorkspaceSnapshot};
use opnterm_core::secret::Secret;
use opnterm_state::*;

// ----- AppData -----

/// A real on-disk store with one unlocked Local workspace (cheap KDF).
fn temp_data() -> (tempfile::TempDir, AppData) {
    let dir = tempfile::tempdir().unwrap();
    let mut data = AppData::open(&dir.path().join("opnterm.db")).unwrap();
    data.create_workspace(
        "Local",
        WorkspaceKind::Local,
        "correct horse battery",
        SMALL_KDF,
    )
    .unwrap();
    (dir, data)
}

#[test]
fn appdata_saves_reloads_and_deletes() {
    let (_dir, mut data) = temp_data();
    assert_eq!(data.workspaces().len(), 1);
    let w = data.workspaces()[0].clone();
    assert!(data.is_unlocked(w.id));
    let r0 = data.revision();

    let net = folder(&w, None, "Network", 1);
    data.save_folder(&net).unwrap();
    let mut h = host(&w, Some(net.id), "sw1", 1);
    h.order_key = next_order_key(data.snapshot(w.id).unwrap(), Some(net.id), false);
    data.save_host(&h).unwrap();
    let c = cred(&w, "admin", "root", CredentialKind::AskEveryTime);
    data.save_credential(&c).unwrap();
    data.save_known_host(
        w.id,
        &KnownHostEntry {
            host: "sw1.lan".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "SHA256:x".into(),
        },
    )
    .unwrap();
    assert!(data.revision() > r0);
    let snap = data.snapshot(w.id).unwrap();
    assert_eq!(snap.folders.len(), 1);
    assert_eq!(snap.hosts, vec![h.clone()]);
    assert_eq!(snap.credentials.len(), 1);
    assert_eq!(snap.known_hosts.len(), 1);

    let d = HostSettings {
        credential: CredentialChoice::Saved(c.id),
        ..Default::default()
    };
    data.save_workspace_defaults(w.id, &d).unwrap();
    assert_eq!(data.workspace(w.id).unwrap().defaults, d);

    let views = data.views();
    assert_eq!(views.len(), 1);
    assert!(!views[0].locked);

    data.delete_folder_tree(w.id, net.id).unwrap();
    let snap = data.snapshot(w.id).unwrap();
    assert!(snap.folders.is_empty() && snap.hosts.is_empty());
    data.delete(w.id, c.id.0).unwrap();
    assert!(data.snapshot(w.id).unwrap().credentials.is_empty());
}

#[test]
fn saving_unchanged_host_defaults_writes_nothing() {
    let (_dir, mut data) = temp_data();
    let w = data.workspaces()[0].clone();
    let before = data.workspace(w.id).unwrap().defaults.clone();
    let r0 = data.revision();
    // The same defaults (the page saved without a change): nothing is
    // written, so there is no new revision to sync.
    data.save_workspace_defaults(w.id, &before).unwrap();
    assert_eq!(data.revision(), r0);
    let changed = HostSettings {
        scrollback: opnterm_core::model::Inheritable::Value(5000),
        ..before.clone()
    };
    data.save_workspace_defaults(w.id, &changed).unwrap();
    assert!(data.revision() > r0);
    let r1 = data.revision();
    // Saving the new value again is a no-change save too.
    data.save_workspace_defaults(w.id, &changed).unwrap();
    assert_eq!(data.revision(), r1);
    assert_eq!(data.workspace(w.id).unwrap().defaults, changed);
}

#[test]
fn appdata_refuses_other_workspace_records() {
    let (_dir, mut data) = temp_data();
    let other = ws();
    let h = host(&other, None, "x", 1);
    assert_eq!(data.save_host(&h), Err(DataError::Locked));
    assert!(data.snapshot(other.id).is_none());
}

// ----- credentials -----

fn library() -> (Workspace, WorkspaceSnapshot, Credential) {
    let w = ws();
    let c = cred(
        &w,
        "netadmin (switches)",
        "netadmin",
        CredentialKind::Agent {
            socket: Some("/Users/me/.bitwarden-ssh-agent.sock".into()),
            key_hint: None,
        },
    );
    let mut net = folder(&w, None, "Network", 1);
    net.defaults.credential = CredentialChoice::Saved(c.id);
    let mut leg = folder(&w, Some(net.id), "Legacy", 1);
    let other = cred(&w, "legacy", "admin", CredentialKind::AskEveryTime);
    leg.defaults.credential = CredentialChoice::Saved(other.id);
    let a = host(&w, Some(net.id), "a", 1);
    let b = host(&w, Some(net.id), "b", 2);
    let mut own = host(&w, Some(net.id), "own", 3);
    own.settings.credential = CredentialChoice::Saved(other.id);
    let l = host(&w, Some(leg.id), "l", 1);
    let mut direct = host(&w, None, "direct", 1);
    direct.settings.credential = CredentialChoice::Saved(c.id);
    let snap = WorkspaceSnapshot {
        scripts: Vec::new(),
        destinations: Vec::new(),
        snippets: Vec::new(),
        networks: Vec::new(),
        folders: vec![net, leg],
        hosts: vec![a, b, own, l, direct],
        credentials: vec![c.clone(), other],
        known_hosts: vec![],
    };
    (w, snap, c)
}

#[test]
fn signs_in_with_labels() {
    let w = ws();
    let (_, _, agent) = library();
    assert_eq!(signs_in_with(&agent), "SSH agent \u{b7} Bitwarden");
    let pw = cred(
        &w,
        "p",
        "u",
        CredentialKind::VaultPassword {
            password: Secret::from("x"),
        },
    );
    assert_eq!(signs_in_with(&pw), "Password in vault");
    let ask = cred(&w, "a", "", CredentialKind::AskEveryTime);
    assert_eq!(signs_in_with(&ask), "Ask each time");
}

#[test]
fn used_by_counts() {
    let (w, snap, c) = library();
    let u = credential_usage(&snap, &w, c.id);
    assert_eq!(u.folders.len(), 1);
    assert_eq!(u.folders[0].1, "Network");
    assert_eq!(u.folders[0].2, 2, "a and b; own and l get another one");
    assert_eq!(u.direct_hosts, 1);
    assert_eq!(u.total_hosts(), 3);
    assert_eq!(
        used_by_label(&u),
        "Folder \u{201c}Network\u{201d} \u{2192} 2 hosts, 1 host"
    );
    let other = snap.credentials[1].id;
    let u2 = credential_usage(&snap, &w, other);
    assert_eq!(
        used_by_label(&u2),
        "Folder \u{201c}Legacy\u{201d} \u{2192} 1 host, 1 host"
    );
    let unused = cred(&w, "x", "y", CredentialKind::AskEveryTime);
    assert_eq!(
        used_by_label(&credential_usage(&snap, &w, unused.id)),
        "Not used"
    );
}

#[test]
fn username_hint_reaches_ask_every_time() {
    let (w, snap, _) = library();
    let l = snap.hosts.iter().find(|h| h.name == "l").unwrap();
    assert_eq!(username_hint(l, &snap, &w).as_deref(), Some("admin"));
    let a = snap.hosts.iter().find(|h| h.name == "a").unwrap();
    assert_eq!(username_hint(a, &snap, &w).as_deref(), Some("netadmin"));
    let (src, _) = winning_credential(a, &snap, &w).unwrap();
    assert!(matches!(src, Source::Folder(_)));
}

#[test]
fn credential_draft_empty_stored_secret_is_not_kept() {
    let w = ws();
    let stripped = |kind| Credential {
        notes: String::new(),
        id: opnterm_core::ids::CredentialId::new(),
        workspace: w.id,
        name: "imported".into(),
        username: "admin".into(),
        domain: None,
        kind,
    };
    let pw = stripped(CredentialKind::VaultPassword {
        password: Secret::from(""),
    });
    let d = CredentialDraft::from_credential(&pw);
    assert!(!d.keeps_secret(Some(&pw)));
    assert_eq!(
        d.validate(Some(&pw)),
        vec![CredentialFieldError::PasswordRequired]
    );

    let key = stripped(CredentialKind::VaultKey {
        private_key: Secret::from(""),
        passphrase: Some(Secret::from("")),
    });
    let d = CredentialDraft::from_credential(&key);
    assert!(!d.keeps_secret(Some(&key)));
    assert_eq!(
        d.validate(Some(&key)),
        vec![CredentialFieldError::KeyRequired]
    );

    // A real saved secret is still kept.
    let full = stripped(CredentialKind::VaultPassword {
        password: Secret::from("pw"),
    });
    assert!(CredentialDraft::from_credential(&full).keeps_secret(Some(&full)));
}

#[test]
fn credential_draft_new_and_edit_keep_secrets() {
    let w = ws();
    let mut d = CredentialDraft {
        name: " Windows admin ".into(),
        username: "HOME\\admin".into(),
        ..Default::default()
    };
    assert_eq!(
        d.validate(None),
        vec![CredentialFieldError::PasswordRequired]
    );
    d.password = "pw1".into();
    let c = d.to_credential(None, w.id).unwrap();
    assert_eq!(c.name, "Windows admin");
    assert_eq!(c.username, "admin");
    assert_eq!(c.domain.as_deref(), Some("HOME"));
    assert_eq!(
        c.kind,
        CredentialKind::VaultPassword {
            password: Secret::from("pw1")
        }
    );

    // Editing: secrets are not read back, and an empty field keeps them.
    let mut e = CredentialDraft::from_credential(&c);
    assert!(e.password.is_empty());
    assert!(e.validate(Some(&c)).is_empty());
    e.name = "Renamed".into();
    let c2 = e.to_credential(Some(&c), w.id).unwrap();
    assert_eq!(c2.id, c.id);
    assert_eq!(c2.kind, c.kind);
    e.password = "pw2".into();
    let c3 = e.to_credential(Some(&c), w.id).unwrap();
    assert_eq!(
        c3.kind,
        CredentialKind::VaultPassword {
            password: Secret::from("pw2")
        }
    );

    // Switching to a key needs a key.
    e.sign_in = SignInKind::Key;
    assert_eq!(
        e.validate(Some(&c)),
        vec![CredentialFieldError::KeyRequired]
    );
    e.private_key = "-----BEGIN-----\nabc\n-----END-----".into();
    let k = e.to_credential(Some(&c), w.id).unwrap();
    assert!(matches!(
        k.kind,
        CredentialKind::VaultKey {
            passphrase: None,
            ..
        }
    ));

    // Agent: socket from "Detect", empty means default agent.
    e.sign_in = SignInKind::Agent;
    e.socket = "/tmp/agent.sock".into();
    let a = e.to_credential(Some(&c), w.id).unwrap();
    assert_eq!(
        a.kind,
        CredentialKind::Agent {
            socket: Some("/tmp/agent.sock".into()),
            key_hint: None
        }
    );
    let back = CredentialDraft::from_credential(&a);
    assert_eq!(back.socket, "/tmp/agent.sock");
    assert_eq!(back.sign_in, SignInKind::Agent);
}

// ----- folder panel -----

#[test]
fn inherit_summary_counts() {
    let (_, snap, _) = library();
    let net = snap
        .folders
        .iter()
        .find(|f| f.name == "Network")
        .unwrap()
        .id;
    let s = inherit_summary(&snap, net, InheritField::Credential);
    assert_eq!(s.hosts, 4);
    assert_eq!(s.subfolders, vec!["Legacy".to_string()]);
    assert_eq!(s.inheriting, 2);
    assert_eq!(s.own, 1);
    assert_eq!(s.overridden_by, vec![("Legacy".to_string(), 1)]);
    assert_eq!(summary_header(&s), "4 hosts \u{b7} 1 subfolder (Legacy)");
    assert_eq!(
        summary_lines(&s, "credential"),
        vec![
            "2 hosts use the folder\u{2019}s settings.".to_string(),
            "1 host sets its own credential and keeps it.".to_string(),
            "Subfolder \u{201c}Legacy\u{201d} overrides it for 1 host.".to_string(),
        ]
    );
    assert_eq!(
        apply_to_own_label(3),
        "Also apply to the 3 hosts with their own"
    );

    let cleared = apply_to_own(&snap, net, InheritField::Credential);
    assert_eq!(cleared.len(), 1);
    assert_eq!(cleared[0].name, "own");
    assert_eq!(cleared[0].settings.credential, CredentialChoice::Inherit);
    assert_eq!(
        hosts_with_own(&snap, net, InheritField::DeviceProfile),
        vec![]
    );
}

// ----- host editor -----

#[test]
fn inheritable_fields_parse() {
    assert_eq!(parse_scrollback(""), Ok(Inheritable::Inherit));
    assert_eq!(parse_scrollback(" 5000 "), Ok(Inheritable::Value(5000)));
    assert_eq!(parse_scrollback("x"), Err(InvalidNumber));
    assert_eq!(parse_scrollback("2000000"), Err(InvalidNumber));
    assert_eq!(parse_font_size("14.5"), Ok(Inheritable::Value(14.5)));
    assert_eq!(parse_font_size("3"), Err(InvalidNumber));
    assert_eq!(inheritable_text(&Inheritable::Value(12u32)), "12");
    assert_eq!(inheritable_text::<u32>(&Inheritable::Inherit), "");
    assert_eq!(
        CredentialMode::of(&CredentialChoice::Inherit),
        CredentialMode::Inherit
    );
}

#[test]
fn inherited_card_shows_folder_credential() {
    let (w, snap, _) = library();
    let a = snap.hosts.iter().find(|h| h.name == "a").unwrap();
    let card = inherited_credential_card(a, &snap, &w);
    assert_eq!(card.title, "netadmin (switches)");
    assert_eq!(
        card.detail,
        "From folder \u{201c}Network\u{201d} \u{b7} user netadmin \u{b7} SSH agent \u{b7} Bitwarden"
    );
    assert!(card.folder.is_some());
    // The card ignores the host's own choice.
    let own = snap.hosts.iter().find(|h| h.name == "own").unwrap();
    assert_eq!(
        inherited_credential_card(own, &snap, &w).title,
        "netadmin (switches)"
    );
    // No folder credential: app default.
    let w2 = ws();
    let h = host(&w2, None, "x", 1);
    let card = inherited_credential_card(&h, &WorkspaceSnapshot::default(), &w2);
    assert_eq!(card.title, "Ask each time");
    assert_eq!(card.detail, "App default");
}

#[test]
fn preview_host_and_connect_plan() {
    let (w, snap, _) = library();
    let mut f = HostForm::new_in(None);
    f.name = " web ".into();
    f.address = "127.0.0.1".into();
    f.port = "abc".into();
    let h = preview_host(&f, None, w.id);
    assert_eq!(h.name, "web");
    assert_eq!(h.port, None);
    assert_eq!(h.effective_port(), Some(22));

    let a = snap.hosts.iter().find(|h| h.name == "a").unwrap();
    let mut a2 = a.clone();
    a2.settings.scrollback = Inheritable::Value(500);
    let plan = connect_plan(&a2, &snap, &w);
    assert_eq!(plan.scrollback, 500);
    assert_eq!(plan.font_size, None, "app default font follows the skin");
    assert!(!plan.log_session);
    assert_eq!(plan.username_hint.as_deref(), Some("netadmin"));
    a2.settings.font_size = Inheritable::Value(15.0);
    assert_eq!(connect_plan(&a2, &snap, &w).font_size, Some(15.0));
}

#[test]
fn finalize_host_places_new_and_moved_hosts_last() {
    let w = ws();
    let net = folder(&w, None, "Network", 1);
    let a = host(&w, Some(net.id), "a", 5);
    let b = host(&w, None, "b", 1);
    let snap = WorkspaceSnapshot {
        folders: vec![net.clone()],
        hosts: vec![a.clone(), b.clone()],
        ..Default::default()
    };
    let mut f = HostForm::new_in(Some(net.id));
    f.name = "new".into();
    f.address = "10.0.0.9".into();
    let h = finalize_host(&f, None, w.id, &snap).unwrap();
    assert!(h.order_key > a.order_key);
    assert_eq!(h.folder, Some(net.id));
    // Unchanged folder keeps its key.
    let fb = HostForm::from_host(&b);
    assert_eq!(
        finalize_host(&fb, Some(&b), w.id, &snap).unwrap().order_key,
        b.order_key
    );
    // Moved into Network: goes last there.
    let mut fm = HostForm::from_host(&b);
    fm.folder = Some(net.id);
    assert!(finalize_host(&fm, Some(&b), w.id, &snap).unwrap().order_key > a.order_key);
    // Invalid forms are refused.
    assert!(finalize_host(&HostForm::new_in(None), None, w.id, &snap).is_err());
}

// ----- line edit -----

#[test]
fn line_edit_basics() {
    let mut e = LineEdit::new("ab");
    assert_eq!(e.cursor(), 2);
    e.left();
    e.insert("é\n");
    assert_eq!(e.text(), "aé b");
    e.home();
    e.delete();
    assert_eq!(e.text(), "é b");
    e.end();
    e.backspace();
    assert_eq!(e.text(), "é ");
    e.right();
    assert_eq!(e.split(), ("é ", ""));
    e.insert("\u{7}x");
    assert_eq!(e.text(), "é x");
    let mut m = LineEdit::multiline("a\r\nb");
    m.insert("\nc");
    assert_eq!(m.text(), "a\nb\nc");
}

// ----- host key dialog -----

#[test]
fn host_key_dialog_never_trusts_on_stray_keys() {
    use std::time::Duration;
    let late = Duration::from_secs(5);
    let early = Duration::from_millis(300);
    assert!(!trust_allowed(early));
    assert!(trust_allowed(TRUST_DELAY));
    for key in ["enter", "space", "y", "tab"] {
        assert_eq!(host_key_keypress(key, false, late), None, "{key}");
    }
    assert_eq!(
        host_key_keypress("escape", false, early),
        Some(HostKeyAnswer::Cancel)
    );
    assert_eq!(host_key_keypress("enter", true, early), None);
    assert_eq!(
        host_key_keypress("enter", true, late),
        Some(HostKeyAnswer::Trust)
    );
}

#[test]
fn private_key_summary_never_needs_the_secret() {
    fn b64(data: &[u8]) -> String {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in data.chunks(3) {
            let n = (c[0] as u32) << 16
                | (*c.get(1).unwrap_or(&0) as u32) << 8
                | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                if i <= c.len() {
                    s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }
    let blob = b64(b"openssh-key-v1\0\0\0\0\x04none\0\0\0\x0bssh-ed25519\0\0\0 secretstuff");
    let pem = format!(
        "-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n{}\n-----END OPENSSH PRIVATE KEY-----\n",
        &blob[..40],
        &blob[40..]
    );
    assert_eq!(private_key_kind(&pem), Some("ed25519"));
    assert_eq!(private_key_label(&pem), "Private key set (ed25519)");
    assert_eq!(
        private_key_kind("-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----"),
        Some("RSA")
    );
    assert_eq!(private_key_kind("hello"), None);
    assert_eq!(
        private_key_kind("-----BEGIN PUBLIC KEY-----\nx\n-----END PUBLIC KEY-----"),
        None
    );
    assert_eq!(private_key_label("not a key"), "Private key set");
}

#[test]
fn host_key_prompt_warns_when_key_type_changed() {
    use opnterm_state::host_key_prompt_text;
    let first = host_key_prompt_text(&[]);
    assert_eq!(first.title, "Unknown host key");
    assert!(first.warning.is_none());

    let changed = host_key_prompt_text(&["ssh-ed25519".to_string()]);
    assert_eq!(changed.title, "Host key type changed");
    let w = changed.warning.unwrap();
    assert!(w.contains("ssh-ed25519"), "{w}");
    assert!(w.contains("intercepting"), "{w}");
}

#[test]
fn deleted_and_synced_away_hosts_leave_no_metrics() {
    use opnterm_core::ids::HostId;
    use opnterm_core::metrics_history::HistoryPoint;
    let (_dir, mut data) = temp_data();
    let w = data.workspaces()[0].clone();
    let (a, b) = (host(&w, None, "a", 1), host(&w, None, "b", 2));
    data.save_host(&a).unwrap();
    data.save_host(&b).unwrap();
    // Removed by a sync: never in this device's data any more.
    let synced_away = HostId::new();
    let point = HistoryPoint {
        at_ms: 1_000,
        cpu: Some(5.0),
        ..HistoryPoint::default()
    };
    for h in [a.id, b.id, synced_away] {
        let s = data.store();
        s.save_sample(w.id, h, &"sample").unwrap();
        s.record_history(w.id, &[(h, point)], 1_000).unwrap();
        s.save_host_detail(w.id, h, 1_000, &"detail").unwrap();
    }
    let rows = |data: &AppData, h: HostId| {
        let s = data.store();
        (
            s.history(w.id, h, 0, i64::MAX).unwrap().len(),
            s.host_detail::<String>(w.id, h).unwrap().is_some(),
        )
    };
    // Deleted here: its sample, history and detail go.
    data.delete(w.id, a.id.0).unwrap();
    assert_eq!(rows(&data, a.id), (0, false));
    // The snapshot reloads (as after a sync): hosts not in it go too.
    data.reload(w.id).unwrap();
    assert_eq!(rows(&data, synced_away), (0, false));
    assert_eq!(rows(&data, b.id), (1, true));
    assert_eq!(data.store().samples::<String>(w.id).unwrap(), ["sample"]);
}

#[test]
fn a_typed_login_is_saved_where_the_user_chose() {
    use opnterm_core::save_login::{SaveFor, TypedLogin};
    let (_dir, mut data) = temp_data();
    let w = data.workspaces()[0].clone();
    let rack = folder(&w, None, "Rack", 1);
    data.save_folder(&rack).unwrap();
    let h = host(&w, Some(rack.id), "web1", 1);
    data.save_host(&h).unwrap();
    let offer = data.offer_to_save_login(h.id).unwrap();
    assert_eq!(
        (offer.start, offer.folder.as_deref()),
        (SaveFor::Host, Some("Rack"))
    );
    let mut login = TypedLogin {
        host: h.id,
        save: SaveFor::Folder,
        username: "root".into(),
        password: Secret::from("pw-made-up"),
    };
    assert!(data.save_typed_login(&login).unwrap());
    let snap = data.snapshot(w.id).unwrap();
    assert!(matches!(&snap.folders[0].defaults.credential,
        CredentialChoice::Own(c) if c.username == "root"));
    assert_eq!(snap.hosts[0], h, "the host keeps following its folder");
    // Locked, or gone: said, not lost in silence.
    login.host = opnterm_core::ids::HostId::new();
    assert!(!data.save_typed_login(&login).unwrap());
}
