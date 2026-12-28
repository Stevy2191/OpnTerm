// SPDX-License-Identifier: GPL-3.0-or-later
//! Running a library script on one host from the browser (#19), as the
//! apps do (`opnterm_connect::script`): a host script is copied with SFTP,
//! run with its interpreter (its output streamed) and removed; a Rhai
//! device script types into a terminal session. The plans and the device
//! run are `opnterm_run`; this is the I/O, through the relay.
//!
//! Each run stops when its [`Stop`] is set (Cancel): a host script's
//! process group is killed and its file removed.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use futures::future::{Either, select};
use opnterm_core::model::Protocol;
use opnterm_core::scripts::Script;
use opnterm_core::session::TermSize;
use opnterm_proto::server_sessions::ScriptRequest;
use opnterm_run::ScriptEnd;
use opnterm_run::device::{DeviceHost, DeviceRun, DeviceStep};
use opnterm_run::host::{
    HostOs, HostOutput, SudoPassword, cancel_command, plan, sudo_refused, winrm_plan,
};
use opnterm_ssh::sftp::Remote;
use russh::ChannelMsg;

use crate::browser::{sleep_ms, unix_ms};
use crate::connect::ConnectPlan;
use crate::session::{self, Ask, Conn, Event, Net, ssh_error};

/// How often a stop and a device run are checked.
const TICK_MS: u32 = 100;
/// How long stopping a cancelled script on the host may take.
const CANCEL_LIMIT_MS: u32 = 20_000;

/// Cancel for one run: set it, and every host of the run stops.
#[derive(Clone, Default)]
pub struct Stop(Rc<Cell<bool>>);

impl Stop {
    pub fn stop(&self) {
        self.0.set(true);
    }

    pub fn is_set(&self) -> bool {
        self.0.get()
    }

    /// Resolves once set.
    async fn wait(&self) {
        while !self.is_set() {
            sleep_ms(TICK_MS).await;
        }
    }
}

/// `fut`, or `None` once `stop` is set.
async fn or_stop<T>(fut: impl std::future::Future<Output = T>, stop: &Stop) -> Option<T> {
    match select(Box::pin(fut), Box::pin(stop.wait())).await {
        Either::Left((r, _)) => Some(r),
        Either::Right(_) => None,
    }
}

/// Runs a host script on the host of `plan`: an SSH host, or a PowerShell
/// host through the server, which `approval` is for (#110).
#[allow(clippy::too_many_arguments)]
pub async fn run_host_script(
    net: &Net,
    plan_: &ConnectPlan,
    ask: Rc<dyn Ask>,
    script: &Script,
    values: &BTreeMap<String, String>,
    sudo: Option<&SudoPassword>,
    run_id: &str,
    approval: Option<uuid::Uuid>,
    log: &mut dyn FnMut(String),
    stop: &Stop,
) -> ScriptEnd {
    if !opnterm_run::runs_on(script.kind, plan_.protocol) {
        return ScriptEnd::Failed(opnterm_run::runs_on_text(script.kind).into());
    }
    if plan_.protocol == Protocol::WinRm {
        let (body, values) = match winrm_plan(script, values, sudo.is_some()) {
            Ok(p) => p,
            Err(e) => return ScriptEnd::Failed(e.to_string()),
        };
        let req = ScriptRequest {
            host: plan_.host.0,
            body,
            values,
            approval,
        };
        let ran = crate::server::run_script(net, plan_, &ask, &req, log);
        return match or_stop(ran, stop).await {
            None => ScriptEnd::Cancelled,
            Some(Ok(status)) => ScriptEnd::Exited(Some(status)),
            Some(Err(e)) => ScriptEnd::Failed(e),
        };
    }
    let conn = match or_stop(session::connect_ssh(net, plan_, ask), stop).await {
        None => return ScriptEnd::Cancelled,
        Some(Err(e)) => return ScriptEnd::Failed(e),
        Some(Ok(c)) => c,
    };
    let name = plan_.target.name.clone();
    let end = run_on_conn(&conn, &name, script, values, sudo, run_id, log, stop).await;
    conn.close().await;
    end
}

#[allow(clippy::too_many_arguments)]
async fn run_on_conn(
    conn: &Conn,
    name: &str,
    script: &Script,
    values: &BTreeMap<String, String>,
    sudo: Option<&SudoPassword>,
    run_id: &str,
    log: &mut dyn FnMut(String),
    stop: &Stop,
) -> ScriptEnd {
    let remote = match sftp(conn, name).await {
        Ok(r) => r,
        Err(e) => return ScriptEnd::Failed(format!("SFTP is needed to copy the script: {e}")),
    };
    let os = match remote.home().await {
        Ok(h) => HostOs::from_home(&h),
        Err(e) => {
            remote.close().await;
            return ScriptEnd::Failed(e.to_string());
        }
    };
    let p = match plan(script, values, os, sudo, run_id) {
        Ok(p) => p,
        Err(e) => {
            remote.close().await;
            return ScriptEnd::Failed(e.to_string());
        }
    };
    if stop.is_set() {
        remote.close().await;
        return ScriptEnd::Cancelled;
    }
    if let Err(e) = remote.put(&p.file, &p.bytes).await {
        remote.close().await;
        return ScriptEnd::Failed(e.to_string());
    }
    let mut out = HostOutput::new(os);
    let mut seen = String::new();
    let stdin = p.stdin.as_ref().map_or(&b""[..], |s| s.as_bytes());
    let ran = exec_streamed(
        conn,
        name,
        &p.command,
        stdin,
        &mut |b| {
            let t = out.feed(b);
            if !t.is_empty() {
                if seen.len() < 4096 {
                    seen.push_str(&t);
                }
                log(t);
            }
        },
        stop,
    )
    .await;
    let rest = out.finish();
    if !rest.is_empty() {
        seen.push_str(&rest);
        log(rest);
    }
    let end = match ran {
        Ok(Some(status)) => {
            if status != Some(0) && sudo.is_some() && sudo_refused(&seen) {
                ScriptEnd::Failed("sudo refused the password.".into())
            } else {
                ScriptEnd::Exited(status)
            }
        }
        Ok(None) => {
            if os == HostOs::Posix {
                let cmd = cancel_command(&p.file, out.group, sudo.is_some());
                let never = Stop::default();
                let mut ignore = |_: &[u8]| {};
                let kill = exec_streamed(conn, name, &cmd, stdin, &mut ignore, &never);
                let _ = select(Box::pin(kill), Box::pin(sleep_ms(CANCEL_LIMIT_MS))).await;
            }
            ScriptEnd::Cancelled
        }
        Err(e) => ScriptEnd::Failed(e),
    };
    remote.discard(&p.file).await;
    remote.close().await;
    end
}

/// SFTP on its own channel of `conn`.
pub(crate) async fn sftp(conn: &Conn, name: &str) -> Result<Remote, String> {
    let ch = conn
        .handle
        .channel_open_session()
        .await
        .map_err(|e| ssh_error(name, e.into()))?;
    ch.request_subsystem(true, "sftp")
        .await
        .map_err(|e| ssh_error(name, e.into()))?;
    Remote::new(ch.into_stream())
        .await
        .map_err(|e| e.to_string())
}

/// Runs `command` with `stdin`, its output to `output` as it comes:
/// `Some(exit status)` when it ends, `None` when `stop` was set first
/// (the channel is closed).
async fn exec_streamed(
    conn: &Conn,
    name: &str,
    command: &str,
    stdin: &[u8],
    output: &mut dyn FnMut(&[u8]),
    stop: &Stop,
) -> Result<Option<Option<u32>>, String> {
    let fail = |e: russh::Error| ssh_error(name, e.into());
    let mut ch = conn.handle.channel_open_session().await.map_err(fail)?;
    ch.exec(true, command.as_bytes()).await.map_err(fail)?;
    if !stdin.is_empty() {
        ch.data(stdin).await.map_err(fail)?;
    }
    ch.eof().await.map_err(fail)?;
    let ended = {
        let run = async {
            let mut status = None;
            while let Some(msg) = ch.wait().await {
                match msg {
                    ChannelMsg::Data { data } => output(&data),
                    ChannelMsg::ExtendedData { data, .. } => output(&data),
                    ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                    ChannelMsg::Failure => {
                        return Err(format!("{name} refused to run the command."));
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            Ok(status)
        };
        or_stop(run, stop).await
    };
    match ended {
        Some(r) => r.map(Some),
        None => {
            let _ = ch.close().await;
            Ok(None)
        }
    }
}

/// Runs a Rhai device script against a terminal session to the host of
/// `plan` (SSH or Telnet).
#[allow(clippy::too_many_arguments)]
pub async fn run_device_script(
    net: &Net,
    plan_: &ConnectPlan,
    ask: Rc<dyn Ask>,
    script: &Script,
    values: &BTreeMap<String, String>,
    host: &DeviceHost,
    profiles: Vec<opnterm_highlight::Profile>,
    log: &mut dyn FnMut(String),
    stop: &Stop,
) -> ScriptEnd {
    let start = unix_ms();
    let now = move || (unix_ms() - start).max(0) as u64;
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
    let events: Rc<RefCell<Vec<Event>>> = Rc::default();
    let sink = events.clone();
    let on_event: Rc<dyn Fn(Event)> = Rc::new(move |e| sink.borrow_mut().push(e));
    let session = match or_stop(session::open(net, plan_, size, ask, on_event), stop).await {
        None => return ScriptEnd::Cancelled,
        Some(Err(e)) => return ScriptEnd::Failed(e),
        Some(Ok(s)) => s,
    };
    let end = loop {
        if stop.is_set() {
            break ScriptEnd::Cancelled;
        }
        let got: Vec<Event> = std::mem::take(&mut *events.borrow_mut());
        let mut steps = Vec::new();
        let mut closed = false;
        for e in got {
            match e {
                Event::Data(b) => steps.extend(run.feed(&b, now())),
                Event::Closed(..) => closed = true,
            }
        }
        steps.extend(run.tick(now()));
        let mut over = None;
        for s in steps {
            match s {
                DeviceStep::Send(b) => session.send(b),
                DeviceStep::Log(l) => log(l),
                DeviceStep::Done(files) => over = Some(ScriptEnd::Wrote(files)),
                DeviceStep::Failed(why) => over = Some(ScriptEnd::Failed(why)),
            }
        }
        if let Some(end) = over {
            break end;
        }
        if closed {
            break ScriptEnd::Failed("The session closed before the script ended.".into());
        }
        sleep_ms(TICK_MS).await;
    };
    run.stop();
    session.close();
    end
}
