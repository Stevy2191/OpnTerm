// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_connect::{
    ConnectError, CredentialPrompter, Opened, Target, open, open_sftp, test_connection,
};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionEvent, SessionInput, TermSize};
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;

const SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    px_width: 0,
    px_height: 0,
};

struct FakePrompter {
    creds: Option<(String, Secret)>,
    confirm_delay: Duration,
    confirmed: AtomicUsize,
    asked: AtomicUsize,
    worked: AtomicUsize,
}

impl FakePrompter {
    fn new(creds: Option<(&str, &str)>) -> Arc<Self> {
        Arc::new(Self {
            creds: creds.map(|(u, p)| (u.to_string(), Secret::from(p))),
            confirm_delay: Duration::ZERO,
            confirmed: AtomicUsize::new(0),
            asked: AtomicUsize::new(0),
            worked: AtomicUsize::new(0),
        })
    }

    fn slow(creds: (&str, &str), delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            creds: Some((creds.0.to_string(), Secret::from(creds.1))),
            confirm_delay: delay,
            confirmed: AtomicUsize::new(0),
            asked: AtomicUsize::new(0),
            worked: AtomicUsize::new(0),
        })
    }
}

impl Prompter for FakePrompter {
    fn keyboard_interactive(
        &self,
        _: String,
        _: String,
        _: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        Box::pin(async { None })
    }
    fn confirm_host_key(&self, _: HostKeyStatus) -> BoxFuture<'static, bool> {
        self.confirmed.fetch_add(1, Ordering::SeqCst);
        let d = self.confirm_delay;
        Box::pin(async move {
            tokio::time::sleep(d).await;
            true
        })
    }
}

impl CredentialPrompter for FakePrompter {
    fn ask_credentials(
        &self,
        _host: &Host,
        _hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let c = self.creds.clone();
        Box::pin(async move { c })
    }

    fn login_worked(&self, _: HostId) {
        self.worked.fetch_add(1, Ordering::SeqCst);
    }
}

fn cred(kind: CredentialKind) -> Credential {
    Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: WorkspaceId::new(),
        name: "c".into(),
        username: "opnterm".into(),
        domain: None,
        kind,
    }
}

fn host(protocol: Protocol, address: &str, port: u16) -> Host {
    Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder: None,
        name: "h".into(),
        protocol,
        address: address.into(),
        port: Some(port),
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn settings(c: ResolvedCredential) -> EffectiveSettings {
    fn v<T>(value: T) -> Sourced<T> {
        Sourced {
            value,
            source: Source::App,
        }
    }
    EffectiveSettings {
        credential: v(c),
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
    }
}

fn remote(h: Host, c: ResolvedCredential) -> Target {
    Target::Remote {
        host: h,
        settings: settings(c),
        known_hosts: Vec::new(),
        command: None,
        forwards: Vec::new(),
        jumps: Ok(Vec::new()),
        dialer: Default::default(),
    }
}

#[tokio::test]
async fn rdp_not_available_yet() {
    let t = remote(
        host(Protocol::Rdp, "127.0.0.1", 3389),
        ResolvedCredential::AskEveryTime,
    );
    let p = FakePrompter::new(None);
    let e = open(&t, SIZE, p.clone()).await.err().unwrap();
    assert_eq!(e, ConnectError::NotAvailableYet(Protocol::Rdp));
    assert_eq!(p.asked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn missing_saved_credential_error() {
    let t = remote(
        host(Protocol::Ssh, "127.0.0.1", 1),
        ResolvedCredential::MissingSaved(CredentialId::new()),
    );
    let e = open(&t, SIZE, FakePrompter::new(None)).await.err().unwrap();
    assert_eq!(e, ConnectError::MissingSavedCredential);
}

#[tokio::test]
async fn ask_every_time_cancel_never_connects() {
    let t = remote(
        host(Protocol::Ssh, "127.0.0.1", 1),
        ResolvedCredential::AskEveryTime,
    );
    let p = FakePrompter::new(None);
    let e = open(&t, SIZE, p.clone()).await.err().unwrap();
    assert_eq!(e, ConnectError::Cancelled);
    assert_eq!(p.asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn stripped_saved_password_prompts_and_cancel_never_connects() {
    // A credential imported from a plain export has an empty password.
    let t = remote(
        host(Protocol::Ssh, "127.0.0.1", 1),
        ResolvedCredential::Saved(cred(CredentialKind::VaultPassword {
            password: Secret::from(""),
        })),
    );
    let p = FakePrompter::new(None);
    // Port 1 is closed: reaching it would give an Io/Ssh error, not Cancelled.
    let e = open(&t, SIZE, p.clone()).await.err().unwrap();
    assert_eq!(e, ConnectError::Cancelled);
    assert_eq!(p.asked.load(Ordering::SeqCst), 1);
    let e = test_connection(&t, p.clone()).await.err().unwrap();
    assert_eq!(e, ConnectError::Cancelled);
    assert_eq!(p.asked.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn closed_port_is_io_error() {
    let t = remote(
        host(Protocol::Ssh, "127.0.0.1", 1),
        ResolvedCredential::Saved(cred(CredentialKind::VaultPassword {
            password: Secret::from("x"),
        })),
    );
    let e = open(&t, SIZE, FakePrompter::new(None)).await.err().unwrap();
    assert!(
        matches!(e, ConnectError::Ssh(_) | ConnectError::Io(_)),
        "{e:?}"
    );
}

#[tokio::test]
async fn local_opens_shell() {
    let mut o = open(&Target::Local, SIZE, FakePrompter::new(None))
        .await
        .unwrap();
    assert!(o.new_known_host.is_none());
    o.session
        .input
        .send(SessionInput::Data("echo o''k\n".into()))
        .await
        .unwrap();
    let mut out = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !out.contains("ok") {
        match tokio::time::timeout_at(deadline, o.session.events.recv()).await {
            Ok(Some(SessionEvent::Data(d))) => out.push_str(&String::from_utf8_lossy(&d)),
            other => panic!("unexpected {other:?}; got {out:?}"),
        }
    }
    let _ = o.session.input.send(SessionInput::Close).await;
}

fn pw_target(port: u16, pw: &str) -> Target {
    remote(
        host(Protocol::Ssh, "127.0.0.1", port),
        ResolvedCredential::Saved(cred(CredentialKind::VaultPassword {
            password: Secret::from(pw),
        })),
    )
}

#[tokio::test]
#[ignore = "needs docker"]
async fn saved_password_ssh_opens() {
    let mut o = open(&pw_target(2222, "opnterm"), SIZE, FakePrompter::new(None))
        .await
        .unwrap();
    assert!(o.new_known_host.is_some());
    o.session
        .input
        .send(SessionInput::Data("echo o''k\n".into()))
        .await
        .unwrap();
    let mut out = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !out.contains("ok") {
        match tokio::time::timeout_at(deadline, o.session.events.recv()).await {
            Ok(Some(SessionEvent::Data(d))) => out.push_str(&String::from_utf8_lossy(&d)),
            other => panic!("unexpected {other:?}; got {out:?}"),
        }
    }
    let _ = o.session.input.send(SessionInput::Close).await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn ask_every_time_ssh_opens_and_test_connection() {
    let t = remote(
        host(Protocol::Ssh, "127.0.0.1", 2222),
        ResolvedCredential::AskEveryTime,
    );
    let p = FakePrompter::new(Some(("opnterm", "opnterm")));
    test_connection(&t, p.clone()).await.unwrap();
    assert_eq!(p.asked.load(Ordering::SeqCst), 1);
    assert_eq!(p.worked.load(Ordering::SeqCst), 1);

    let bad = FakePrompter::new(Some(("opnterm", "nope")));
    let e = test_connection(&t, bad.clone()).await.err().unwrap();
    assert_eq!(
        bad.worked.load(Ordering::SeqCst),
        0,
        "a refused login is never saved"
    );
    assert_eq!(
        e,
        ConnectError::Ssh(opnterm_ssh::client::SshError::AuthFailed)
    );
}

#[tokio::test]
#[ignore = "needs docker"]
async fn telnet_opens() {
    let t = remote(
        host(Protocol::Telnet, "127.0.0.1", 2323),
        ResolvedCredential::AskEveryTime,
    );
    let p = FakePrompter::new(None);
    let o = open(&t, SIZE, p.clone()).await.unwrap();
    assert_eq!(p.asked.load(Ordering::SeqCst), 0);
    let _ = o.session.input.send(SessionInput::Close).await;
    test_connection(&t, p).await.unwrap();
}

#[tokio::test]
#[ignore = "needs docker"]
async fn changed_host_key_is_mismatch() {
    let pw = || {
        ResolvedCredential::Saved(cred(CredentialKind::VaultPassword {
            password: Secret::from("opnterm"),
        }))
    };
    // First connect to learn the real entry.
    let o = open(&pw_target(2222, "opnterm"), SIZE, FakePrompter::new(None))
        .await
        .unwrap();
    let mut entry = o.new_known_host.clone().unwrap();
    let _ = o.session.input.send(SessionInput::Close).await;
    entry.fingerprint_sha256 = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into();

    let t = Target::Remote {
        host: host(Protocol::Ssh, "127.0.0.1", 2222),
        settings: settings(pw()),
        known_hosts: vec![entry],
        command: None,
        forwards: Vec::new(),
        jumps: Ok(Vec::new()),
        dialer: Default::default(),
    };
    let p = FakePrompter::new(None);
    let e = open(&t, SIZE, p.clone()).await.err().unwrap();
    assert!(
        matches!(
            e,
            ConnectError::Ssh(opnterm_ssh::client::SshError::HostKeyMismatch { .. })
        ),
        "{e:?}"
    );
    assert_eq!(p.confirmed.load(Ordering::SeqCst), 0);
    let e = test_connection(&t, p.clone()).await.err().unwrap();
    assert!(matches!(e, ConnectError::Ssh(_)));
    assert_eq!(p.confirmed.load(Ordering::SeqCst), 0);
}

/// A server that accepts the TCP connection and never speaks.
#[tokio::test(start_paused = true)]
async fn silent_server_times_out() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _held = listener.accept().await;
        std::future::pending::<()>().await;
    });
    let t = pw_target(port, "x");
    let e = open(&t, SIZE, FakePrompter::new(None)).await.err().unwrap();
    assert_eq!(e, ConnectError::Io("timed out".into()));
}

#[tokio::test]
#[ignore = "needs docker"]
async fn slow_host_key_prompt_does_not_time_out() {
    let p = FakePrompter::slow(("opnterm", "opnterm"), Duration::from_secs(17));
    let o = open(&pw_target(2222, "opnterm"), SIZE, p.clone())
        .await
        .unwrap();
    assert_eq!(p.confirmed.load(Ordering::SeqCst), 1);
    let _ = o.session.input.send(SessionInput::Close).await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn sftp_lists_transfers_renames_and_deletes() {
    use opnterm_core::files::FileKind;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    let (sftp, _) = open_sftp(&pw_target(2222, "opnterm"), FakePrompter::new(None))
        .await
        .unwrap();
    let home = sftp.home().await.unwrap();
    assert!(home.starts_with('/'), "{home}");
    let dir = format!("{home}/opnterm-sftp-test-{}", std::process::id());
    sftp.mkdir(&dir).await.unwrap();
    sftp.mkdir(&format!("{dir}/sub")).await.unwrap();

    // Upload 1 MiB with progress.
    let tmp = std::env::temp_dir().join(format!("opnterm-sftp-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let data: Vec<u8> = (0..(1 << 20)).map(|i| (i % 251) as u8).collect();
    let local = tmp.join("up.bin");
    std::fs::write(&local, &data).unwrap();
    let seen = AtomicU64::new(0);
    let progress = |n: u64| seen.store(n, Ordering::Relaxed);
    let no = AtomicBool::new(false);
    let sent = sftp
        .upload(&local, &format!("{dir}/sub/up.bin"), &progress, &no)
        .await
        .unwrap();
    assert_eq!(sent, data.len() as u64);
    assert_eq!(seen.load(Ordering::Relaxed), data.len() as u64);

    // Listing and stat.
    let list = sftp.list(&dir).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0].name.as_str(), list[0].kind),
        ("sub", FileKind::Folder)
    );
    let f = sftp.stat(&format!("{dir}/sub/up.bin")).await.unwrap();
    assert_eq!((f.kind, f.size), (FileKind::File, Some(data.len() as u64)));

    // Download it back, byte for byte.
    let back = tmp.join("down.bin");
    let got = sftp
        .download(&format!("{dir}/sub/up.bin"), &back, &|_| {}, &no)
        .await
        .unwrap();
    assert_eq!(got, data.len() as u64);
    assert_eq!(std::fs::read(&back).unwrap(), data);

    // Walk lists folders and files relative to the root.
    let mut walked = sftp.walk(&dir).await.unwrap();
    walked.sort();
    assert_eq!(
        walked,
        vec![
            ("sub".to_string(), None),
            ("sub/up.bin".to_string(), Some(1 << 20))
        ]
    );

    // Rename, then a cancelled download leaves no partial file.
    sftp.rename(
        &format!("{dir}/sub/up.bin"),
        &format!("{dir}/sub/moved.bin"),
    )
    .await
    .unwrap();
    let stop = AtomicBool::new(true);
    let partial = tmp.join("cancelled.bin");
    let e = sftp
        .download(&format!("{dir}/sub/moved.bin"), &partial, &|_| {}, &stop)
        .await
        .unwrap_err();
    assert_eq!(e.0, "Cancelled");
    assert!(!partial.exists());

    // A missing path reads as a sentence.
    let e = sftp.list(&format!("{dir}/nope")).await.unwrap_err();
    assert!(e.0.ends_with("it does not exist"), "{}", e.0);

    // An empty file, once.
    let empty = format!("{dir}/sub/empty.txt");
    sftp.create_file(&empty).await.unwrap();
    assert_eq!(sftp.stat(&empty).await.unwrap().size, Some(0));
    assert!(sftp.create_file(&empty).await.is_err());

    // Deleting a link to a folder deletes the link, not what is in the
    // folder (listings show such a link as a folder).
    let link = format!("{dir}/link");
    sftp.exec_output(&format!("ln -s '{dir}/sub' '{link}'"))
        .await
        .unwrap();
    let shown = sftp.list(&dir).await.unwrap();
    let shown = shown.iter().find(|e| e.name == "link").unwrap();
    assert_eq!(shown.kind, FileKind::Folder);
    sftp.remove(&link, true).await.unwrap();
    assert!(sftp.stat(&link).await.is_err());
    assert!(sftp.stat(&empty).await.is_ok(), "the linked folder kept");

    // Delete the whole tree.
    sftp.remove(&dir, true).await.unwrap();
    assert!(sftp.stat(&dir).await.is_err());
    sftp.close().await;
    std::fs::remove_dir_all(&tmp).unwrap();
}

/// Sends `cmd` and reads output until `want` shows up.
async fn run_until(o: &mut Opened, cmd: &str, want: &str) -> String {
    o.session
        .input
        .send(SessionInput::Data(cmd.to_string().into()))
        .await
        .unwrap();
    let mut out = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !out.contains(want) {
        match tokio::time::timeout_at(deadline, o.session.events.recv()).await {
            Ok(Some(SessionEvent::Data(d))) => out.push_str(&String::from_utf8_lossy(&d)),
            other => panic!("unexpected {other:?}; got {out:?}"),
        }
    }
    out
}

#[tokio::test]
#[ignore = "needs docker"]
async fn tmux_session_starts_and_survives_disconnect() {
    let mut t = pw_target(2222, "opnterm");
    if let Target::Remote { command, .. } = &mut t {
        *command = Some(opnterm_state::tmux_command("opnterm-ci"));
    }
    let mut o = open(&t, SIZE, FakePrompter::new(None)).await.unwrap();
    // Inside tmux, $TMUX is set. Split the marker so the echoed command
    // line does not match.
    run_until(&mut o, "echo IN''=${TMUX:+yes}\r", "IN=yes").await;
    let _ = o.session.input.send(SessionInput::Close).await;
    drop(o);

    // The session is still there after the connection went away.
    let mut plain = open(&pw_target(2222, "opnterm"), SIZE, FakePrompter::new(None))
        .await
        .unwrap();
    run_until(
        &mut plain,
        "tmux has-session -t opnterm-ci && echo ALI''VE\n",
        "ALIVE",
    )
    .await;
    // OpnTerm turns tmux's mouse mode on for its sessions.
    run_until(
        &mut plain,
        "tmux show-options -t opnterm-ci mouse | sed s/mouse/MO''USE=/\n",
        "MOUSE= on",
    )
    .await;
    // Rename it; reconnecting the tab still finds it by its tag.
    run_until(
        &mut plain,
        "tmux rename-session -t opnterm-ci renamed-ci && echo REN''AMED\n",
        "RENAMED",
    )
    .await;
    let mut again = open(&t, SIZE, FakePrompter::new(None)).await.unwrap();
    run_until(&mut again, "tmux display -p 'S=#S'\r", "S=renamed-ci").await;
    let _ = again.session.input.send(SessionInput::Close).await;
    drop(again);
    run_until(
        &mut plain,
        "tmux kill-session -t renamed-ci; echo GO''NE\n",
        "GONE",
    )
    .await;
    let _ = plain.session.input.send(SessionInput::Close).await;
}

#[tokio::test]
#[ignore = "needs docker"]
async fn pasted_images_land_in_their_folder_and_old_ones_go() {
    let (sftp, _) = open_sftp(&pw_target(2222, "opnterm"), FakePrompter::new(None))
        .await
        .unwrap();
    let folder = format!("~/opnterm-paste-test-{}/shots", std::process::id());
    let home = sftp.home().await.unwrap();
    let dir = format!("{home}/opnterm-paste-test-{}/shots", std::process::id());
    let png = [0x89u8, b'P', b'N', b'G', 1, 2, 3];
    let jpg = vec![7u8; 300_000];

    // Pasted now; the next paste is "8 days later" (the host's clock
    // says when a file was written, so the later paste moves instead).
    let real_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let now = real_now + opnterm_core::paste::KEEP_SECS + 24 * 3600;
    let stamp = opnterm_core::paste::stamp(now);
    let first = sftp
        .paste_images(&folder, &[("png", &png[..])], real_now)
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert!(first[0].starts_with(&format!("{dir}/")), "{first:?}");

    // Made the folders; two at once get two names; a file of ours from
    // over a week ago is deleted, someone else's file is left.
    sftp.create_file(&format!("{dir}/keep-me.png"))
        .await
        .unwrap();
    let paths = sftp
        .paste_images(&folder, &[("png", &png[..]), ("jpg", &jpg[..])], now)
        .await
        .unwrap();
    assert_eq!(
        paths,
        [format!("{dir}/{stamp}.png"), format!("{dir}/{stamp}.jpg")]
    );
    let mut names: Vec<String> = sftp
        .list(&dir)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            format!("{stamp}.jpg"),
            format!("{stamp}.png"),
            "keep-me.png".into()
        ]
    );
    assert_eq!(
        sftp.stat(&paths[1]).await.unwrap().size,
        Some(jpg.len() as u64)
    );

    // The same second again: a new name, nothing overwritten.
    let again = sftp
        .paste_images(&folder, &[("png", &png[..])], now)
        .await
        .unwrap();
    assert_eq!(again, [format!("{dir}/{stamp}-2.png")]);

    // Too big: refused before anything is written.
    let huge = vec![0u8; opnterm_core::paste::MAX_BYTES + 1];
    assert!(
        sftp.paste_images(&folder, &[("png", &huge[..])], now)
            .await
            .is_err()
    );

    sftp.remove(
        &format!("{home}/opnterm-paste-test-{}", std::process::id()),
        true,
    )
    .await
    .unwrap();
}
