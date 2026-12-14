// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server sessions from the apps' side (`opnterm_sync::server_run` and
//! `opnterm_sync::attach`) against the real server binary: start, attach
//! over the app's own HTTPS client, detach and attach again, end; and the
//! rule that anything keeping the server from running it is reported as
//! "unavailable", so the apps connect directly instead (Q8).
mod common;

use common::*;
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput};
use opnterm_proto::AdminSettings;
use opnterm_proto::server_sessions::{
    self as ss, Kind, Level, Policy, Protocol, Secret, Size, Target,
};
use opnterm_sync::server_run::{Start, StartError, start};
use opnterm_sync::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;
use uuid::Uuid;

const KEY: [u8; 32] = [5u8; 32];
const SIZE: Size = Size { cols: 80, rows: 24 };
const PW: &str = "a long master password for the e2e test";

type Client = ServerClient<HttpTransport>;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Says `ready`, then answers each line with `> line`.
fn line_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { break };
            std::thread::spawn(move || {
                let _ = c.write_all(b"ready\r\n");
                let mut line = Vec::new();
                let mut buf = [0u8; 1024];
                while let Ok(n) = c.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    for &b in &buf[..n] {
                        if b == b'\r' {
                            let out = format!("> {}\r\n", String::from_utf8_lossy(&line));
                            line.clear();
                            if c.write_all(out.as_bytes()).is_err() {
                                return;
                            }
                        } else if (0x20..0x7f).contains(&b) {
                            line.push(b);
                        }
                    }
                }
            });
        }
    });
    port
}

fn telnet(port: u16) -> Target {
    Target {
        protocol: Protocol::Telnet,
        address: "127.0.0.1".into(),
        port,
        username: String::new(),
        secret: Secret::None,
        known_hosts: vec![],
        jump: None,
        algorithms: vec![],
    }
}

/// Output until it holds `want`, or the close (and the output before it).
async fn read_until(h: &mut SessionHandle, want: &str) -> String {
    let mut seen = String::new();
    let got = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(ev) = h.events.recv().await {
            match ev {
                SessionEvent::Data(d) => seen.push_str(&String::from_utf8_lossy(&d)),
                SessionEvent::Closed { reason } => {
                    seen.push_str(&format!("<closed {reason:?}>"));
                }
            }
            if seen.contains(want) {
                return;
            }
        }
    })
    .await;
    assert!(got.is_ok(), "no {want:?} in {seen:?}");
    seen
}

async fn closed(h: &mut SessionHandle) -> CloseReason {
    loop {
        match tokio::time::timeout(Duration::from_secs(20), h.events.recv())
            .await
            .expect("closed in time")
        {
            Some(SessionEvent::Closed { reason }) => return reason,
            Some(SessionEvent::Data(_)) => {}
            None => panic!("no Closed event"),
        }
    }
}

#[test]
fn the_apps_run_attach_detach_and_end_server_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&KEY);
    let s = Server::start_with(
        dir.path(),
        &random_secret(),
        &[
            ("OPNTERM_SESSIONS_KEY", key.as_str()),
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
        ],
    );
    let port = line_server();
    runtime().block_on(async {
        let addr = ServerAddress::parse(&s.base).unwrap();
        let c: Client = ServerClient::new(HttpTransport::new(&addr, false).unwrap())
            .with_kdf_floor(client_kdf());
        let link = format!("http://localhost/setup/{}", s.setup_token.clone().unwrap());
        let token = parse_join_token(&link, false).unwrap();
        let out = create_account_with(&c, "admin@example.com", PW, "Test Mac", token, client_kdf())
            .await
            .unwrap();
        let SignInOutcome::SignedIn(admin) = out.next else {
            panic!("signed in")
        };
        let me = admin.session.user.id;
        let shared = SharedSession::new(admin.session);
        let pinned = ss::public_key(&KEY);
        let host = Uuid::new_v4();
        let target = telnet(port);
        let go = |pinned: Option<[u8; 32]>| {
            let (c, shared, target) = (&c, &shared, &target);
            async move {
                start(
                    c,
                    shared,
                    Start {
                        pinned: pinned.as_ref(),
                        user: me,
                        host,
                        target,
                        kind: Kind::Terminal,
                        size: Some(SIZE),
                        command: None,
                        level: Level::PerSession,
                        metrics: false,
                        ignore_mounts: Vec::new(),
                        monitor: Default::default(),
                        approval: None,
                    },
                )
                .await
            }
        };

        // Off on the server (a new server starts with them on): unavailable,
        // so the app connects directly.
        set_levels(&c, &shared, false, false).await;
        assert!(matches!(
            go(Some(pinned)).await,
            Err(StartError::Unavailable(_))
        ));
        admin_set_settings(
            &c,
            &shared,
            &AdminSettings {
                account_unlock: None,
                history_days: None,
                session_limits: None,
                registration_open: false,
                require_2fa: false,
                web_client: None,
                server_sessions: Some(Policy {
                    per_session: true,
                    stored: false,
                }),
                signin_animation: None,
                update_check: None,
                server_sessions_new_accounts: None,
                discovery: None,
                remember_days: None,
                monitoring: None,
                device_unlock: None,
            },
        )
        .await
        .unwrap();
        admin_set_server_sessions(&c, &shared, me, true)
            .await
            .unwrap();
        // A key that is not pinned, or another one: nothing is handed over.
        match go(None).await {
            Err(StartError::Unavailable(m)) => assert!(m.contains("not seen"), "{m}"),
            other => panic!("{other:?}"),
        }
        match go(Some([1u8; 32])).await {
            Err(StartError::Unavailable(m)) => assert!(m.contains("changed"), "{m}"),
            other => panic!("{other:?}"),
        }

        // Started, attached over the app's client.
        let running = go(Some(pinned)).await.unwrap();
        assert_eq!(running.host, host);
        let a = attach::attach_terminal(&c, &shared, running.id, SIZE)
            .await
            .unwrap();
        assert_eq!(a.session.id, running.id);
        let mut h = a.handle;
        read_until(&mut h, "ready").await;
        h.input
            .send(SessionInput::Data(b"from the app\r".to_vec().into()))
            .await
            .unwrap();
        read_until(&mut h, "> from the app").await;

        // Closing the tab detaches: the session keeps running.
        h.input.send(SessionInput::Close).await.unwrap();
        assert_eq!(closed(&mut h).await, CloseReason::Exited(None));
        let list = running_server_sessions(&c, &shared).await.unwrap();
        assert_eq!(list.sessions.len(), 1);

        // Attached again: the earlier output is on the screen.
        let mut h = attach::attach_terminal(&c, &shared, running.id, SIZE)
            .await
            .unwrap()
            .handle;
        read_until(&mut h, "> from the app").await;

        // Ended from another device: this one is told why, and its tab
        // does not reconnect (Exited, not Error).
        end_server_session(&c, &shared, running.id).await.unwrap();
        let seen = read_until(&mut h, "<closed").await;
        assert!(
            seen.contains("[The session on the server ended: ended from a device.]"),
            "{seen:?}"
        );
        assert!(seen.contains("<closed Exited(None)>"), "{seen:?}");
        assert!(
            attach::attach_terminal(&c, &shared, running.id, SIZE)
                .await
                .is_err()
        );
    });
    // The server gone: unavailable too.
    let base = s.base.clone();
    drop(s);
    runtime().block_on(async {
        let addr = ServerAddress::parse(&base).unwrap();
        let c: Client = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
        let shared = SharedSession::new(Session {
            user: opnterm_proto::UserInfo {
                id: Uuid::new_v4(),
                email: "a@example.com".into(),
                is_admin: false,
                totp_enabled: false,
                recovery_enrolled: None,
                username: None,
            },
            access_token: "x".into(),
            access_expires_at: u64::MAX,
            refresh_token: "y".into(),
        });
        let target = telnet(1);
        let r = start(
            &c,
            &shared,
            Start {
                pinned: Some(&ss::public_key(&KEY)),
                user: Uuid::new_v4(),
                host: Uuid::new_v4(),
                target: &target,
                kind: Kind::Terminal,
                size: None,
                command: None,
                level: Level::PerSession,
                metrics: false,
                ignore_mounts: Vec::new(),
                monitor: Default::default(),
                approval: None,
            },
        )
        .await;
        assert!(matches!(r, Err(StartError::Unavailable(_))), "{r:?}");
    });
}

/// Creates the admin account through the app's client; returns the client,
/// the session and the account's id.
async fn sign_up(s: &Server) -> (Client, SharedSession, Uuid) {
    let addr = ServerAddress::parse(&s.base).unwrap();
    let c: Client =
        ServerClient::new(HttpTransport::new(&addr, false).unwrap()).with_kdf_floor(client_kdf());
    let link = format!("http://localhost/setup/{}", s.setup_token.clone().unwrap());
    let token = parse_join_token(&link, false).unwrap();
    let out = create_account_with(&c, "admin@example.com", PW, "Test Mac", token, client_kdf())
        .await
        .unwrap();
    let SignInOutcome::SignedIn(admin) = out.next else {
        panic!("signed in")
    };
    let me = admin.session.user.id;
    (c, SharedSession::new(admin.session), me)
}

async fn set_levels(c: &Client, shared: &SharedSession, per_session: bool, stored: bool) {
    admin_set_settings(
        c,
        shared,
        &AdminSettings {
            account_unlock: None,
            history_days: None,
            session_limits: None,
            registration_open: false,
            require_2fa: false,
            web_client: None,
            server_sessions: Some(Policy {
                per_session,
                stored,
            }),
            signin_animation: None,
            update_check: None,
            server_sessions_new_accounts: None,
            discovery: None,
            remember_days: None,
            monitoring: None,
            device_unlock: None,
        },
    )
    .await
    .unwrap();
}

/// Level 2 from the app's side, against the SSH fixture: the credential is
/// kept when a session starts, the session runs and is attached to, turning
/// level 2 off deletes what was kept, and the host then falls back to level 1.
#[test]
#[ignore = "needs docker"]
fn level_2_end_to_end_with_the_apps_client() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&KEY);
    let s = Server::start_with(
        dir.path(),
        &random_secret(),
        &[
            ("OPNTERM_SESSIONS_KEY", key.as_str()),
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
        ],
    );
    runtime().block_on(async {
        let (c, shared, me) = sign_up(&s).await;
        set_levels(&c, &shared, true, true).await;
        admin_set_server_sessions(&c, &shared, me, true)
            .await
            .unwrap();
        let pinned = ss::public_key(&KEY);
        let host = Uuid::new_v4();
        let ssh = |known: Vec<ss::KnownKey>| Target {
            protocol: Protocol::Ssh,
            address: "127.0.0.1".into(),
            port: 2222,
            username: "opnterm".into(),
            secret: Secret::Password {
                password: zeroize::Zeroizing::new("opnterm".into()),
            },
            known_hosts: known,
            jump: None,
            algorithms: vec![],
        };
        let go = |target: Target, level: Level| {
            let (c, shared, pinned) = (&c, &shared, &pinned);
            async move {
                start(
                    c,
                    shared,
                    Start {
                        pinned: Some(pinned),
                        user: me,
                        host,
                        target: &target,
                        kind: Kind::Terminal,
                        size: Some(SIZE),
                        command: None,
                        level,
                        metrics: true,
                        ignore_mounts: Vec::new(),
                        monitor: Default::default(),
                        approval: None,
                    },
                )
                .await
            }
        };

        // The server has not seen the host's key trusted: the app asks.
        let known = match go(ssh(vec![]), Level::Stored).await {
            Err(StartError::HostKeyUnknown {
                host,
                port,
                algorithm,
                fingerprint,
                ..
            }) => ss::KnownKey {
                host,
                port,
                algorithm,
                fingerprint_sha256: fingerprint,
            },
            other => panic!("{other:?}"),
        };
        let running = go(ssh(vec![known.clone()]), Level::Stored).await.unwrap();
        assert_eq!(running.level, Level::Stored);

        // Kept on the server, with "Collect metrics".
        let kept = level2::stored_credentials(&c, &shared).await.unwrap();
        assert_eq!(kept.credentials.len(), 1);
        assert_eq!(
            (kept.credentials[0].host, kept.credentials[0].metrics),
            (host, true)
        );

        // Attached over the app's client.
        let mut h = attach::attach_terminal(&c, &shared, running.id, SIZE)
            .await
            .unwrap()
            .handle;
        h.input
            .send(SessionInput::Data(b"echo kept-$((40+2))\r".to_vec().into()))
            .await
            .unwrap();
        read_until(&mut h, "kept-42").await;
        end_server_session(&c, &shared, running.id).await.unwrap();

        // Level 2 off: what was kept is deleted, and the host falls back to
        // level 1 (handed over for the session only).
        set_levels(&c, &shared, true, false).await;
        assert!(
            level2::stored_credentials(&c, &shared)
                .await
                .unwrap()
                .credentials
                .is_empty()
        );
        let running = go(ssh(vec![known]), Level::Stored).await.unwrap();
        assert_eq!(running.level, Level::PerSession);
        assert!(
            level2::stored_credentials(&c, &shared)
                .await
                .unwrap()
                .credentials
                .is_empty()
        );
        end_server_session(&c, &shared, running.id).await.unwrap();
    });
    // The password never reached the disk.
    s.stop();
    assert!(files_with(dir.path(), b"\"opnterm\"").is_empty());
}

/// The tmux browser of a host that runs on the server: commands run on a
/// Files session's SSH connection, one request each; another account's
/// session can't be used, and a Telnet session has no SSH to run them on.
#[test]
#[ignore = "needs docker"]
fn commands_run_on_a_files_session() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&KEY);
    let s = Server::start_with(
        dir.path(),
        &random_secret(),
        &[
            ("OPNTERM_SESSIONS_KEY", key.as_str()),
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
        ],
    );
    let port = line_server();
    runtime().block_on(async {
        let (c, shared, me) = sign_up(&s).await;
        set_levels(&c, &shared, true, false).await;
        admin_set_server_sessions(&c, &shared, me, true)
            .await
            .unwrap();
        let pinned = ss::public_key(&KEY);
        let go = |target: Target, kind: Kind| {
            let (c, shared, pinned) = (&c, &shared, &pinned);
            async move {
                start(
                    c,
                    shared,
                    Start {
                        pinned: Some(pinned),
                        user: me,
                        host: Uuid::new_v4(),
                        target: &target,
                        kind,
                        size: None,
                        command: None,
                        level: Level::PerSession,
                        metrics: false,
                        ignore_mounts: Vec::new(),
                        monitor: Default::default(),
                        approval: None,
                    },
                )
                .await
            }
        };
        let mut ssh = Target {
            protocol: Protocol::Ssh,
            address: "127.0.0.1".into(),
            port: 2222,
            username: "opnterm".into(),
            secret: Secret::Password {
                password: zeroize::Zeroizing::new("opnterm".into()),
            },
            known_hosts: vec![],
            jump: None,
            algorithms: vec![],
        };
        if let Err(StartError::HostKeyUnknown {
            host,
            port,
            algorithm,
            fingerprint,
            ..
        }) = go(ssh.clone(), Kind::Files).await
        {
            ssh.known_hosts = vec![ss::KnownKey {
                host,
                port,
                algorithm,
                fingerprint_sha256: fingerprint,
            }];
        }
        let files = go(ssh, Kind::Files).await.unwrap();

        let out = server_session_exec(&c, &shared, files.id, "echo hi-$((40+2)); exit 3")
            .await
            .unwrap();
        assert_eq!((out.stdout.as_str(), out.status), ("hi-42\n", Some(3)));
        let list = server_session_exec(
            &c,
            &shared,
            files.id,
            &opnterm_core::tmux::tmux_list_command(),
        )
        .await
        .unwrap();
        assert_eq!(list.status, Some(0), "{list:?}");

        // Compress and Extract on a server session: started in the
        // background (the route stops waiting after a short time and returns
        // only stdout), then asked about until it ends.
        use opnterm_core::archive::{
            Dest, Format, Outcome, background_check, background_start, compress_command,
            extract_command, outcome, read_background,
        };
        let run = |command: String| {
            let (c, shared) = (&c, &shared);
            async move {
                let started = server_session_exec(c, shared, files.id, &background_start(&command))
                    .await
                    .unwrap();
                let dir = started.stdout.trim().to_string();
                assert!(dir.starts_with('/'), "{started:?}");
                for _ in 0..100 {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    let o = server_session_exec(c, shared, files.id, &background_check(&dir))
                        .await
                        .unwrap();
                    if let Some(r) = read_background(&o.stdout) {
                        let (exit, err) = r.unwrap();
                        return outcome(exit, &err);
                    }
                }
                panic!("still running");
            }
        };
        let home = server_session_exec(
            &c,
            &shared,
            files.id,
            "d=$(mktemp -d) && mkdir \"$d/it's\" && echo one > \"$d/it's/a.txt\" && echo \"$d\"",
        )
        .await
        .unwrap()
        .stdout
        .trim()
        .to_string();
        let item = vec!["it's".to_string()];
        let tgz = compress_command(&home, &item, "it.tar.gz", Format::TarGz).unwrap();
        assert_eq!(run(tgz.clone()).await, Outcome::Done);
        assert_eq!(run(tgz).await, Outcome::Exists("it.tar.gz".into()));
        let x = extract_command(&home, "it.tar.gz", &Dest::Folder("out".into())).unwrap();
        assert_eq!(run(x).await, Outcome::Done);
        let got = server_session_exec(
            &c,
            &shared,
            files.id,
            &format!("cat \"{home}/out/it's/a.txt\"; rm -rf \"{home}\""),
        )
        .await
        .unwrap();
        assert_eq!(got.stdout, "one\n");

        // Nothing to run it on: an unknown session, an empty command, a
        // Telnet session.
        assert!(
            server_session_exec(&c, &shared, Uuid::new_v4(), "true")
                .await
                .is_err()
        );
        assert!(
            server_session_exec(&c, &shared, files.id, "")
                .await
                .is_err()
        );
        let telnet = go(telnet(port), Kind::Terminal).await.unwrap();
        assert!(
            server_session_exec(&c, &shared, telnet.id, "true")
                .await
                .is_err()
        );
        end_server_session(&c, &shared, telnet.id).await.unwrap();
        end_server_session(&c, &shared, files.id).await.unwrap();
    });
}

/// Files under `dir` (recursively) holding `needle`.
fn files_with(dir: &std::path::Path, needle: &[u8]) -> Vec<String> {
    let mut hits = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if std::fs::read(&p)
                .unwrap()
                .windows(needle.len())
                .any(|w| w == needle)
            {
                hits.push(p.display().to_string());
            }
        }
    }
    hits
}

/// Level 1 keeps nothing on disk: a whole session (what the host showed and
/// what was typed) and the handed-over credential appear in no file of the
/// server's data directory, the database's journal included.
#[test]
fn level_1_writes_nothing_of_a_session_to_disk() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&KEY);
    let s = Server::start_with(
        dir.path(),
        &random_secret(),
        &[
            ("OPNTERM_SESSIONS_KEY", key.as_str()),
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
        ],
    );
    let port = line_server();
    runtime().block_on(async {
        let (c, shared, me) = sign_up(&s).await;
        set_levels(&c, &shared, true, false).await;
        admin_set_server_sessions(&c, &shared, me, true)
            .await
            .unwrap();
        let pinned = ss::public_key(&KEY);
        let target = telnet(port);
        let running = start(
            &c,
            &shared,
            Start {
                pinned: Some(&pinned),
                user: me,
                host: Uuid::new_v4(),
                target: &target,
                kind: Kind::Terminal,
                size: Some(SIZE),
                command: None,
                level: Level::PerSession,
                metrics: false,
                ignore_mounts: Vec::new(),
                monitor: Default::default(),
                approval: None,
            },
        )
        .await
        .unwrap();
        let mut h = attach::attach_terminal(&c, &shared, running.id, SIZE)
            .await
            .unwrap()
            .handle;
        read_until(&mut h, "ready").await;
        h.input
            .send(SessionInput::Data(b"typed-secret-7f3a9c\r".to_vec().into()))
            .await
            .unwrap();
        read_until(&mut h, "> typed-secret-7f3a9c").await;
        end_server_session(&c, &shared, running.id).await.unwrap();
        // A level 1 SSH handoff that is never used: its password too.
        let b = ss::seal(
            &pinned,
            me,
            Uuid::new_v4(),
            Level::PerSession,
            now(),
            &Target {
                protocol: Protocol::Ssh,
                address: "127.0.0.1".into(),
                port: 1,
                username: "u".into(),
                secret: Secret::Password {
                    password: zeroize::Zeroizing::new("handed-over-pw-51d2".into()),
                },
                known_hosts: vec![],
                jump: None,
                algorithms: vec![],
            },
        )
        .unwrap();
        hand_off(&c, &shared, &b).await.unwrap();
    });
    s.stop();
    for needle in [
        &b"typed-secret-7f3a9c"[..],
        b"handed-over-pw-51d2",
        key.as_bytes(),
    ] {
        let hits = files_with(dir.path(), needle);
        assert!(
            hits.is_empty(),
            "{} in {hits:?}",
            String::from_utf8_lossy(needle)
        );
    }
}
