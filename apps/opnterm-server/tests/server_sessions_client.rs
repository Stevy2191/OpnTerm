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

/// What to start on `host`.
fn on(host: Uuid, kind: Kind) -> Start {
    Start {
        host,
        no_forwards: false,
        kind,
        size: (kind == Kind::Terminal).then_some(SIZE),
        command: None,
        approval: None,
    }
}

/// Runs the harness's blocking requests inside the async tests.
fn seed<R>(f: impl FnOnce(&str) -> R, shared: &SharedSession) -> R {
    let at = shared.session().access_token.clone();
    tokio::task::block_in_place(|| f(at.expose()))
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
        let go = |host: Uuid| start(&c, &shared, on(host, Kind::Terminal));

        // Not handed over yet: unavailable, saying what to do.
        match go(Uuid::new_v4()).await {
            Err(StartError::Unavailable(m)) => assert_eq!(m, opnterm_proto::hub::NOT_MOVED),
            other => panic!("{other:?}"),
        }
        let host = seed(
            |at| moved::Moved::new(&s, at, me).telnet(&s, at, port),
            &shared,
        );

        // Off on the server (a new server starts with them on): unavailable,
        // so the app connects directly.
        set_levels(&c, &shared, false, false).await;
        assert!(matches!(go(host).await, Err(StartError::Unavailable(_))));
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
        // Started, attached over the app's client.
        let running = go(host).await.unwrap();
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
        let r = start(&c, &shared, on(Uuid::new_v4(), Kind::Terminal)).await;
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

/// An SSH host from the app's side: the app asks about its key, the answer
/// syncs, and the session runs with the login of the workspace, which never
/// reaches the server's disk readable.
#[test]
fn an_ssh_host_runs_once_its_key_is_trusted() {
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
    let sshd = ssh_host::SshHost::start();
    runtime().block_on(async {
        let (c, shared, me) = sign_up(&s).await;
        let (m, host) = seed(
            |at| {
                let m = moved::Moved::new(&s, at, me);
                let host = m.ssh(&s, at, sshd.port);
                (m, host)
            },
            &shared,
        );
        let go = || start(&c, &shared, on(host, Kind::Terminal));
        match go().await {
            Err(StartError::HostKeyUnknown {
                host,
                port,
                fingerprint,
                ..
            }) => {
                assert_eq!((host.as_str(), port), ("127.0.0.1", sshd.port));
                seed(|at| m.trust(&s, at, port, &fingerprint), &shared);
            }
            other => panic!("{other:?}"),
        }
        let running = go().await.unwrap();
        let mut h = attach::attach_terminal(&c, &shared, running.id, SIZE)
            .await
            .unwrap()
            .handle;
        h.input
            .send(SessionInput::Data(b"typed over ssh\r".to_vec().into()))
            .await
            .unwrap();
        read_until(&mut h, "> typed over ssh").await;
        end_server_session(&c, &shared, running.id).await.unwrap();
    });
    s.stop();
    for needle in [ssh_host::PASSWORD, "typed over ssh"] {
        let hits = files_with(dir.path(), needle.as_bytes());
        assert!(hits.is_empty(), "{needle} in {hits:?}");
    }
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
        let (m, ssh, telnet) = seed(
            |at| {
                let m = moved::Moved::new(&s, at, me);
                let login = moved::login(m.ws, "opnterm", "opnterm");
                let ssh = m.ssh_as(&s, at, 2222, &login);
                let telnet = m.telnet(&s, at, port);
                (m, ssh, telnet)
            },
            &shared,
        );
        let go = |host: Uuid, kind: Kind| start(&c, &shared, on(host, kind));
        if let Err(StartError::HostKeyUnknown {
            port,
            algorithm,
            fingerprint,
            ..
        }) = go(ssh, Kind::Files).await
        {
            let mut key = moved::known(port, &fingerprint);
            key.algorithm = algorithm;
            let e = moved::env(m.ws, "known_host", key);
            seed(|at| m.put(&s, at, Uuid::new_v4(), &e), &shared);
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
        let telnet = go(telnet, Kind::Terminal).await.unwrap();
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
        let host = seed(
            |at| moved::Moved::new(&s, at, me).telnet(&s, at, port),
            &shared,
        );
        let running = start(&c, &shared, on(host, Kind::Terminal)).await.unwrap();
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
