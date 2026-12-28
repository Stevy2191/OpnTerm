// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Android app's core linking this server: two phones sign in to the
//! same account, a host saved on one reaches the other through sync, the
//! session survives locking, and signing out and removing work.
mod common;

use common::*;
use opnterm_mobile::{Core, HostInput, LinkStep, NetworkChoice, SnippetInput};
use opnterm_sync::*;

const PW: &str = "a long master password for the phone test";
const EMAIL: &str = "admin@example.com";

fn phone() -> (tempfile::TempDir, std::sync::Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
    // The same password as the account: one unlock opens both.
    core.create_vault(PW.into()).unwrap();
    (dir, core)
}

fn link(core: &Core, base: &str, device: &str) -> String {
    let check = core.link_check(base.into(), false).unwrap();
    assert!(!check.needs_http_ok, "{check:?}");
    match core
        .link_sign_in(EMAIL.into(), PW.into(), device.into())
        .unwrap()
    {
        LinkStep::Done { workspace_id } => workspace_id,
        other => panic!("expected to be linked, got {other:?}"),
    }
}

fn host(name: &str, workspace_id: Option<String>) -> HostInput {
    HostInput {
        id: None,
        name: name.into(),
        address: "10.1.2.3".into(),
        port: None,
        protocol: "ssh".into(),
        username: "admin".into(),
        password: Some("router-password".into()),
        network: NetworkChoice::Inherit,
        workspace_id,
        tmux: None,
        private_key: None,
        key_passphrase: None,
        jump_host_id: None,
        about: None,
        credential_id: None,
        sections: None,
        winrm_http: None,
    }
}

fn names(core: &Core) -> Vec<(String, String)> {
    let mut v: Vec<_> = core
        .hosts()
        .unwrap()
        .into_iter()
        .map(|h| (h.workspace, h.name))
        .collect();
    v.sort();
    v
}

#[test]
fn two_phones_link_and_sync() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &random_secret());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let addr = ServerAddress::parse(&server.base).unwrap();
        let c = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
        let tok = JoinToken::Setup(server.setup_token.clone().unwrap());
        create_account(&c, EMAIL, PW, "Mac", Some(tok))
            .await
            .unwrap();
    });

    // A plain http:// address on the internet is refused outright.
    let (_d0, a) = phone();
    assert!(a.link_check("http://example.com".into(), false).is_err());

    let ws_a = link(&a, &server.base, "Phone A");
    let servers = a.linked_servers();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].status, "signed_in");
    assert_eq!(servers[0].email, EMAIL);
    let choices = a.workspaces();
    assert_eq!(choices.len(), 2, "{choices:?}");
    assert_eq!(choices[0].server, None, "the Local workspace comes first");
    assert_eq!(choices[1].id, ws_a);

    a.save_host(host("local-only", None)).unwrap();
    a.save_host(host("core-router", Some(ws_a.clone())))
        .unwrap();
    a.sync_servers();
    assert!(a.linked_servers()[0].last_sync.is_some());

    // The second phone gets the synced host, not the local one.
    let (_d1, b) = phone();
    link(&b, &server.base, "Phone B");
    assert!(b.sync_servers(), "the pull changed local data");
    // Its new, empty workspace gave way to the account's.
    let ws: Vec<String> = b.linked_servers()[0]
        .workspaces
        .iter()
        .map(|w| w.id.clone())
        .collect();
    assert_eq!(ws, vec![ws_a.clone()]);
    assert_eq!(
        names(&b),
        vec![(EMAIL.to_string(), "core-router".to_string())]
    );

    // Edited on B, synced back to A.
    let id = b.hosts().unwrap()[0].id.clone();
    let mut edit = host("core-router-2", None);
    edit.id = Some(id);
    edit.password = None;
    b.save_host(edit).unwrap();
    b.sync_servers();
    a.sync_servers();
    assert_eq!(
        names(&a),
        vec![
            ("Local workspace".to_string(), "local-only".to_string()),
            (EMAIL.to_string(), "core-router-2".to_string()),
        ]
    );

    // Snippets: one saved on A in the server's workspace reaches B, an
    // edit on B comes back, and the phone's own stays on the phone.
    a.save_snippet(SnippetInput {
        host_ids: None,
        folder: None,
        id: None,
        name: "phone only".into(),
        body: "uptime".into(),
        workspace_id: None,
    })
    .unwrap();
    a.save_snippet(SnippetInput {
        host_ids: None,
        folder: None,
        id: None,
        name: "Bounce port".into(),
        body: "int {port}\nshut\nno shut".into(),
        workspace_id: Some(ws_a.clone()),
    })
    .unwrap();
    a.sync_servers();
    b.sync_servers();
    let on_b = b.snippets().unwrap();
    let on_b: Vec<_> = on_b.iter().filter(|s| s.synced).collect();
    assert_eq!(on_b.len(), 1, "{on_b:?}");
    assert_eq!(
        (on_b[0].name.as_str(), on_b[0].workspace_id.as_str()),
        ("Bounce port", ws_a.as_str())
    );
    b.save_snippet(SnippetInput {
        host_ids: None,
        folder: None,
        id: Some(on_b[0].id.clone()),
        name: "Bounce".into(),
        body: "int {port}".into(),
        workspace_id: None,
    })
    .unwrap();
    b.sync_servers();
    a.sync_servers();
    let on_a: Vec<(String, bool)> = a
        .snippets()
        .unwrap()
        .into_iter()
        .map(|s| (s.name, s.synced))
        .collect();
    assert_eq!(
        on_a,
        vec![
            ("phone only".to_string(), false),
            ("Bounce".to_string(), true)
        ]
    );

    // Locked: server hosts are gone with the rest; the unlock opens the
    // account too and the next sync resumes the session.
    a.lock();
    assert_eq!(a.linked_servers()[0].status, "locked");
    a.unlock(PW.into()).unwrap();
    assert_eq!(names(&a).len(), 2);
    a.sync_servers();
    assert_eq!(a.linked_servers()[0].status, "signed_in");
    assert_eq!(a.linked_servers()[0].error, None);

    // Signed out: its hosts stay (offline), syncing stops.
    let account = a.linked_servers()[0].id.clone();
    a.sign_out_server(account.clone()).unwrap();
    assert_eq!(a.linked_servers()[0].status, "signed_out");
    a.sync_servers();
    assert_eq!(a.linked_servers()[0].status, "signed_out");
    assert_eq!(names(&a).len(), 2);

    // Linking again signs the same account back in.
    assert_eq!(link(&a, &server.base, "Phone A"), ws_a);
    a.sync_servers();
    assert_eq!(a.linked_servers()[0].status, "signed_in");

    // Removed: only the Local workspace is left.
    a.remove_server(account).unwrap();
    assert!(a.linked_servers().is_empty());
    assert_eq!(
        names(&a),
        vec![("Local workspace".to_string(), "local-only".to_string())]
    );

    // The other phone is unaffected.
    b.sync_servers();
    assert_eq!(b.linked_servers()[0].status, "signed_in");
}

#[test]
fn two_factor_code_on_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &random_secret());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let recovery_codes = rt.block_on(async {
        let addr = ServerAddress::parse(&server.base).unwrap();
        let c = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
        let tok = JoinToken::Setup(server.setup_token.clone().unwrap());
        let out = create_account(&c, EMAIL, PW, "Mac", Some(tok))
            .await
            .unwrap();
        let SignInOutcome::SignedIn(me) = out.next else {
            panic!("expected a session");
        };
        let shared = SharedSession::new(me.session);
        let setup = start_two_factor(&c, &shared, &me.header, PW).await.unwrap();
        let mut app = Authenticator::from_setup(&serde_json::to_value(&setup).unwrap());
        confirm_two_factor(&c, &shared, &app.code()).await.unwrap()
    });

    let (_d, phone) = phone();
    phone.link_check(server.base.clone(), false).unwrap();
    let step = phone
        .link_sign_in(EMAIL.into(), PW.into(), "Phone".into())
        .unwrap();
    assert_eq!(step, LinkStep::Code);
    // A wrong code keeps the sign-in waiting for the right one.
    assert!(phone.link_code("000000".into()).is_err());
    let step = phone.link_code(recovery_codes[0].clone()).unwrap();
    assert!(matches!(step, LinkStep::Done { .. }), "{step:?}");
    phone.sync_servers();
    assert_eq!(phone.linked_servers()[0].status, "signed_in");
}

/// Two servers on one phone (work and home, say): each account keeps its
/// own workspace, hosts sync only with their own server, and removing one
/// leaves the other.
#[test]
fn one_phone_links_two_servers() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let start = |dir: &std::path::Path| {
        let server = Server::start(dir, &random_secret());
        rt.block_on(async {
            let addr = ServerAddress::parse(&server.base).unwrap();
            let c = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
            let tok = JoinToken::Setup(server.setup_token.clone().unwrap());
            create_account(&c, EMAIL, PW, "Mac", Some(tok))
                .await
                .unwrap();
        });
        server
    };
    let (d1, d2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (work, home) = (start(d1.path()), start(d2.path()));

    let (_d, phone_a) = phone();
    let ws_work = link(&phone_a, &work.base, "Phone");
    let ws_home = link(&phone_a, &home.base, "Phone");
    assert_ne!(ws_work, ws_home);
    let servers = phone_a.linked_servers();
    assert_eq!(servers.len(), 2, "{servers:?}");
    assert!(
        servers.iter().all(|s| s.status == "signed_in"),
        "{servers:?}"
    );
    assert_ne!(servers[0].url, servers[1].url, "{servers:?}");
    // Each server's status card: the phone's account is each one's admin.
    for s in &servers {
        let card = phone_a.server_status(s.id.clone()).unwrap();
        assert_eq!(card.version, env!("CARGO_PKG_VERSION"));
        assert!(card.database_ok && card.failed_sign_ins_all, "{card:?}");
        assert_eq!(card.failed_sign_ins, 0, "{card:?}");
    }
    phone_a
        .save_host(host("work-router", Some(ws_work.clone())))
        .unwrap();
    phone_a
        .save_host(host("home-nas", Some(ws_home.clone())))
        .unwrap();
    phone_a.sync_servers();
    let ws_of = |core: &Core, name: &str| {
        core.hosts()
            .unwrap()
            .into_iter()
            .find(|h| h.name == name)
            .map(|h| h.workspace_id)
    };
    assert_eq!(ws_of(&phone_a, "work-router"), Some(ws_work.clone()));
    assert_eq!(ws_of(&phone_a, "home-nas"), Some(ws_home.clone()));

    // Another phone on the home server only gets the home host.
    let (_d2, phone_b) = phone();
    link(&phone_b, &home.base, "Phone B");
    phone_b.sync_servers();
    let on_b: Vec<String> = phone_b
        .hosts()
        .unwrap()
        .into_iter()
        .map(|h| h.name)
        .collect();
    assert_eq!(on_b, vec!["home-nas".to_string()]);

    // Removing the work server leaves the home one.
    let work_id = servers
        .iter()
        .find(|s| s.workspaces.iter().any(|w| w.id == ws_work))
        .unwrap()
        .id
        .clone();
    phone_a.remove_server(work_id).unwrap();
    assert_eq!(phone_a.linked_servers().len(), 1);
    let left: Vec<String> = phone_a
        .hosts()
        .unwrap()
        .into_iter()
        .map(|h| h.name)
        .collect();
    assert_eq!(left, vec!["home-nas".to_string()]);
    phone_a.sync_servers();
    assert_eq!(phone_a.linked_servers()[0].status, "signed_in");
}

/// Says `ready`, then answers each line with `> line`.
fn line_server() -> u16 {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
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

struct Quiet;
impl opnterm_mobile::SessionListener for Quiet {
    fn on_screen_changed(&self) {}
    fn on_prompt(&self, p: opnterm_mobile::Prompt) {
        panic!("unexpected question: {p:?}");
    }
    fn on_connected(&self) {}
    fn on_closed(&self, _reason: String) {}
}

fn screen_text(s: &opnterm_mobile::Session) -> String {
    s.screen()
        .lines
        .iter()
        .map(|l| l.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn wait_screen(s: &opnterm_mobile::Session, want: &str) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let text = screen_text(s);
        if text.contains(want) {
            return;
        }
        assert!(
            std::time::Instant::now() < end,
            "never saw {want:?}:\n{text}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[test]
fn a_phone_runs_a_host_on_the_server_and_attaches_again() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&[5u8; 32]);
    let server = Server::start_with(
        dir.path(),
        &random_secret(),
        &[
            ("OPNTERM_SESSIONS_KEY", key.as_str()),
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
        ],
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let addr = ServerAddress::parse(&server.base).unwrap();
    let c = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
    let shared = rt.block_on(async {
        let tok = JoinToken::Setup(server.setup_token.clone().unwrap());
        let out = create_account(&c, EMAIL, PW, "Mac", Some(tok))
            .await
            .unwrap();
        let SignInOutcome::SignedIn(admin) = out.next else {
            panic!("signed in")
        };
        SharedSession::new(admin.session)
    });
    let running = |rt: &tokio::runtime::Runtime| {
        rt.block_on(running_server_sessions(&c, &shared))
            .unwrap()
            .sessions
            .len()
    };

    let (_d, phone) = phone();
    let ws = link(&phone, &server.base, "Phone");
    // The server runs hosts of workspaces it was handed.
    phone.sync_servers();
    let account = phone.linked_servers()[0].id.clone();
    phone.answer_hand_over(account, true);
    phone.sync_servers();
    let port = line_server();
    let id = phone
        .save_host(HostInput {
            id: None,
            name: "switch".into(),
            address: "127.0.0.1".into(),
            port: Some(port),
            protocol: "telnet".into(),
            username: String::new(),
            password: None,
            network: NetworkChoice::Inherit,
            workspace_id: Some(ws),
            tmux: None,
            private_key: None,
            key_passphrase: None,
            jump_host_id: None,
            about: None,
            credential_id: None,
            sections: None,
            winrm_http: None,
        })
        .unwrap();
    let h = phone
        .hosts()
        .unwrap()
        .into_iter()
        .find(|h| h.id == id)
        .unwrap();
    assert!(h.on_server);

    // Saved just now: connecting sends it to the server first.
    let term = phone
        .clone()
        .connect(id.clone(), 80, 24, std::sync::Arc::new(Quiet))
        .unwrap();
    wait_screen(&term, "ready");
    assert!(term.on_server());
    term.send_text("hello\r".into());
    wait_screen(&term, "> hello");
    assert_eq!(running(&rt), 1);

    // The phone lets go (asleep, out of signal): the session keeps running
    // there, and connecting again attaches to it rather than starting one.
    term.disconnect();
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(running(&rt), 1);
    let again = phone
        .clone()
        .connect(id.clone(), 80, 24, std::sync::Arc::new(Quiet))
        .unwrap();
    wait_screen(&again, "> hello");
    assert!(again.on_server());
    again.send_text("again\r".into());
    wait_screen(&again, "> again");
    assert_eq!(running(&rt), 1);
    again.disconnect();
}

/// Passes on what a session asks and why it closed.
struct Told(std::sync::Mutex<std::sync::mpsc::Sender<Result<u64, String>>>);
impl opnterm_mobile::SessionListener for Told {
    fn on_screen_changed(&self) {}
    fn on_prompt(&self, p: opnterm_mobile::Prompt) {
        let opnterm_mobile::Prompt::HostKey { id, .. } = p else {
            panic!("unexpected question: {p:?}");
        };
        let _ = self.0.lock().unwrap().send(Ok(id));
    }
    fn on_connected(&self) {}
    fn on_closed(&self, reason: String) {
        let _ = self.0.lock().unwrap().send(Err(reason));
    }
}

/// The server's one try is all: the phone doesn't sign in too.
#[test]
fn a_login_windows_refused_the_server_is_not_tried_from_the_phone() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&[5u8; 32]);
    let server = Server::start_with(
        dir.path(),
        &random_secret(),
        &[
            ("OPNTERM_SESSIONS_KEY", key.as_str()),
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
        ],
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let addr = ServerAddress::parse(&server.base).unwrap();
    let c = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
    let tok = JoinToken::Setup(server.setup_token.clone().unwrap());
    rt.block_on(create_account(&c, EMAIL, PW, "Mac", Some(tok)))
        .unwrap();
    let (_d, phone) = phone();
    let ws = link(&phone, &server.base, "Phone");
    phone.sync_servers();
    let account = phone.linked_servers()[0].id.clone();
    phone.answer_hand_over(account, true);
    phone.sync_servers();
    let win = windows::Windows::refusing();
    let id = phone
        .save_host(HostInput {
            address: "127.0.0.1".into(),
            port: Some(win.port),
            protocol: "winrm".into(),
            ..host("win-01", Some(ws))
        })
        .unwrap();
    let connect = || {
        let (tx, rx) = std::sync::mpsc::channel();
        let told = std::sync::Arc::new(Told(std::sync::Mutex::new(tx)));
        let s = phone.clone().connect(id.clone(), 80, 24, told).unwrap();
        (s, rx)
    };
    let wait = std::time::Duration::from_secs(20);
    // The server doesn't know the certificate, so the phone asks about it
    // and connects itself.
    let (s, rx) = connect();
    s.answer_host_key(
        rx.recv_timeout(wait).unwrap().expect("the certificate"),
        true,
    );
    let why = rx.recv_timeout(wait).unwrap().unwrap_err();
    assert!(why.starts_with("Windows refused the sign-in."), "{why}");
    assert_eq!(win.refused(), 1);
    // Now the server signs in.
    let (_s, rx) = connect();
    let why = rx.recv_timeout(wait).unwrap().unwrap_err();
    assert!(why.starts_with("Windows refused the sign-in."), "{why}");
    assert_eq!(win.refused(), 2);
}

/// The account's workspaces the server holds a key of, and whether the
/// whole account is handed over.
async fn on_the_hub(base: &str) -> (usize, bool) {
    let addr = ServerAddress::parse(base).unwrap();
    let c = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
    let SignInOutcome::SignedIn(me) = sign_in(&c, EMAIL, PW, "Check").await.unwrap() else {
        panic!("not signed in");
    };
    let shared = SharedSession::new(me.session);
    let l = hub_move::list_workspaces(&c, &shared).await.unwrap();
    sign_out(&c, &shared).await.unwrap();
    (l.workspaces.len(), l.moved)
}

/// Snippets' "On the server": a snippet and a host of the workspace are
/// picked; the server names them by itself, and a deleted one is told.
#[test]
fn a_phone_schedules_a_snippet() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&[5u8; 32]);
    let server = Server::start_with(
        dir.path(),
        &random_secret(),
        &[
            ("OPNTERM_SESSIONS_KEY", key.as_str()),
            ("OPNTERM_RELAY_ALLOW", "127.0.0.1/32"),
            ("OPNTERM_TEST_LEVEL2_TICK_SECS", "1"),
        ],
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let addr = ServerAddress::parse(&server.base).unwrap();
        let c = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
        let tok = JoinToken::Setup(server.setup_token.clone().unwrap());
        create_account(&c, EMAIL, PW, "Mac", Some(tok))
            .await
            .unwrap();
    });
    let (_d, phone) = phone();
    let ws = link(&phone, &server.base, "Phone");
    phone.sync_servers();
    let account = phone.linked_servers()[0].id.clone();
    phone.answer_hand_over(account.clone(), true);
    phone.sync_servers();
    // Nothing to pick yet, and it says what is missing.
    let list = phone.scheduled_snippets().unwrap();
    assert!(
        list.snippets.is_empty() && list.hosts.is_empty(),
        "{list:?}"
    );
    assert!(list.needs.contains("Add a snippet"), "{}", list.needs);
    let mut h = host("web", Some(ws.clone()));
    (h.address, h.port) = ("127.0.0.1".into(), Some(9));
    let host_id = phone.save_host(h).unwrap();
    let snippet = |id: Option<String>, body: &str| {
        phone
            .save_snippet(SnippetInput {
                host_ids: None,
                folder: None,
                id,
                name: "Disk".into(),
                body: body.into(),
                workspace_id: Some(ws.clone()),
            })
            .unwrap()
    };
    snippet(None, "df -h");
    phone.sync_servers();
    let list = phone.scheduled_snippets().unwrap();
    assert_eq!(list.hosts.len(), 1, "{list:?}");
    let place = &list.hosts[0];
    assert_eq!((&place.host_id, place.name.as_str()), (&host_id, "web"));
    assert_eq!(place.snippets.len(), 1);
    let id = place.snippets[0].id.clone();
    let save = |schedule: Option<String>, every: &str| {
        phone.save_scheduled(
            account.clone(),
            schedule,
            host_id.clone(),
            id.clone(),
            every.into(),
            true,
        )
    };
    assert!(save(None, "sometimes").is_err());
    save(None, "daily 03:30").unwrap();
    let one = phone.scheduled_snippets().unwrap().snippets[0].clone();
    assert_eq!((one.name.as_str(), one.body.as_str()), ("Disk", "df -h"));
    assert_eq!(
        (one.host.as_str(), one.every.as_str()),
        ("web", "daily 03:30")
    );
    assert_eq!(one.snippet_id.as_deref(), Some(id.as_str()));
    // Deleted: the server turns it off and says why.
    phone.delete_snippet(id.clone()).unwrap();
    phone.sync_servers();
    let refused = phone.run_scheduled_now(account.clone(), one.id.clone());
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("Its snippet was deleted.")
    );
    let one = phone.scheduled_snippets().unwrap().snippets[0].clone();
    assert!(one.turned_off && !one.enabled, "{one:?}");
    assert_eq!(one.describe, "off \u{b7} Its snippet was deleted.");
}

#[test]
fn the_phone_asks_before_handing_over() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &random_secret());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let addr = ServerAddress::parse(&server.base).unwrap();
        let c = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
        let tok = JoinToken::Setup(server.setup_token.clone().unwrap());
        create_account(&c, EMAIL, PW, "Mac", Some(tok))
            .await
            .unwrap();
    });
    let check = || rt.block_on(on_the_hub(&server.base));
    let (_d, phone) = phone();
    let ws = link(&phone, &server.base, "Phone");
    phone.save_host(host("router", Some(ws))).unwrap();
    phone.sync_servers();
    // Asked, with the hosts synced meanwhile; nothing is handed over yet.
    let id = phone.linked_servers()[0].id.clone();
    let fp = phone.pending_hand_over(id.clone()).expect("a question");
    assert!(fp.starts_with("SHA256:"), "{fp}");
    assert_eq!(names(&phone), [(EMAIL.to_string(), "router".to_string())]);
    phone.sync_servers();
    assert_eq!(check(), (0, false));
    // "Not now": quiet until asked again, and the card says why.
    phone.answer_hand_over(id.clone(), false);
    phone.sync_servers();
    assert_eq!(phone.pending_hand_over(id.clone()), None);
    let s = phone.linked_servers().remove(0);
    assert_eq!(
        (s.hand_over_note.as_deref(), s.can_hand_over),
        (Some(opnterm_proto::hub::NOT_MOVED), true)
    );
    assert_eq!(check(), (0, false));
    phone.ask_hand_over_again(id.clone());
    phone.sync_servers();
    assert_eq!(phone.pending_hand_over(id.clone()), Some(fp));
    // Handed over.
    phone.answer_hand_over(id.clone(), true);
    phone.sync_servers();
    assert_eq!(phone.pending_hand_over(id.clone()), None);
    let s = phone.linked_servers().remove(0);
    assert_eq!((s.hand_over_note, s.can_hand_over), (None, false));
    assert_eq!((s.error, check()), (None, (1, true)));
    // Another unlock doesn't ask again, and the hosts still sync.
    phone.lock();
    phone.unlock(PW.into()).unwrap();
    phone.sync_servers();
    assert_eq!(phone.pending_hand_over(id), None);
    let (_d2, other) = self::phone();
    link(&other, &server.base, "Phone B");
    other.sync_servers();
    assert_eq!(names(&other), [(EMAIL.to_string(), "router".to_string())]);
}

/// The server is put back to before an update: the phone asks once, sends
/// nothing meanwhile, and after a yes has what the server has. What is only
/// on the phone stays, and a copy of its data is kept.
#[test]
fn the_phone_asks_before_it_follows_a_server_that_went_back() {
    let dir = tempfile::tempdir().unwrap();
    let older = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let server = Server::start(dir.path(), &secret);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let addr = ServerAddress::parse(&server.base).unwrap();
        let c = ServerClient::new(HttpTransport::new(&addr, false).unwrap());
        let tok = JoinToken::Setup(server.setup_token.clone().unwrap());
        create_account(&c, EMAIL, PW, "Mac", Some(tok))
            .await
            .unwrap();
    });
    let (phone_dir, phone) = phone();
    let ws = link(&phone, &server.base, "Phone");
    let id = phone.linked_servers()[0].id.clone();
    phone.save_host(host("router", Some(ws.clone()))).unwrap();
    phone.save_host(host("only here", None)).unwrap();
    phone.sync_servers();
    phone.answer_hand_over(id.clone(), true);
    phone.sync_servers();
    let before = names(&phone);
    assert_eq!(phone.pending_went_back(id.clone()), None);

    let server = server.restart(dir.path(), &secret, || {
        replace_data(dir.path(), older.path());
    });
    phone.save_host(host("made since", Some(ws))).unwrap();
    phone.sync_servers();
    let newer = names(&phone);
    assert_eq!((before.len(), newer.len()), (2, 3));

    let server = server.restart(dir.path(), &secret, || put_back(older.path(), dir.path()));
    phone.sync_servers();
    let text = phone.pending_went_back(id.clone()).expect("a question");
    assert!(
        text.contains("was put back to how it was before an update on "),
        "{text}"
    );
    assert_eq!(names(&phone), newer, "nothing changes before the answer");
    let (_d2, other) = self::phone();
    link(&other, &server.base, "Phone B");
    other.sync_servers();
    assert_eq!(names(&other).len(), 1, "and nothing was sent");

    // "Not now": quiet, and the card offers the choice again.
    phone.answer_went_back(id.clone(), false);
    phone.sync_servers();
    assert_eq!(phone.pending_went_back(id.clone()), None);
    assert!(phone.linked_servers()[0].can_follow);
    phone.ask_went_back_again(id.clone());
    assert!(phone.pending_went_back(id.clone()).is_some());

    phone.answer_went_back(id.clone(), true);
    assert!(phone.sync_servers(), "the host list is to be reloaded");
    assert_eq!(names(&phone), before);
    let s = phone.linked_servers().remove(0);
    assert_eq!((s.error, s.can_follow), (None, false));
    assert_eq!(phone.pending_went_back(id), None);
    let copies = std::fs::read_dir(phone_dir.path().join("before-rollback")).unwrap();
    assert_eq!(copies.count(), 1);

    // Both ways work again.
    phone
        .save_host(host(
            "after",
            Some(phone.linked_servers()[0].workspaces[0].id.clone()),
        ))
        .unwrap();
    phone.sync_servers();
    other.sync_servers();
    assert_eq!(names(&other).len(), 2);
}
