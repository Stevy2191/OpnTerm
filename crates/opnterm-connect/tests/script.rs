// SPDX-License-Identifier: GPL-3.0-or-later
//! Running library scripts on hosts (#19) against the sshd fixtures of
//! `tests/fixtures/compose.yml`: 2222 (plain), 2250 (a real sudo, password
//! "opnterm", and a pretend systemctl) and 2251 (a pretend docker);
//! opnterm / opnterm.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use opnterm_connect::script::{ScriptEnd, run_device_script, run_host_script};
use opnterm_connect::{CredentialPrompter, NeverPrompt, Target, open_client};
use opnterm_core::algorithms::AlgorithmPolicy;
use opnterm_core::ids::*;
use opnterm_core::inherit::{EffectiveSettings, ResolvedCredential, Source, Sourced};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::scripts::{Script, ScriptKind, new_script};
use opnterm_core::secret::Secret;
use opnterm_run::device::DeviceHost;
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;
use tokio::sync::watch;
use zeroize::Zeroizing;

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

fn host(port: u16) -> Host {
    Host {
        id: HostId::new(),
        workspace: WorkspaceId::new(),
        folder: None,
        name: "h".into(),
        protocol: Protocol::Ssh,
        address: "127.0.0.1".into(),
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

fn password(pw: &str) -> ResolvedCredential {
    ResolvedCredential::Saved(Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: WorkspaceId::new(),
        name: "c".into(),
        username: "opnterm".into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: Secret::from(pw),
        },
    })
}

fn target(port: u16, known_hosts: Vec<KnownHostEntry>) -> Target {
    Target::Remote {
        host: host(port),
        settings: settings(password("opnterm")),
        known_hosts,
        command: None,
        forwards: Vec::new(),
        jumps: Ok(Vec::new()),
        dialer: Default::default(),
    }
}

/// The fixture on `port`, with its host key known (learned first).
async fn known(port: u16) -> Target {
    let (client, key) = open_client(&target(port, Vec::new()), Arc::new(TrustAll))
        .await
        .unwrap();
    client.close().await;
    target(port, vec![key.expect("a new key")])
}

fn script(kind: ScriptKind, body: &str) -> Script {
    let mut s = new_script(WorkspaceId::new(), "s", kind);
    s.body = body.into();
    s
}

/// Runs `cmd` on the fixture on `port`: its output.
async fn on_host(t: &Target, cmd: &str) -> String {
    let (c, _) = open_client(t, Arc::new(NeverPrompt::new())).await.unwrap();
    let out = c.exec_output(cmd).await.unwrap();
    c.close().await;
    String::from_utf8_lossy(&out.stdout).into_owned()
}

struct Ran {
    end: ScriptEnd,
    log: String,
    chunks: usize,
}

async fn host_run(
    t: &Target,
    s: &Script,
    values: BTreeMap<String, String>,
    sudo: Option<&str>,
    id: &str,
    stop: watch::Receiver<bool>,
    seen: Option<Arc<Mutex<String>>>,
) -> Ran {
    let log = Arc::new(Mutex::new((String::new(), 0usize)));
    let l = log.clone();
    let sudo = sudo.map(|p| Zeroizing::new(p.to_string()));
    let end = run_host_script(
        t,
        Arc::new(NeverPrompt::new()),
        s,
        &values,
        sudo.as_ref(),
        id,
        move |text| {
            let mut g = l.lock().unwrap();
            g.0.push_str(&text);
            g.1 += 1;
            if let Some(seen) = &seen {
                seen.lock().unwrap().push_str(&text);
            }
        },
        stop,
    )
    .await;
    let (log, chunks) = log.lock().unwrap().clone();
    Ran { end, log, chunks }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs docker"]
async fn a_script_runs_on_three_hosts_at_once_and_one_failing_stops_nothing() {
    let hosts = [known(2222).await, known(2250).await, known(2251).await];
    // The services box has a systemctl: that host fails with exit 3.
    let s = script(
        ScriptKind::Shell,
        "# @param who\necho \"start $who\"\nsleep 1\necho {who}-done\n[ -x /usr/bin/systemctl ] && exit 3\nexit 0\n",
    );
    let mut v = BTreeMap::new();
    v.insert("who".to_string(), "steve".to_string());
    let (_tx, rx) = watch::channel(false);
    let started = Instant::now();
    let runs = futures::future::join_all(hosts.iter().enumerate().map(|(i, t)| {
        let (s, v, rx) = (&s, v.clone(), rx.clone());
        async move { host_run(t, s, v, None, &format!("par{i}"), rx, None).await }
    }))
    .await;
    // In parallel: about one second, not three.
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    for (i, r) in runs.iter().enumerate() {
        assert!(r.log.contains("start steve\n"), "{}", r.log);
        assert!(r.log.contains("steve-done\n"), "{}", r.log);
        assert!(!r.log.contains("opnterm-pid"), "{}", r.log);
        // Live: the output came in more than one piece (before and after
        // the sleep).
        assert!(r.chunks >= 2, "{}", r.chunks);
        let want = if i == 1 { Some(3) } else { Some(0) };
        assert_eq!(r.end, ScriptEnd::Exited(want), "host {i}: {}", r.log);
    }
    // The temporary files are gone.
    for t in &hosts {
        assert_eq!(
            on_host(t, "ls -a ~ | grep -c opnterm-run-par || true")
                .await
                .trim(),
            "0"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs docker"]
async fn sudo_runs_the_script_as_root_and_a_wrong_password_says_so() {
    let t = known(2250).await;
    // (The fixtures have no bash.)
    let s = script(ScriptKind::Shell, "#!/bin/sh\nid -u\n");
    let (_tx, rx) = watch::channel(false);
    let r = host_run(
        &t,
        &s,
        BTreeMap::new(),
        Some("opnterm"),
        "sudo1",
        rx.clone(),
        None,
    )
    .await;
    assert_eq!(r.end, ScriptEnd::Exited(Some(0)), "{}", r.log);
    assert_eq!(r.log.trim(), "0");
    assert!(!r.log.contains("opnterm\n"));

    let r = host_run(
        &t,
        &s,
        BTreeMap::new(),
        Some("wrong"),
        "sudo2",
        rx.clone(),
        None,
    )
    .await;
    assert_eq!(
        r.end,
        ScriptEnd::Failed("sudo refused the password.".into()),
        "{}",
        r.log
    );

    // Without sudo: the user.
    let r = host_run(&t, &s, BTreeMap::new(), None, "sudo3", rx, None).await;
    assert_eq!(r.end, ScriptEnd::Exited(Some(0)));
    assert_ne!(r.log.trim(), "0");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs docker"]
async fn cancel_stops_every_host_and_cleans_up() {
    let plain = known(2222).await;
    let sudo_box = known(2250).await;
    let s = script(
        ScriptKind::Shell,
        "echo started\nsleep 300 &\nwait\necho never\n",
    );
    let (tx, rx) = watch::channel(false);
    let seen = Arc::new(Mutex::new(String::new()));
    let a = host_run(
        &plain,
        &s,
        BTreeMap::new(),
        None,
        "cancel1",
        rx.clone(),
        Some(seen.clone()),
    );
    let b = host_run(
        &sudo_box,
        &s,
        BTreeMap::new(),
        Some("opnterm"),
        "cancel2",
        rx,
        Some(seen.clone()),
    );
    let press = async {
        let t0 = Instant::now();
        while seen.lock().unwrap().matches("started").count() < 2 {
            assert!(t0.elapsed() < Duration::from_secs(20), "never started");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tx.send(true).unwrap();
    };
    let t0 = Instant::now();
    let (a, b, ()) = tokio::join!(a, b, press);
    assert!(t0.elapsed() < Duration::from_secs(30));
    assert_eq!(a.end, ScriptEnd::Cancelled);
    assert_eq!(b.end, ScriptEnd::Cancelled);
    assert!(!a.log.contains("never"));
    // Nothing left running, files removed (the root one too).
    tokio::time::sleep(Duration::from_millis(500)).await;
    for t in [&plain, &sudo_box] {
        let left = on_host(t, "ps -o pid,pgid,args | grep '[s]leep 300' || true").await;
        assert_eq!(left.trim(), "", "{}\n{}", a.log, b.log);
        assert_eq!(
            on_host(t, "ls -a ~ | grep -c opnterm-run-cancel || true")
                .await
                .trim(),
            "0"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs docker"]
async fn a_device_script_writes_one_file_per_host() {
    let t = known(2222).await;
    let s = script(
        ScriptKind::Rhai,
        "// @description Back up\nlet out = send(\"echo config-of-\" + host.name);\nwrite_file(host.name + \".cfg\", out);\nprint(\"saved\");\n",
    );
    let runs = futures::future::join_all((1..=5).map(|n| {
        let t = t.clone();
        let s = s.clone();
        async move {
            let (_tx, rx) = watch::channel(false);
            let log = Arc::new(Mutex::new(String::new()));
            let l = log.clone();
            let host = DeviceHost {
                name: format!("sw{n}"),
                address: "127.0.0.1".into(),
                user: "opnterm".into(),
                ..DeviceHost::default()
            };
            let end = run_device_script(
                &t,
                Arc::new(NeverPrompt::new()),
                &s,
                &BTreeMap::new(),
                &host,
                opnterm_highlight::builtin_profiles().to_vec(),
                move |x| l.lock().unwrap().push_str(&x),
                rx,
            )
            .await;
            let log = log.lock().unwrap().clone();
            (n, end, log)
        }
    }))
    .await;
    for (n, end, log) in runs {
        match end {
            ScriptEnd::Wrote(files) => {
                assert_eq!(files.len(), 1, "{log}");
                assert_eq!(files[0].name, format!("sw{n}.cfg"));
                assert_eq!(files[0].text, format!("config-of-sw{n}\n"), "{log}");
            }
            other => panic!("sw{n}: {other:?}\n{log}"),
        }
        assert!(log.contains("saved\n"));
    }
}
