// SPDX-License-Identifier: GPL-3.0-or-later
//! A PowerShell session as the terminals know it: bytes to draw come out,
//! keys and resizes go in.
//!
//! Two halves run side by side. The front has the console and the terminal,
//! the back has the host and runs one command at a time. The front never
//! waits for the back, so Ctrl+C always works.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use bytes::BytesMut;
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput, TermSize};
use psrp_rs::{
    Command, ErrorRecord, FromPsObject, Pipeline, PipelineEvent, PsValue, PsrpError, PsrpTransport,
    RunspacePool,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::client::{self, explain};
use crate::console::{Act, Console, Style};
use crate::host::{HostSide, Msg};
use crate::tunnel::Tunnel;
use crate::watch::Watched;
use crate::{BoxFuture, Dial, WinRmError, WinRmOptions};

/// For the host's `prompt` function.
const PROMPT_LIMIT: Duration = Duration::from_secs(10);
const KEY_LIMIT: Duration = Duration::from_secs(20);
const COMPLETE_LIMIT: Duration = Duration::from_secs(3);
/// For closing the shell on the host.
const CLOSE_LIMIT: Duration = Duration::from_secs(10);
/// Windows ends a session that is quiet for two hours, and a network much
/// sooner forgets the connection.
const KEEP_ALIVE: Duration = Duration::from_secs(240);
/// Drawn bytes sent as one piece.
const PIECE: usize = 32 * 1024;

// These two run in the session, where a variable of theirs would take the
// place of the user's: `& { }` gives them a scope of their own.

/// Tells whether a block ends too early.
const IS_INCOMPLETE: &str = "& { param($Block) $Errors = $null; $Tokens = $null; \
    [void][System.Management.Automation.Language.Parser]::ParseInput(\
    $Block, [ref]$Tokens, [ref]$Errors); \
    [bool]@($Errors | Where-Object { $_.IncompleteInput }).Count } $args[0]";

/// The place and the length to replace, then the texts to put there.
const COMPLETIONS: &str = "& { param($Line, $Cursor) \
    $Found = TabExpansion2 -inputScript $Line -cursorColumn $Cursor; \
    $Found.ReplacementIndex; $Found.ReplacementLength; \
    $Found.CompletionMatches | Select-Object -First 250 | ForEach-Object { $_.CompletionText } } \
    $args[0] $args[1]";

/// Opens a PowerShell session.
pub async fn open(
    opts: WinRmOptions,
    dial: Arc<dyn Dial>,
    size: TermSize,
) -> Result<SessionHandle, WinRmError> {
    let tunnel =
        Tunnel::start(dial, &opts.address, opts.port).map_err(|e| WinRmError::Io(e.to_string()))?;
    let client = client::build(&opts, &tunnel)?;
    let (ready, opened) = oneshot::channel();
    // The pool borrows the client, so both live in the task.
    tokio::spawn(async move {
        let (side, msgs) = HostSide::new(size.cols, size.rows, true);
        let pool = match client::open(&client, &opts, &tunnel, &side).await {
            Ok(pool) => pool,
            Err(e) => return drop(ready.send(Err(e))),
        };
        let (handle, ends) = ends();
        if ready.send(Ok(handle)).is_err() {
            // Given up while it opened.
            return close(pool).await;
        }
        let lost = |e: &PsrpError| explain(e, &opts, &tunnel).to_string();
        run(pool, side, msgs, size, ends, lost).await;
    });
    opened
        .await
        .unwrap_or_else(|_| Err(WinRmError::Io("The session ended while it opened.".into())))
}

/// Signs in, then closes.
pub async fn test(opts: WinRmOptions, dial: Arc<dyn Dial>) -> Result<(), WinRmError> {
    let tunnel =
        Tunnel::start(dial, &opts.address, opts.port).map_err(|e| WinRmError::Io(e.to_string()))?;
    let client = client::build(&opts, &tunnel)?;
    let (side, _msgs) = HostSide::unattended();
    close(client::open(&client, &opts, &tunnel, &side).await?).await;
    Ok(())
}

/// A session over a transport of the caller's, for tests.
pub async fn over<T: PsrpTransport + Sync + 'static>(
    transport: T,
    size: TermSize,
) -> Result<SessionHandle, PsrpError> {
    let (side, msgs) = HostSide::new(size.cols, size.rows, true);
    let transport = Watched::new(transport, side.calls.clone());
    let pool = client::pool(&side).open(transport).await?;
    let (handle, ends) = ends();
    tokio::spawn(run(pool, side, msgs, size, ends, |e: &PsrpError| {
        e.to_string()
    }));
    Ok(handle)
}

/// The session's ends of a [`SessionHandle`]'s channels.
struct Ends {
    events: mpsc::Sender<SessionEvent>,
    input: mpsc::Receiver<SessionInput>,
}

fn ends() -> (SessionHandle, Ends) {
    let (event_tx, event_rx) = mpsc::channel(256);
    let (input_tx, input_rx) = mpsc::channel(64);
    let handle = SessionHandle {
        events: event_rx,
        input: input_tx,
    };
    let ends = Ends {
        events: event_tx,
        input: input_rx,
    };
    (handle, ends)
}

pub(crate) async fn close<T: PsrpTransport>(pool: RunspacePool<T>) {
    // The host closes it by itself later if this fails.
    let _ = tokio::time::timeout(CLOSE_LIMIT, pool.close()).await;
}

/// Runs the session to its end; exactly one `Closed`, last.
///
/// Boxed, as `client::open` is.
fn run<'a, T: PsrpTransport + Sync + 'a>(
    pool: RunspacePool<T>,
    side: HostSide,
    msgs: mpsc::Receiver<Msg>,
    size: TermSize,
    ends: Ends,
    lost: impl Fn(&PsrpError) -> String + Send + Sync + 'a,
) -> BoxFuture<'a, ()> {
    Box::pin(supervise(pool, side, msgs, size, ends, lost))
}

async fn supervise<T: PsrpTransport + Sync>(
    pool: RunspacePool<T>,
    side: HostSide,
    mut msgs: mpsc::Receiver<Msg>,
    size: TermSize,
    ends: Ends,
    lost: impl Fn(&PsrpError) -> String + Send + Sync,
) {
    let cols = Arc::new(AtomicU16::new(size.cols));
    let (orders, received) = mpsc::unbounded_channel();
    let back = Back {
        pool,
        side,
        cols: cols.clone(),
        lost,
    };
    let mut front = Front {
        console: Console::new(size.cols),
        events: ends.events,
        orders,
        cancel: CancellationToken::new(),
        answer: None,
        pending: BytesMut::new(),
        cols,
    };
    let mut input = ends.input;
    let mut back = std::pin::pin!(back.run(received));
    let reason = tokio::select! {
        reason = &mut back => {
            while let Ok(msg) = msgs.try_recv() {
                let _ = front.show(msg);
            }
            reason
        }
        () = front.run(&mut input, &mut msgs) => {
            front.cancel.cancel();
            front.answer = None;
            // Without orders to come, the back closes the shell.
            drop(std::mem::replace(&mut front.orders, mpsc::unbounded_channel().0));
            drop(msgs);
            let _ = tokio::time::timeout(CLOSE_LIMIT * 2, back).await;
            CloseReason::Exited(None)
        }
    };
    let last = front.pending.split().freeze();
    if !last.is_empty() {
        let _ = front.events.send(SessionEvent::Data(last)).await;
    }
    let _ = front.events.send(SessionEvent::Closed { reason }).await;
}

enum Order {
    Run {
        block: String,
        cancel: CancellationToken,
    },
    Complete {
        line: String,
        cursor: usize,
        cancel: CancellationToken,
    },
}

struct Front {
    console: Console,
    events: mpsc::Sender<SessionEvent>,
    orders: mpsc::UnboundedSender<Order>,
    /// Stops what the last order started.
    cancel: CancellationToken,
    /// Where the answer to the question on the screen goes.
    answer: Option<oneshot::Sender<Zeroizing<String>>>,
    /// Drawn, and not yet taken by the terminal.
    pending: BytesMut,
    cols: Arc<AtomicU16>,
}

impl Front {
    /// Until the person ends the session.
    async fn run(
        &mut self,
        input: &mut mpsc::Receiver<SessionInput>,
        msgs: &mut mpsc::Receiver<Msg>,
    ) {
        loop {
            let events = self.events.clone();
            tokio::select! {
                biased;
                given = input.recv() => match given {
                    Some(SessionInput::Data(bytes)) => {
                        let acts = self.console.input(&bytes);
                        if self.act(acts).is_break() {
                            return;
                        }
                    }
                    Some(SessionInput::Resize(size)) => {
                        self.cols.store(size.cols, Ordering::Relaxed);
                        let acts = self.console.resize(size.cols);
                        let _ = self.act(acts);
                    }
                    Some(SessionInput::Close) | None => return,
                },
                room = events.reserve(), if !self.pending.is_empty() => match room {
                    Ok(room) => {
                        let piece = self.pending.len().min(PIECE);
                        room.send(SessionEvent::Data(self.pending.split_to(piece).freeze()));
                    }
                    Err(_) => return,
                },
                // Nothing more from the host until the terminal has drawn
                // what there is: then the host waits too.
                Some(msg) = msgs.recv(), if self.pending.is_empty() => {
                    if self.show(msg).is_break() {
                        return;
                    }
                    while self.pending.len() < PIECE && let Ok(msg) = msgs.try_recv() {
                        if self.show(msg).is_break() {
                            return;
                        }
                    }
                }
                () = events.closed() => return,
            }
        }
    }

    fn show(&mut self, msg: Msg) -> ControlFlow<()> {
        let acts = match msg {
            Msg::Output(text, style) => self.console.output(&text, style),
            Msg::Prompt(text) => self.console.prompt(&text),
            Msg::Ask { text, ask, answer } => {
                self.answer = Some(answer);
                self.console.ask(&text, ask)
            }
            Msg::Incomplete(block) => self.console.incomplete(block),
            Msg::Completed {
                start,
                len,
                options,
            } => self.console.completed(start, len, options),
        };
        self.act(acts)
    }

    fn act(&mut self, acts: Vec<Act>) -> ControlFlow<()> {
        for act in acts {
            match act {
                Act::Draw(bytes) => self.pending.extend_from_slice(&bytes),
                Act::Run(block) => {
                    let cancel = self.next_order();
                    let _ = self.orders.send(Order::Run { block, cancel });
                }
                Act::Complete { line, cursor } => {
                    let cancel = self.next_order();
                    let _ = self.orders.send(Order::Complete {
                        line,
                        cursor,
                        cancel,
                    });
                }
                Act::Answer(text) => {
                    if let Some(answer) = self.answer.take() {
                        let _ = answer.send(text);
                    }
                }
                Act::Interrupt => {
                    self.cancel.cancel();
                    self.answer = None;
                }
                Act::Exit => return ControlFlow::Break(()),
            }
        }
        ControlFlow::Continue(())
    }

    /// Stops a completion that is still being looked for.
    fn next_order(&mut self) -> CancellationToken {
        self.cancel.cancel();
        self.cancel = CancellationToken::new();
        self.cancel.clone()
    }
}

struct Back<T: PsrpTransport + Sync, L> {
    pool: RunspacePool<T>,
    side: HostSide,
    cols: Arc<AtomicU16>,
    lost: L,
}

impl<T: PsrpTransport + Sync, L: Fn(&PsrpError) -> String + Send + Sync> Back<T, L> {
    async fn run(mut self, mut orders: mpsc::UnboundedReceiver<Order>) -> CloseReason {
        match self.serve(&mut orders).await {
            Ok(()) => {
                close(self.pool).await;
                CloseReason::Exited(None)
            }
            Err(e) => CloseReason::Error((self.lost)(&e)),
        }
    }

    /// Until there are no more orders, or a script ends the session.
    async fn serve(&mut self, orders: &mut mpsc::UnboundedReceiver<Order>) -> psrp_rs::Result<()> {
        self.key().await?;
        self.prompt().await?;
        loop {
            let order = match tokio::time::timeout(KEEP_ALIVE, orders.recv()).await {
                Ok(Some(order)) => order,
                Ok(None) => return Ok(()),
                Err(_) => {
                    let nothing = Command::script("$null");
                    quiet(&mut self.pool, nothing, PROMPT_LIMIT, None).await?;
                    continue;
                }
            };
            match order {
                Order::Run { block, cancel } => {
                    if self.incomplete(&block, &cancel).await? {
                        self.send(Msg::Incomplete(block)).await;
                        continue;
                    }
                    self.command(&block, &cancel).await?;
                    if self.side.calls.take_exit().is_some() {
                        return Ok(());
                    }
                    if orders.is_closed() {
                        return Ok(());
                    }
                    self.prompt().await?;
                }
                Order::Complete {
                    line,
                    cursor,
                    cancel,
                } => {
                    let msg = self.complete(line, cursor, &cancel).await?;
                    self.send(msg).await;
                }
            }
        }
    }

    /// Agrees on the key that passwords are sent with. The library would do
    /// so at the first password a script asks for, but while a command runs
    /// it reads only what that command sends, and never sees the answer.
    async fn key(&mut self) -> psrp_rs::Result<()> {
        tokio::time::timeout(KEY_LIMIT, self.pool.request_session_key())
            .await
            .unwrap_or_else(|_| {
                Err(PsrpError::Protocol(
                    "The host did not agree on a key for passwords.".into(),
                ))
            })
    }

    async fn send(&self, msg: Msg) {
        let _ = self.side.msgs.send(msg).await;
    }

    async fn prompt(&mut self) -> psrp_rs::Result<()> {
        let values = quiet(
            &mut self.pool,
            Command::script("prompt"),
            PROMPT_LIMIT,
            None,
        )
        .await?;
        let text: String = values.iter().map(text).collect();
        let text = text.trim_end_matches(['\r', '\n']);
        let text = if text.is_empty() { "PS> " } else { text };
        self.send(Msg::Prompt(text.to_owned())).await;
        Ok(())
    }

    async fn incomplete(
        &mut self,
        block: &str,
        cancel: &CancellationToken,
    ) -> psrp_rs::Result<bool> {
        let command = Command::script(IS_INCOMPLETE).with_arg(block);
        let values = quiet(&mut self.pool, command, PROMPT_LIMIT, Some(cancel)).await?;
        Ok(values.last().and_then(PsValue::as_bool) == Some(true))
    }

    async fn complete(
        &mut self,
        line: String,
        cursor: usize,
        cancel: &CancellationToken,
    ) -> psrp_rs::Result<Msg> {
        let command = Command::script(COMPLETIONS)
            .with_arg(line)
            .with_arg(i32::try_from(cursor).unwrap_or(i32::MAX));
        let values = quiet(&mut self.pool, command, COMPLETE_LIMIT, Some(cancel)).await?;
        let mut values = values.iter();
        let mut place = || {
            let number = values.next().and_then(PsValue::as_i32);
            number.and_then(|n| usize::try_from(n).ok())
        };
        let (start, len) = (place(), place());
        let options = values.map(text).filter(|t| !t.is_empty()).collect();
        Ok(match start.zip(len) {
            Some((start, len)) => Msg::Completed {
                start,
                len,
                options,
            },
            None => Msg::Completed {
                start: 0,
                len: 0,
                options: Vec::new(),
            },
        })
    }

    async fn command(&mut self, block: &str, cancel: &CancellationToken) -> psrp_rs::Result<()> {
        let cols = self.cols.load(Ordering::Relaxed).max(4);
        let pipeline = formatted(Command::script(block), cols).with_history(true);
        let msgs = self.side.msgs.clone();
        stream(&mut self.pool, pipeline, cancel, &msgs).await?;
        Ok(())
    }
}

/// `command` with its output as lines of text, at most `cols` wide.
pub(crate) fn formatted(command: Command, cols: u16) -> Pipeline {
    let format = Command::new("Out-String")
        .with_switch("Stream")
        .with_param("Width", i32::from(cols));
    Pipeline::empty().add_command(command).add_command(format)
}

/// How a command ended; an error means that the session is lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    Completed,
    /// By an error it did not catch.
    Failed,
    Stopped,
}

/// Passes text on, but not what comes after a stop.
struct Printer<'a> {
    msgs: &'a mpsc::Sender<Msg>,
    cancel: &'a CancellationToken,
}

impl Printer<'_> {
    async fn print(&self, text: String, style: Style) {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => {}
            _ = self.msgs.send(Msg::Output(text, style)) => {}
        }
    }
}

/// Runs a pipeline and passes on what it writes as it comes.
pub(crate) async fn stream<T: PsrpTransport>(
    pool: &mut RunspacePool<T>,
    pipeline: Pipeline,
    cancel: &CancellationToken,
    msgs: &mpsc::Sender<Msg>,
) -> psrp_rs::Result<Ended> {
    let out = Printer { msgs, cancel };
    if cancel.is_cancelled() {
        return Ok(Ended::Stopped);
    }
    let mut first_error = None;
    let mut running = match pipeline.start(pool).await {
        Ok(running) => running,
        Err(e) => return ended(e, None, &out).await,
    };
    loop {
        match running.next_event_with_cancel(cancel).await {
            Ok(Some(PipelineEvent::Output(value))) => {
                out.print(text(&value) + "\n", Style::Plain).await;
            }
            Ok(Some(PipelineEvent::Error(value))) => {
                let (message, full) = error(&value);
                first_error.get_or_insert(message);
                out.print(full + "\n", Style::Error).await;
            }
            // Warnings and the like also come as calls of the host.
            Ok(Some(_)) => {}
            Ok(None) => return Ok(Ended::Completed),
            Err(e) => return ended(e, first_error, &out).await,
        }
    }
}

async fn ended(
    error: PsrpError,
    first_error: Option<String>,
    out: &Printer<'_>,
) -> psrp_rs::Result<Ended> {
    let message = match error {
        PsrpError::Cancelled | PsrpError::Stopped => return Ok(Ended::Stopped),
        PsrpError::PipelineFailed(message) => {
            // The library puts the errors that were already shown after it.
            let shown = first_error.map(|e| e.trim().to_owned()).unwrap_or_default();
            if shown.is_empty() {
                message
            } else if message.starts_with(&shown) {
                return Ok(Ended::Failed);
            } else {
                match message.split_once(&format!("; {shown}")) {
                    Some((reason, _)) => reason.to_owned(),
                    None => message,
                }
            }
        }
        // Too much output, or a value that can't be read. The command is
        // stopped then, and the session goes on.
        e @ (PsrpError::Protocol(_) | PsrpError::Clixml(_)) => e.to_string(),
        e => return Err(e),
    };
    out.print(message + "\n", Style::Error).await;
    Ok(Ended::Failed)
}

/// Runs a small command of our own. What it can't do gives no values; an
/// error means that the session is lost.
pub(crate) async fn quiet<T: PsrpTransport>(
    pool: &mut RunspacePool<T>,
    command: Command,
    limit: Duration,
    cancel: Option<&CancellationToken>,
) -> psrp_rs::Result<Vec<PsValue>> {
    let stop = cancel.map_or_else(CancellationToken::new, CancellationToken::child_token);
    let work = Pipeline::empty()
        .add_command(command)
        .run_with_cancel(pool, stop.clone());
    let mut work = std::pin::pin!(work);
    let done = tokio::select! {
        done = &mut work => done,
        () = tokio::time::sleep(limit) => {
            stop.cancel();
            work.await
        }
    };
    match done {
        Ok(values) => Ok(values),
        Err(PsrpError::Cancelled | PsrpError::Stopped | PsrpError::PipelineFailed(_)) => {
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

/// A value as text; what comes out of `Out-String` is text already.
fn text(value: &PsValue) -> String {
    match value {
        PsValue::String(text) => text.clone(),
        PsValue::Object(object) => match (&object.to_string, object.get("_value")) {
            (Some(text), _) => text.clone(),
            (None, Some(value)) => value.as_str().unwrap_or_default().to_owned(),
            (None, None) => String::new(),
        },
        _ => String::new(),
    }
}

/// An error's message, and the whole text Windows PowerShell shows for it.
fn error(value: &PsValue) -> (String, String) {
    let record = ErrorRecord::from_ps_object(value).unwrap_or_default();
    let property = |name| {
        let value = value.as_object().and_then(|o| o.get(name));
        value.map(text).filter(|t| !t.trim().is_empty())
    };
    let message = record
        .exception
        .and_then(|e| e.message)
        .or_else(|| Some(text(value)).filter(|t| !t.is_empty()))
        .unwrap_or_else(|| "The command failed.".into());
    let id = record.fully_qualified_error_id.unwrap_or_default();
    let mut full = property("ErrorDetails_Message").unwrap_or_else(|| message.clone());
    // A line a program wrote to its error output is only that line.
    if id.starts_with("NativeCommandError") {
        return (message, full);
    }
    let mut add = |text: String| {
        if !full.ends_with('\n') {
            full.push('\n');
        }
        full.push_str(&text);
    };
    if let Some(place) = record.invocation_info.and_then(|i| i.position_message)
        && !place.trim().is_empty()
    {
        add(place);
    }
    if let Some(category) = property("ErrorCategory_Message") {
        add(format!("    + CategoryInfo          : {category}"));
    }
    if !id.is_empty() {
        add(format!("    + FullyQualifiedErrorId : {id}"));
    }
    (message, full)
}
