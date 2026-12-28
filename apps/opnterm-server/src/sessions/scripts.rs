// SPDX-License-Identifier: AGPL-3.0-or-later
//! Running a script on a PowerShell host for the web page, which can't reach
//! one itself. The output goes out as the host sends it, and closing the
//! request stops the script on the host.
//!
//! The script, its values and its output are neither kept nor logged.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::State as S;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::stream;
use opnterm_core::hub_target::TargetUse;
use opnterm_proto::ErrorCode;
use opnterm_proto::approvals::ActionKind;
use opnterm_proto::server_sessions::{
    Protocol, SCRIPT_MAX, SCRIPT_VALUES_MAX, ScriptEnd, ScriptLine, ScriptRequest, StartResponse,
};
use tokio::sync::{mpsc, watch};

use super::connect::{self, Failure, OPEN_TIMEOUT};
use super::live::{Script, ScriptPlace, failure_note, route};
use super::log;
use super::whose::Whose;
use crate::api::{ApiJson, AuthUser, State};
use crate::error::AppError;
use crate::hub;

/// How often an empty line goes out, for proxies that close quiet requests.
const BEAT: Duration = Duration::from_secs(15);
/// Output the page has not taken yet, before the script is stopped.
const BACKLOG: usize = 16 * 1024 * 1024;

const KIND: ActionKind = ActionKind::Snippet;

/// `POST /v1/server-sessions/script`.
pub async fn run(
    S(state): S<State>,
    user: AuthUser,
    ApiJson(req): ApiJson<ScriptRequest>,
) -> Result<Response, AppError> {
    let ScriptRequest {
        host,
        body,
        values,
        approval,
    } = req;
    let hub::open::Place {
        target,
        workspace,
        shared_by,
    } = hub::open::target(&state, &user.uid, host, TargetUse::Unattended).await?;
    if shared_by.is_some() {
        return Err(AppError::Api(
            ErrorCode::Forbidden,
            "scripts don't run on a host that is shared with you by itself",
        ));
    }
    if target.protocol != Protocol::WinRm {
        return Err(AppError::bad_request("this runs on PowerShell hosts only"));
    }
    if body.len() > SCRIPT_MAX {
        return Err(AppError::bad_request("the script is larger than 256 KiB"));
    }
    if values.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() > SCRIPT_VALUES_MAX {
        return Err(AppError::bad_request(
            "the script's values are larger than 64 KiB",
        ));
    }
    let uid = user.uid.clone();
    state
        .db
        .call(move |c| crate::approvals::check(c, &uid, host, KIND, approval).map(|_| ()))
        .await?;
    let addrs = route(&state, &Whose::Account(user.uid.clone()), host, &target).await?;
    let place = ScriptPlace::take(&state, &user.uid, workspace).ok_or(AppError::Api(
        ErrorCode::ServerSessionsBusy,
        "you have as many scripts running on the server as it allows",
    ))?;
    let at = super::place(&target);
    let ready = tokio::time::timeout(OPEN_TIMEOUT, connect::ready(target, &addrs))
        .await
        .unwrap_or_else(|_| Err(Failure::Failed("connecting took too long".into())));
    let ready = match ready {
        Ok(r) => r,
        Err(f) => {
            let note = Some(failure_note(&f));
            let _ = log(&state, &user.uid, host, "failed", at, note).await;
            return Ok(Json(ScriptLine::Refused(StartResponse::from(f))).into_response());
        }
    };
    // Used up here: the script may have run once the host has it.
    let uid = user.uid.clone();
    state
        .db
        .call(move |c| {
            let tx = c.transaction()?;
            crate::approvals::consume(&tx, &uid, host, KIND, approval)?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    // Removed from the workspace while it connected.
    hub::open::host(&state, &user.uid, host).await?;
    let note = Some("script".into());
    let _ = log(&state, &user.uid, host, "started", at.clone(), note).await;

    let script = place.script.clone();
    let task = async move |mut out: Out, stop: watch::Receiver<bool>| {
        let ran = ready.run(&body, &values, &mut |l| out.line(l), stop).await;
        let note = match &ran {
            Ok(Some(status)) => format!("script, exit status {status}"),
            Ok(None) => format!("script, {}", place.script.why()),
            Err(_) => "script, failed".into(),
        };
        let _ = log(&state, &user.uid, host, "ended", at, Some(note)).await;
        drop(place);
        ran.map_err(|e| e.to_string())
    };
    let headers = [
        (header::CONTENT_TYPE.as_str(), "application/x-ndjson"),
        (header::CACHE_CONTROL.as_str(), "no-store"),
        // nginx would keep the lines back.
        ("x-accel-buffering", "no"),
    ];
    Ok((headers, answer(script, BEAT, task)).into_response())
}

/// Where a running script's output goes.
struct Out {
    lines: mpsc::UnboundedSender<ScriptLine>,
    waiting: Arc<AtomicUsize>,
    script: Arc<Script>,
}

impl Out {
    fn line(&mut self, mut line: String) {
        line.push('\n');
        let waiting = self.waiting.fetch_add(line.len(), Ordering::AcqRel);
        if waiting > BACKLOG {
            self.script
                .end("the output came faster than the page could take it");
            return;
        }
        let _ = self.lines.send(ScriptLine::Out(line));
    }
}

/// Stops the script when the answer is dropped: the request was closed.
struct Reader {
    lines: mpsc::UnboundedReceiver<ScriptLine>,
    waiting: Arc<AtomicUsize>,
    script: Arc<Script>,
    beat: tokio::time::Interval,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.script.end("cancelled");
    }
}

/// Runs `task`, and gives its output and its end as they come.
fn answer<F, Fut>(script: Arc<Script>, beat: Duration, task: F) -> Body
where
    F: FnOnce(Out, watch::Receiver<bool>) -> Fut,
    Fut: Future<Output = Result<Option<u32>, String>> + Send + 'static,
{
    let (tx, lines) = mpsc::unbounded_channel();
    let waiting = Arc::new(AtomicUsize::new(0));
    let out = Out {
        lines: tx.clone(),
        waiting: waiting.clone(),
        script: script.clone(),
    };
    let running = task(out, script.stop());
    let ended = script.clone();
    tokio::spawn(async move {
        let end = match running.await {
            Ok(Some(status)) => ScriptEnd::Status(status),
            Ok(None) => ScriptEnd::Error(ended.why()),
            Err(e) => ScriptEnd::Error(e),
        };
        let _ = tx.send(ScriptLine::End(end));
    });
    let start = tokio::time::Instant::now() + beat;
    let reader = Reader {
        lines,
        waiting,
        script,
        beat: tokio::time::interval_at(start, beat),
    };
    Body::from_stream(stream::unfold(reader, async |mut r| {
        let line = tokio::select! {
            line = r.lines.recv() => line?,
            _ = r.beat.tick() => return Some((Ok(Bytes::from_static(b"\n")), r)),
        };
        if let ScriptLine::Out(text) = &line {
            r.waiting.fetch_sub(text.len(), Ordering::AcqRel);
        }
        let mut bytes = serde_json::to_vec(&line).unwrap_or_default();
        bytes.push(b'\n');
        Some((Ok::<_, std::convert::Infallible>(Bytes::from(bytes)), r))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SessionsConfig;
    use crate::sessions::live::Live;
    use futures::StreamExt;
    use uuid::Uuid;

    fn script() -> Arc<Script> {
        let live = Live::new(SessionsConfig::default());
        live.add_script(Uuid::new_v4(), "a", Uuid::new_v4())
            .unwrap()
    }

    async fn next(body: &mut axum::body::BodyDataStream) -> String {
        let bytes = body.next().await.expect("a line").unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn output_comes_before_the_end() {
        let (go, wait) = tokio::sync::oneshot::channel::<()>();
        let mut body = answer(script(), BEAT, async move |mut out: Out, _| {
            out.line("one \"1\"".into());
            let _ = wait.await;
            Ok(Some(3))
        })
        .into_data_stream();
        assert_eq!(next(&mut body).await, "{\"out\":\"one \\\"1\\\"\\n\"}\n");
        go.send(()).unwrap();
        assert_eq!(next(&mut body).await, "{\"end\":{\"status\":3}}\n");
        assert!(body.next().await.is_none());
    }

    #[tokio::test]
    async fn closing_the_request_stops_it() {
        let (stopped, seen) = tokio::sync::oneshot::channel();
        let script = script();
        let body = answer(script.clone(), BEAT, async move |_, mut stop| {
            let _ = stop.wait_for(|s| *s).await;
            let _ = stopped.send(());
            Ok(None)
        });
        drop(body);
        seen.await.unwrap();
        assert_eq!(script.why(), "cancelled");
    }

    #[tokio::test]
    async fn why_it_was_stopped_is_said() {
        let script = script();
        let mut body = answer(script.clone(), BEAT, async move |_, mut stop| {
            let _ = stop.wait_for(|s| *s).await;
            Ok(None)
        })
        .into_data_stream();
        script.end("the server stopped");
        assert_eq!(
            next(&mut body).await,
            "{\"end\":{\"error\":\"the server stopped\"}}\n"
        );
    }

    #[tokio::test]
    async fn output_nobody_takes_stops_it() {
        let script = script();
        let _body = answer(script.clone(), BEAT, async move |mut out: Out, mut stop| {
            while !*stop.borrow_and_update() {
                out.line("x".repeat(1024 * 1024));
            }
            Ok(None)
        });
        script.stop().wait_for(|s| *s).await.unwrap();
        assert!(script.why().contains("faster than the page"));
    }

    #[tokio::test]
    async fn a_quiet_script_keeps_the_request_open() {
        let (go, wait) = tokio::sync::oneshot::channel::<()>();
        let mut body = answer(script(), Duration::from_millis(5), async move |_, _| {
            let _ = wait.await;
            Ok(Some(0))
        })
        .into_data_stream();
        assert_eq!(next(&mut body).await, "\n");
        go.send(()).unwrap();
        while let Ok(line) = tokio::time::timeout(Duration::from_secs(5), next(&mut body)).await {
            if line != "\n" {
                assert_eq!(line, "{\"end\":{\"status\":0}}\n");
                return;
            }
        }
        panic!("it never ended");
    }
}
