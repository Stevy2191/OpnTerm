// SPDX-License-Identifier: GPL-3.0-or-later
//! Quick connect: `user@host:port` typed in the host search.
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::{CredentialChoice, CredentialKind, Protocol};
use opnterm_core::quick::{QuickTarget, parse, quick_host, saved_form};

fn t(user: Option<&str>, host: &str, port: Option<u16>, protocol: Protocol) -> QuickTarget {
    QuickTarget {
        user: user.map(str::to_string),
        host: host.into(),
        port,
        protocol,
    }
}

#[test]
fn reads_user_host_and_port() {
    use Protocol::*;
    assert_eq!(
        parse("root@10.0.0.5:2222"),
        Some(t(Some("root"), "10.0.0.5", Some(2222), Ssh))
    );
    assert_eq!(
        parse("  admin@nas.lan "),
        Some(t(Some("admin"), "nas.lan", None, Ssh))
    );
    assert_eq!(parse("nas.lan:22"), Some(t(None, "nas.lan", Some(22), Ssh)));
    assert_eq!(
        parse("192.168.1.1"),
        Some(t(None, "192.168.1.1", None, Ssh))
    );
    assert_eq!(
        parse("pi@raspberrypi"),
        Some(t(Some("pi"), "raspberrypi", None, Ssh))
    );
    assert_eq!(
        parse("ssh://me@h.example:2200"),
        Some(t(Some("me"), "h.example", Some(2200), Ssh))
    );
    assert_eq!(
        parse("telnet://switch-1:23"),
        Some(t(None, "switch-1", Some(23), Telnet))
    );
    assert_eq!(
        parse("root@[fd00::1]:22"),
        Some(t(Some("root"), "fd00::1", Some(22), Ssh))
    );
    assert_eq!(parse("[fd00::1]"), Some(t(None, "fd00::1", None, Ssh)));
}

#[test]
fn plain_search_words_are_not_addresses() {
    // A word with no @, port, dot or scheme is a search, not a host.
    for text in [
        "web",
        "",
        "  ",
        "my server",
        "a@",
        "@h",
        "h:",
        "h:0",
        "h:70000",
        "h:x",
        "u@h@g",
        "a b@c",
        "ftp://h",
        "[fd00::1",
        "h/x",
    ] {
        assert_eq!(parse(text), None, "{text:?}");
    }
}

#[test]
fn the_text_reads_back() {
    assert_eq!(
        parse("root@10.0.0.5:2222").unwrap().text(),
        "root@10.0.0.5:2222"
    );
    assert_eq!(parse("nas.lan").unwrap().text(), "nas.lan");
    assert_eq!(parse("telnet://sw:23").unwrap().text(), "telnet://sw:23");
    assert_eq!(
        parse("root@[fd00::1]:22").unwrap().text(),
        "root@[fd00::1]:22"
    );
}

#[test]
fn a_quick_host_asks_for_the_password_with_the_user_filled_in() {
    let ws = WorkspaceId::new();
    let h = quick_host(&parse("root@10.0.0.5:2222").unwrap(), ws);
    assert_eq!(h.workspace, ws);
    assert_eq!(h.name, "root@10.0.0.5:2222");
    assert_eq!((h.address.as_str(), h.port), ("10.0.0.5", Some(2222)));
    assert_eq!(h.protocol, Protocol::Ssh);
    assert_eq!(h.folder, None);
    match &h.settings.credential {
        CredentialChoice::Own(c) => {
            assert_eq!(c.username, "root");
            assert!(c.kind.secret_missing());
            assert!(matches!(c.kind, CredentialKind::VaultPassword { .. }));
        }
        other => panic!("{other:?}"),
    }
    // No user: the workspace's default credential, if any.
    let h = quick_host(&parse("nas.lan:22").unwrap(), ws);
    assert_eq!(h.settings.credential, CredentialChoice::Inherit);
    assert_eq!(h.port, None, "the default port is not stored");
    // Saved as a host, it asks every time: no empty password is stored.
    let saved = saved_form(&quick_host(&parse("root@h.lan").unwrap(), ws));
    match &saved.settings.credential {
        CredentialChoice::Own(c) => {
            assert_eq!(
                (c.username.as_str(), &c.kind),
                ("root", &CredentialKind::AskEveryTime)
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(saved.name, "root@h.lan");
    // Each quick host is new.
    assert_ne!(quick_host(&parse("nas.lan").unwrap(), ws).id, h.id);
}

#[test]
fn loose_parse_takes_a_bare_name() {
    use opnterm_core::quick::parse_loose;
    assert_eq!(parse("nas"), None);
    assert_eq!(
        parse_loose("nas"),
        Some(t(None, "nas", None, Protocol::Ssh))
    );
    assert_eq!(
        parse_loose("ssh://root@nas:2200"),
        Some(t(Some("root"), "nas", Some(2200), Protocol::Ssh))
    );
    assert_eq!(parse_loose("two words"), None);
    assert_eq!(parse_loose(""), None);
}

#[test]
fn recents_are_newest_first_unique_and_capped() {
    use opnterm_core::quick::{MAX_RECENT, Recents};
    let mut r = Recents::default();
    r.add("a@x");
    r.add("b@x");
    r.add("a@x");
    assert_eq!(r.0, ["a@x", "b@x"]);
    for i in 0..20 {
        r.add(&format!("h{i}.lan"));
    }
    assert_eq!(r.0.len(), MAX_RECENT);
    assert_eq!(r.0[0], "h19.lan");
    r.clear();
    assert!(r.0.is_empty());
}

#[test]
fn recents_survive_a_file_round_trip() {
    use opnterm_core::quick::Recents;
    let dir = std::env::temp_dir().join(format!("opnterm-recents-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(Recents::FILE);
    let mut r = Recents::default();
    r.add("a@x");
    r.add("b@y:2222");
    r.save(&path);
    assert_eq!(Recents::load(&path), r);
    assert!(Recents::load(&dir.join("missing.json")).0.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_address_field_is_split_into_its_parts() {
    use opnterm_core::quick::parts;
    let p = parts("root@10.0.0.5:2222").unwrap();
    assert_eq!(
        (p.user.as_deref(), p.host.as_str(), p.port, p.protocol),
        (Some("root"), "10.0.0.5", Some(2222), None)
    );
    let p = parts("telnet://switch").unwrap();
    assert_eq!(
        (p.host.as_str(), p.protocol),
        ("switch", Some(Protocol::Telnet))
    );
    assert_eq!(parts("[fd00::1]:22").unwrap().host, "fd00::1");
    // Only an address: nothing to split, and nothing to break.
    for t in [
        "10.0.0.5",
        "nas",
        "host.example.com",
        "fd00::1",
        "",
        "a b",
        "10.0.0.5:x",
    ] {
        assert_eq!(parts(t), None, "{t}");
    }
}
