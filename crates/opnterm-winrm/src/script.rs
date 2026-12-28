// SPDX-License-Identifier: GPL-3.0-or-later
//! Running one script in a session of its own, with nobody watching.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use psrp_rs::{Command, PsValue, PsrpError, PsrpTransport, RunspacePool};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::client::{self, explain};
use crate::console::clean;
use crate::host::{HostSide, Msg};
use crate::session::{Ended, close, formatted, quiet, stream};
use crate::tunnel::Tunnel;
use crate::watch::{Calls, Watched};
use crate::{Dial, WinRmError, WinRmOptions};

/// The width tables in the log are made for.
const COLUMNS: u16 = 120;
/// How long signing in may take.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(45);

/// Runs `body` in a session of its own, with `values` as its named
/// parameters. Nothing is copied to the host. `log` gets each line it writes.
///
/// The status is the script's `exit` code; without one, 1 if an error ended
/// it, else the code of the last program it ran, else 0. It is `None` when
/// the script was stopped.
pub async fn run_script(
    opts: WinRmOptions,
    dial: Arc<dyn Dial>,
    body: &str,
    values: &BTreeMap<String, String>,
    log: &mut (dyn FnMut(String) + Send),
    stop: watch::Receiver<bool>,
) -> Result<Option<u32>, WinRmError> {
    let tunnel =
        Tunnel::start(dial, &opts.address, opts.port).map_err(|e| WinRmError::Io(e.to_string()))?;
    let client = client::build(&opts, &tunnel)?;
    let (side, msgs) = HostSide::unattended();
    let mut early = stop.clone();
    let pool = tokio::select! {
        pool = tokio::time::timeout(SIGN_IN_TIMEOUT, client::open(&client, &opts, &tunnel, &side)) => {
            pool.map_err(|_| WinRmError::Io("The host took too long to sign in.".into()))??
        }
        () = stopped(&mut early) => return Ok(None),
    };
    run(pool, side, msgs, body, values, log, stop)
        .await
        .map_err(|e| explain(&e, &opts, &tunnel))
}

/// [`run_script`] over a transport of the caller's, for tests.
#[doc(hidden)]
pub async fn over<T: PsrpTransport + Sync>(
    transport: T,
    body: &str,
    values: &BTreeMap<String, String>,
    log: &mut (dyn FnMut(String) + Send),
    stop: watch::Receiver<bool>,
) -> Result<Option<u32>, PsrpError> {
    let (side, msgs) = HostSide::unattended();
    let transport = Watched::new(transport, side.calls.clone());
    let pool = client::pool(&side).open(transport).await?;
    run(pool, side, msgs, body, values, log, stop).await
}

/// Until the run is to stop; for ever when nobody can say so any more.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    if stop.wait_for(|stop| *stop).await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn run<T: PsrpTransport>(
    mut pool: RunspacePool<T>,
    side: HostSide,
    mut msgs: mpsc::Receiver<Msg>,
    body: &str,
    values: &BTreeMap<String, String>,
    log: &mut (dyn FnMut(String) + Send),
    mut stop: watch::Receiver<bool>,
) -> Result<Option<u32>, PsrpError> {
    let mut lines = Lines {
        log,
        partial: String::new(),
    };
    let cancel = CancellationToken::new();
    let status = {
        let work = execute(&mut pool, &side, body, values, &cancel);
        let mut work = std::pin::pin!(work);
        loop {
            tokio::select! {
                biased;
                // The log first: what is in it was written before the end.
                Some(msg) = msgs.recv() => lines.add(msg),
                status = &mut work => break status,
                () = stopped(&mut stop), if !cancel.is_cancelled() => cancel.cancel(),
            }
        }
    };
    while let Ok(msg) = msgs.try_recv() {
        lines.add(msg);
    }
    lines.finish();
    let status = status?;
    close(pool).await;
    Ok(status)
}

async fn execute<T: PsrpTransport>(
    pool: &mut RunspacePool<T>,
    side: &HostSide,
    body: &str,
    values: &BTreeMap<String, String>,
    cancel: &CancellationToken,
) -> Result<Option<u32>, PsrpError> {
    let mut command = Command::script(body);
    for (name, value) in values {
        command = command.with_param(name, value.as_str());
    }
    let pipeline = formatted(command, COLUMNS);
    let ended = stream(pool, pipeline, cancel, &side.msgs).await?;
    status(pool, &side.calls, ended).await
}

async fn status<T: PsrpTransport>(
    pool: &mut RunspacePool<T>,
    calls: &Calls,
    ended: Ended,
) -> Result<Option<u32>, PsrpError> {
    // Windows counts codes without a sign: -1 is 4294967295.
    if let Some(code) = calls.take_exit() {
        return Ok(Some(code as u32));
    }
    match ended {
        Ended::Stopped => Ok(None),
        Ended::Failed => Ok(Some(1)),
        Ended::Completed => {
            let last = Command::script("$global:LASTEXITCODE");
            let values = quiet(pool, last, Duration::from_secs(10), None).await?;
            let code = values.last().and_then(PsValue::as_i64);
            Ok(Some(code.map_or(0, |code| code as u32)))
        }
    }
}

struct Lines<'a> {
    log: &'a mut (dyn FnMut(String) + Send),
    partial: String,
}

impl Lines<'_> {
    fn add(&mut self, msg: Msg) {
        let Msg::Output(text, _) = msg else { return };
        self.partial.push_str(&plain(&text));
        while let Some(end) = self.partial.find('\n') {
            let rest = self.partial.split_off(end + 1);
            let mut line = std::mem::replace(&mut self.partial, rest);
            line.truncate(line.trim_end().len());
            (self.log)(line);
        }
    }

    fn finish(&mut self) {
        if !self.partial.is_empty() {
            (self.log)(std::mem::take(&mut self.partial));
        }
    }
}

/// Without colours too: a log is read as text.
fn plain(text: &str) -> String {
    let text = clean(text);
    let mut parts = text.split('\x1b');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str(part.split_once('m').map_or("", |(_, rest)| rest));
    }
    out
}
