// SPDX-License-Identifier: GPL-3.0-or-later
//! Running a library script on one host (#19), for the desktop and the
//! phone: a host script over SSH (copied with SFTP, run with its
//! interpreter, removed afterwards), or a Rhai device script against a
//! terminal session. The plans and the device run are `opnterm_run`; this
//! is the I/O. Sign-in asks nothing ([`crate::NeverPrompt`]): saved
//! credentials only, and an unknown host key is refused.
//!
//! Each run stops when `stop` turns true (Cancel): a host script's
//! process group is killed and its file removed.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use opnterm_core::scripts::Script;
use opnterm_core::session::{SessionEvent, SessionInput, TermSize};
use opnterm_run::device::{DeviceHost, DeviceRun, DeviceStep};
use opnterm_run::host::{
    HostOs, HostOutput, SudoPassword, cancel_command, plan, sudo_refused, winrm_plan,
};
use opnterm_ssh::client::{SshClient, StreamEnd};
use opnterm_ssh::sftp::Remote;
use tokio::sync::watch;

use crate::{CredentialPrompter, Target, open, open_client};

pub use opnterm_run::ScriptEnd;

/// How long stopping a cancelled script on the host may take.
const CANCEL_LIMIT: Duration = Duration::from_secs(20);
/// How often a device run is ticked.
const TICK: Duration = Duration::from_millis(100);

/// Resolves once `stop` is true (or its sender is gone).
async fn stopped(mut stop: watch::Receiver<bool>) {
    while !*stop.borrow_and_update() {
        if stop.changed().await.is_err() {
            return;
        }
    }
}

/// Runs a host script on `target` (an SSH host, or a PowerShell host).
#[allow(clippy::too_many_arguments)]
pub async fn run_host_script(
    target: &Target,
    prompter: Arc<dyn CredentialPrompter>,
    script: &Script,
    values: &BTreeMap<String, String>,
    sudo: Option<&SudoPassword>,
    run_id: &str,
    mut log: impl FnMut(String) + Send,
    stop: watch::Receiver<bool>,
) -> ScriptEnd {
    if target.is_winrm() {
        return run_on_winrm(target, prompter, script, values, sudo.is_some(), log, stop).await;
    }
    let signed_in = tokio::select! {
        r = open_client(target, prompter) => r,
        () = stopped(stop.clone()) => return ScriptEnd::Cancelled,
    };
    let client = match signed_in {
        Ok((c, _)) => c,
        Err(e) => return ScriptEnd::Failed(e.to_string()),
    };
    let end = run_on_client(&client, script, values, sudo, run_id, &mut log, stop).await;
    client.close().await;
    end
}

/// [`run_host_script`] on a PowerShell host: in a session of its own, with
/// nothing copied to the host.
async fn run_on_winrm(
    target: &Target,
    prompter: Arc<dyn CredentialPrompter>,
    script: &Script,
    values: &BTreeMap<String, String>,
    sudo: bool,
    mut log: impl FnMut(String) + Send,
    stop: watch::Receiver<bool>,
) -> ScriptEnd {
    let (body, values) = match winrm_plan(script, values, sudo) {
        Ok(p) => p,
        Err(e) => return ScriptEnd::Failed(e.to_string()),
    };
    let ready = tokio::select! {
        r = crate::winrm::ready(target, &prompter) => r,
        () = stopped(stop.clone()) => return ScriptEnd::Cancelled,
    };
    let ready = match ready {
        Ok(r) => r,
        Err(e) => return ScriptEnd::Failed(crate::winrm_error_text(&e)),
    };
    let dial = ready.dial.clone();
    let mut lines = |line: String| log(line + "\n");
    match opnterm_winrm::run_script(ready.options, dial, &body, &values, &mut lines, stop).await {
        Ok(Some(status)) => ScriptEnd::Exited(Some(status)),
        Ok(None) => ScriptEnd::Cancelled,
        Err(e) => ScriptEnd::Failed(crate::winrm_error_text(&ready.dial.explain(e))),
    }
}

/// [`run_host_script`] on a signed-in connection.
pub async fn run_on_client(
    client: &SshClient,
    script: &Script,
    values: &BTreeMap<String, String>,
    sudo: Option<&SudoPassword>,
    run_id: &str,
    log: &mut (impl FnMut(String) + Send),
    stop: watch::Receiver<bool>,
) -> ScriptEnd {
    let remote = match Remote::on(client).await {
        Ok(r) => r,
        Err(e) => return ScriptEnd::Failed(format!("SFTP is needed to copy the script: {e}")),
    };
    let end = run_with_sftp(client, &remote, script, values, sudo, run_id, log, stop).await;
    remote.close().await;
    end
}

#[allow(clippy::too_many_arguments)]
async fn run_with_sftp(
    client: &SshClient,
    remote: &Remote,
    script: &Script,
    values: &BTreeMap<String, String>,
    sudo: Option<&SudoPassword>,
    run_id: &str,
    log: &mut (impl FnMut(String) + Send),
    stop: watch::Receiver<bool>,
) -> ScriptEnd {
    let os = match remote.home().await {
        Ok(h) => HostOs::from_home(&h),
        Err(e) => return ScriptEnd::Failed(e.to_string()),
    };
    let p = match plan(script, values, os, sudo, run_id) {
        Ok(p) => p,
        Err(e) => return ScriptEnd::Failed(e.to_string()),
    };
    if *stop.borrow() {
        return ScriptEnd::Cancelled;
    }
    if let Err(e) = remote.put(&p.file, &p.bytes).await {
        return ScriptEnd::Failed(e.to_string());
    }
    let mut out = HostOutput::new(os);
    let mut seen = String::new();
    let stdin = p.stdin.as_ref().map_or(&b""[..], |s| s.as_bytes());
    let ran = client
        .exec_streamed(
            &p.command,
            stdin,
            |b| {
                let t = out.feed(b);
                if !t.is_empty() {
                    if seen.len() < 4096 {
                        seen.push_str(&t);
                    }
                    log(t);
                }
            },
            stopped(stop),
        )
        .await;
    let rest = out.finish();
    if !rest.is_empty() {
        seen.push_str(&rest);
        log(rest);
    }
    let end = match ran {
        Ok(StreamEnd::Exited(status)) => {
            if status != Some(0) && sudo.is_some() && sudo_refused(&seen) {
                ScriptEnd::Failed("sudo refused the password.".into())
            } else {
                ScriptEnd::Exited(status)
            }
        }
        Ok(StreamEnd::Stopped) => {
            if os == HostOs::Posix {
                let cmd = cancel_command(&p.file, out.group, sudo.is_some());
                let stdin = p.stdin.as_ref().map_or(&b""[..], |s| s.as_bytes());
                let _ = tokio::time::timeout(
                    CANCEL_LIMIT,
                    client.exec_streamed(&cmd, stdin, |_| {}, std::future::pending()),
                )
                .await;
            }
            ScriptEnd::Cancelled
        }
        Err(e) => ScriptEnd::Failed(e.to_string()),
    };
    remote.discard(&p.file).await;
    end
}

/// Runs a Rhai device script against a terminal session to `target` (SSH
/// or Telnet).
#[allow(clippy::too_many_arguments)]
pub async fn run_device_script(
    target: &Target,
    prompter: Arc<dyn CredentialPrompter>,
    script: &Script,
    values: &BTreeMap<String, String>,
    host: &DeviceHost,
    profiles: Vec<opnterm_highlight::Profile>,
    mut log: impl FnMut(String) + Send,
    stop: watch::Receiver<bool>,
) -> ScriptEnd {
    let start = Instant::now();
    let now = move || start.elapsed().as_millis() as u64;
    let mut run = match DeviceRun::new(script, values, host, profiles, now()) {
        Ok(r) => r,
        Err(e) => return ScriptEnd::Failed(e),
    };
    let size = TermSize {
        cols: 200,
        rows: 50,
        px_width: 0,
        px_height: 0,
    };
    let opened = tokio::select! {
        r = open(target, size, prompter) => r,
        () = stopped(stop.clone()) => return ScriptEnd::Cancelled,
    };
    let mut session = match opened {
        Ok(o) => o.session,
        Err(e) => return ScriptEnd::Failed(e.to_string()),
    };
    let input = session.input.clone();
    let mut tick = tokio::time::interval(TICK);
    let stop_fut = stopped(stop);
    tokio::pin!(stop_fut);
    let end = loop {
        let steps = tokio::select! {
            ev = session.events.recv() => match ev {
                Some(SessionEvent::Data(b)) => run.feed(&b, now()),
                Some(SessionEvent::Closed { .. }) | None => {
                    break ScriptEnd::Failed("The session closed before the script ended.".into());
                }
            },
            _ = tick.tick() => run.tick(now()),
            () = &mut stop_fut => break ScriptEnd::Cancelled,
        };
        let mut over = None;
        for s in steps {
            match s {
                DeviceStep::Send(b) => {
                    let _ = input.send(SessionInput::Data(b.into())).await;
                }
                DeviceStep::Log(l) => log(l),
                DeviceStep::Done(files) => over = Some(ScriptEnd::Wrote(files)),
                DeviceStep::Failed(why) => over = Some(ScriptEnd::Failed(why)),
            }
        }
        if let Some(end) = over {
            break end;
        }
    };
    run.stop();
    let _ = input.send(SessionInput::Close).await;
    end
}
