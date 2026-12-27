// SPDX-License-Identifier: GPL-3.0-or-later
//! Terminal sessions from the browser: SSH (russh, as in the apps) or
//! Telnet, through the server's relay and any jump hosts.
//!
//! Host keys are checked here, against the workspace's synced known hosts,
//! so a server that tried to intercept a session fails the check exactly as
//! it would in the apps. Jump hosts are reached over SSH channels from the
//! first one, so the relay sees only the first hop. Signing in shares
//! `opnterm_ssh::auth` with the apps.

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures::channel::{mpsc, oneshot};
use futures::future::{BoxFuture, Either, LocalBoxFuture, select};
use futures::{FutureExt, StreamExt};
use opnterm_core::hub_target::SERVER_ONLY;
use opnterm_core::ids::HostId;
use opnterm_core::model::Protocol;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_core::session::{CloseReason, TermSize};
use opnterm_proto::RelayProtocol;
use opnterm_ssh::auth::{Prompter, SshAuth, SshError, authenticate};
use opnterm_ssh::known_hosts::{HostKeyStatus, check, trusted_key_types};
use opnterm_ssh::policy::{prefer_trusted_key_types, to_preferred};
use opnterm_sync::{ServerClient, SharedSession};
use russh::client::{self, DisconnectReason};
use russh::keys::{PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::FetchTransport;
use crate::browser::sleep_ms;
use crate::connect::{ConnectPlan, Hop, Login};
use crate::relay::{self, CloseNote};

const TERM: &str = "xterm-256color";
/// Connecting and signing in, not counting time spent answering questions.
const CONNECT_TIMEOUT_MS: u32 = 30_000;
/// How long the server may take to start the shell.
const SHELL_TIMEOUT_MS: u32 = 15_000;
/// How long a close waits for the server to confirm it.
const CLOSE_GRACE_MS: u32 = 5_000;
const TICK_MS: u32 = 250;

/// What the page answers while a session starts. Implemented by the UI.
pub trait Ask {
    /// A host key not seen before (only [`HostKeyStatus::Unknown`]): trust it?
    fn host_key(&self, hop: &str, status: HostKeyStatus) -> LocalBoxFuture<'static, bool>;
    /// The host shows another key than the one trusted for it: replace the
    /// saved key with `changed.got` and connect?
    fn host_key_changed(&self, hop: &str, changed: ChangedKey) -> LocalBoxFuture<'static, bool>;
    /// A username and password for `hop`, the host `host` (`None`:
    /// cancelled).
    fn login(
        &self,
        host: HostId,
        hop: &str,
        username: Option<String>,
    ) -> LocalBoxFuture<'static, Option<(String, Secret)>>;
    /// The login just asked for signed in to `host`: save it now if the
    /// user chose to.
    fn login_worked(&self, host: HostId);
    /// Answers to the server's questions (`None`: cancelled).
    fn keyboard_interactive(
        &self,
        hop: &str,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    ) -> LocalBoxFuture<'static, Option<Vec<Secret>>>;
    /// A key the user trusted, now proved by the server: save it.
    fn trusted(&self, entry: KnownHostEntry);
    /// Saves a key the user trusted and syncs it, for a session the server
    /// starts: done once the server has it.
    fn save_trusted(&self, entry: KnownHostEntry) -> LocalBoxFuture<'static, Result<(), String>>;
    /// Sends the changes the server doesn't have yet, for a session it
    /// starts: it reads the host from what it has. False: it does not have
    /// them all.
    fn send_changes(&self) -> LocalBoxFuture<'static, bool>;
}

/// What a session tells the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Data(Vec<u8>),
    /// The session ended (why, in plain words, and how, for what the tab
    /// does next). Sent once, last.
    Closed(String, CloseReason),
}

#[derive(Debug)]
pub(crate) enum Input {
    Data(Vec<u8>),
    Resize(TermSize),
    Close,
}

/// An open session: send it keystrokes, sizes, or close it. Dropping every
/// clone closes it too.
#[derive(Clone)]
pub struct Session {
    input: mpsc::UnboundedSender<Input>,
    exec: Exec,
}

/// Where a session's side commands (the status bar's host stats, #115)
/// run: its own SSH connection, or the server's session.
#[derive(Clone)]
enum Exec {
    None,
    Direct(Rc<Conn>, String),
    Server(Net, uuid::Uuid),
}

/// Runs commands beside a terminal, on the same SSH connection (no
/// terminal, no second sign-in), or on the server's session.
#[derive(Clone)]
pub struct Runner(Exec);

/// How long one command beside the terminal may take.
const RUN_WAIT_MS: u32 = 10_000;

impl Runner {
    /// Runs `command`: its output and exit status.
    pub async fn run(&self, command: &str) -> Result<(String, Option<u32>), String> {
        let run = async {
            match &self.0 {
                Exec::None => Err("not an SSH session".into()),
                Exec::Direct(conn, name) => run_on(conn, name, command).await,
                Exec::Server(net, id) => {
                    opnterm_sync::server_session_exec(&net.client, &net.shared, *id, command)
                        .await
                        .map(|o| (o.stdout, o.status))
                        .map_err(|e| e.user_message())
                }
            }
        };
        let wait = crate::browser::sleep_ms(RUN_WAIT_MS);
        match select(Box::pin(run), Box::pin(wait)).await {
            Either::Left((r, _)) => r,
            Either::Right(_) => Err("timed out".into()),
        }
    }
}

impl Session {
    pub(crate) fn new(input: mpsc::UnboundedSender<Input>) -> Session {
        Session {
            input,
            exec: Exec::None,
        }
    }

    /// A session the server runs (`id`): commands run there.
    pub(crate) fn on_server(mut self, net: Net, id: uuid::Uuid) -> Session {
        self.exec = Exec::Server(net, id);
        self
    }

    /// Where commands beside the terminal run (an SSH session); `None`
    /// for anything else.
    pub fn runner(&self) -> Option<Runner> {
        (!matches!(self.exec, Exec::None)).then(|| Runner(self.exec.clone()))
    }

    pub fn send(&self, data: Vec<u8>) {
        let _ = self.input.unbounded_send(Input::Data(data));
    }

    pub fn resize(&self, size: TermSize) {
        let _ = self.input.unbounded_send(Input::Resize(size));
    }

    pub fn close(&self) {
        let _ = self.input.unbounded_send(Input::Close);
    }
}

/// The server API, for relay tickets.
#[derive(Clone)]
pub struct Net {
    pub client: Rc<ServerClient<FetchTransport>>,
    pub shared: SharedSession,
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
type Stream = Box<dyn Io>;

/// A host key that differs from the one saved for its host, port and key
/// type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedKey {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    /// The saved key's fingerprint.
    pub expected: String,
    /// The fingerprint the host shows now.
    pub got: String,
}

// ----- questions, from russh's Send world to the page -----

enum Question {
    HostKey(String, HostKeyStatus, oneshot::Sender<bool>),
    HostKeyChanged(String, ChangedKey, oneshot::Sender<bool>),
    Keyboard {
        hop: String,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
        reply: oneshot::Sender<Option<Vec<Secret>>>,
    },
}

/// russh's prompter: passes questions to the page and waits. While a
/// question is open the connect deadline stops.
struct Bridge {
    hop: String,
    tx: mpsc::UnboundedSender<Question>,
    in_prompt: Arc<AtomicUsize>,
}

struct Asking(Arc<AtomicUsize>);

impl Asking {
    fn new(n: &Arc<AtomicUsize>) -> Self {
        n.fetch_add(1, Ordering::SeqCst);
        Asking(n.clone())
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Prompter for Bridge {
    fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        let (reply, rx) = oneshot::channel();
        let sent = self.tx.unbounded_send(Question::Keyboard {
            hop: self.hop.clone(),
            name,
            instructions,
            prompts,
            reply,
        });
        let asking = Asking::new(&self.in_prompt);
        Box::pin(async move {
            let _asking = asking;
            if sent.is_err() {
                return None;
            }
            rx.await.ok().flatten()
        })
    }

    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool> {
        let (reply, rx) = oneshot::channel();
        let sent = self
            .tx
            .unbounded_send(Question::HostKey(self.hop.clone(), status, reply));
        let asking = Asking::new(&self.in_prompt);
        Box::pin(async move {
            let _asking = asking;
            sent.is_ok() && rx.await.unwrap_or(false)
        })
    }
}

impl Bridge {
    /// Asks whether to replace a changed host key (not part of russh's
    /// prompter: the handler asks it itself).
    fn confirm_changed_key(&self, changed: ChangedKey) -> BoxFuture<'static, bool> {
        let (reply, rx) = oneshot::channel();
        let sent =
            self.tx
                .unbounded_send(Question::HostKeyChanged(self.hop.clone(), changed, reply));
        let asking = Asking::new(&self.in_prompt);
        Box::pin(async move {
            let _asking = asking;
            sent.is_ok() && rx.await.unwrap_or(false)
        })
    }
}

/// Answers russh's questions with the page's [`Ask`], one at a time.
fn answer_questions(ask: Rc<dyn Ask>, mut rx: mpsc::UnboundedReceiver<Question>) {
    wasm_bindgen_futures::spawn_local(async move {
        while let Some(q) = rx.next().await {
            match q {
                Question::HostKey(hop, status, reply) => {
                    let _ = reply.send(ask.host_key(&hop, status).await);
                }
                Question::HostKeyChanged(hop, changed, reply) => {
                    let _ = reply.send(ask.host_key_changed(&hop, changed).await);
                }
                Question::Keyboard {
                    hop,
                    name,
                    instructions,
                    prompts,
                    reply,
                } => {
                    let a = ask
                        .keyboard_interactive(&hop, name, instructions, prompts)
                        .await;
                    let _ = reply.send(a);
                }
            }
        }
    });
}

/// `fut`, or `None` after `ms` milliseconds spent outside questions.
async fn deadline<T>(fut: impl Future<Output = T>, ms: u32, in_prompt: &AtomicUsize) -> Option<T> {
    let clock = async {
        let mut left = i64::from(ms);
        while left > 0 {
            sleep_ms(TICK_MS).await;
            if in_prompt.load(Ordering::SeqCst) == 0 {
                left -= i64::from(TICK_MS);
            }
        }
    };
    match select(Box::pin(fut), Box::pin(clock)).await {
        Either::Left((v, _)) => Some(v),
        Either::Right(_) => None,
    }
}

// ----- SSH -----

#[derive(Clone, Debug)]
enum Decision {
    Trusted,
    NewlyTrusted(KnownHostEntry),
    Mismatch { expected: String, got: String },
    Rejected,
}

#[derive(Default)]
struct Shared {
    decision: Mutex<Option<Decision>>,
    ended: Mutex<Option<String>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub(crate) struct Handler {
    host: String,
    port: u16,
    known_hosts: Vec<KnownHostEntry>,
    prompter: Arc<Bridge>,
    shared: Arc<Shared>,
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => {
                PublicKey::new(cert.public_key().clone(), "")
            }
        };
        let decision = match check(&self.known_hosts, &self.host, self.port, &key) {
            HostKeyStatus::Trusted => Decision::Trusted,
            HostKeyStatus::Mismatch { expected, got } => {
                // Asked as the apps ask: keep the saved key (no connection)
                // or replace it and connect.
                let changed = ChangedKey {
                    host: self.host.to_lowercase(),
                    port: self.port,
                    algorithm: key.algorithm().to_string(),
                    expected: expected.clone(),
                    got: got.clone(),
                };
                if self.prompter.confirm_changed_key(changed.clone()).await {
                    Decision::NewlyTrusted(KnownHostEntry {
                        host: changed.host,
                        port: changed.port,
                        algorithm: changed.algorithm,
                        fingerprint_sha256: changed.got,
                    })
                } else {
                    Decision::Mismatch { expected, got }
                }
            }
            status @ HostKeyStatus::Unknown { .. } => {
                let HostKeyStatus::Unknown {
                    host,
                    port,
                    algorithm,
                    fingerprint,
                    ..
                } = status.clone()
                else {
                    unreachable!()
                };
                if self.prompter.confirm_host_key(status).await {
                    Decision::NewlyTrusted(KnownHostEntry {
                        host,
                        port,
                        algorithm,
                        fingerprint_sha256: fingerprint,
                    })
                } else {
                    Decision::Rejected
                }
            }
        };
        let ok = matches!(decision, Decision::Trusted | Decision::NewlyTrusted(_));
        *lock(&self.shared.decision) = Some(decision);
        Ok(ok)
    }

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        let text = match &reason {
            DisconnectReason::ReceivedDisconnect(_) => "the host closed the connection".into(),
            DisconnectReason::Error(e) => format!("the connection failed: {e}"),
        };
        lock(&self.shared.ended).get_or_insert(text);
        match reason {
            DisconnectReason::ReceivedDisconnect(_) => Ok(()),
            DisconnectReason::Error(e) => Err(e),
        }
    }
}

/// A signed-in SSH connection, holding the jump hosts it runs through.
pub(crate) struct Conn {
    pub(crate) handle: client::Handle<Handler>,
    shared: Arc<Shared>,
    _via: Vec<Rc<Conn>>,
}

impl Conn {
    pub(crate) async fn close(&self) {
        let _ = self
            .handle
            .disconnect(Disconnect::ByApplication, "", "en")
            .await;
    }
}

pub(crate) fn ssh_error(hop: &str, e: SshError) -> String {
    match e {
        SshError::HostKeyMismatch { expected, got } => format!(
            "The host key of {hop} has changed (expected {expected}, got {got}). Someone \
             may be intercepting the connection, or the host was reinstalled. OpnTerm kept \
             the saved key and did not connect; to trust the new key, connect again and \
             choose Replace saved key."
        ),
        SshError::HostKeyRejected => format!("The host key of {hop} was not trusted."),
        SshError::AuthFailed => {
            format!("{hop} refused the sign-in: check the username, password or key.")
        }
        SshError::NoCommonAlgorithm(k) => format!(
            "{hop} and OpnTerm have no {k} algorithm in common. If it is an older device, \
             edit the host and set SSH algorithms to Also older ones."
        ),
        SshError::Disconnected => format!("{hop} closed the connection."),
        SshError::Io(e) => format!("{hop}: {e}"),
    }
}

/// The username and auth for `hop`, asking when the vault has none.
async fn credentials(hop: &Hop, ask: &Rc<dyn Ask>) -> Result<(String, SshAuth), String> {
    Ok(match &hop.login {
        Login::Password { username, password } => {
            (username.clone(), SshAuth::Password(password.clone()))
        }
        Login::Key {
            username,
            pem,
            passphrase,
        } => (
            username.clone(),
            SshAuth::Key {
                pem: pem.clone(),
                passphrase: passphrase.clone(),
            },
        ),
        Login::Ask { username } => {
            let (u, p) = ask
                .login(hop.host, &hop.name, username.clone())
                .await
                .ok_or("Cancelled.")?;
            (u, SshAuth::Password(p))
        }
    })
}

/// Handshake, host key check and sign-in to `hop` over `stream`.
async fn sign_in(
    stream: Stream,
    hop: &Hop,
    known_hosts: &[KnownHostEntry],
    ask: &Rc<dyn Ask>,
    questions: &mpsc::UnboundedSender<Question>,
    via: Vec<Rc<Conn>>,
) -> Result<Conn, String> {
    let (username, auth) = credentials(hop, ask).await?;
    let mut preferred = to_preferred(&hop.policy);
    prefer_trusted_key_types(
        &mut preferred,
        &trusted_key_types(known_hosts, &hop.address, hop.port),
    );
    // russh's own keepalive timer needs tokio's clock, which the browser
    // lacks; the session sends keepalives itself.
    let config = client::Config {
        preferred,
        keepalive_interval: None,
        inactivity_timeout: None,
        ..Default::default()
    };
    let in_prompt = Arc::new(AtomicUsize::new(0));
    let prompter = Arc::new(Bridge {
        hop: hop.name.clone(),
        tx: questions.clone(),
        in_prompt: in_prompt.clone(),
    });
    let shared = Arc::new(Shared::default());
    let handler = Handler {
        host: hop.address.clone(),
        port: hop.port,
        known_hosts: known_hosts.to_vec(),
        prompter: prompter.clone(),
        shared: shared.clone(),
    };
    let work = async {
        let connected = client::connect_stream(Arc::new(config), stream, handler).await;
        let decision = lock(&shared.decision).clone();
        let mut handle = match (connected, decision) {
            (_, Some(Decision::Mismatch { expected, got })) => {
                return Err(SshError::HostKeyMismatch { expected, got });
            }
            (_, Some(Decision::Rejected)) => return Err(SshError::HostKeyRejected),
            (Err(e), _) => return Err(e.into()),
            (Ok(h), _) => h,
        };
        if let Some(Decision::NewlyTrusted(e)) = lock(&shared.decision).clone() {
            ask.trusted(e);
        }
        let ok = authenticate(&mut handle, &username, auth, &*prompter).await?;
        if !ok {
            let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            return Err(SshError::AuthFailed);
        }
        Ok(handle)
    };
    let handle = deadline(work, CONNECT_TIMEOUT_MS, &in_prompt)
        .await
        .ok_or_else(|| format!("{} did not answer in time.", hop.name))?
        .map_err(|e| ssh_error(&hop.name, e))?;
    ask.login_worked(hop.host);
    Ok(Conn {
        handle,
        shared,
        _via: via,
    })
}

/// The relay and any jump hosts: a stream to the target (raw for Telnet,
/// to be signed in to for SSH), the jump connections it runs through, and
/// why the relay closed, once it has.
async fn reach(
    net: &Net,
    plan: &ConnectPlan,
    ask: &Rc<dyn Ask>,
    questions: &mpsc::UnboundedSender<Question>,
) -> Result<(Stream, Vec<Rc<Conn>>, CloseNote), String> {
    if plan.server_only {
        return Err(SERVER_ONLY.into());
    }
    // What the relay carries: nothing else than these two.
    let speaks = match plan.protocol {
        Protocol::Ssh => RelayProtocol::Ssh,
        Protocol::Telnet => RelayProtocol::Telnet,
        _ => return Err(crate::server::POWERSHELL_OFF.into()),
    };
    let first = plan.first_hop();
    // Through jump hosts the relay carries SSH, whatever the target speaks.
    let carried = if plan.jumps.is_empty() {
        speaks
    } else {
        RelayProtocol::Ssh
    };
    let relayed = relay::open(
        &net.client,
        &net.shared,
        &first.address,
        first.port,
        carried,
    )
    .await?;
    let note = relayed.closed.clone();
    let mut stream: Stream = Box::new(relayed.stream);
    let mut hops: Vec<Rc<Conn>> = Vec::new();
    for (i, hop) in plan.jumps.iter().enumerate() {
        let conn = sign_in(stream, hop, &plan.known_hosts, ask, questions, hops.clone()).await?;
        let next = plan.jumps.get(i + 1).unwrap_or(&plan.target);
        let ch = conn
            .handle
            .channel_open_direct_tcpip(next.address.as_str(), u32::from(next.port), "127.0.0.1", 0)
            .await
            .map_err(|e| {
                format!(
                    "{} could not connect to {}: {}",
                    hop.name,
                    next.name,
                    ssh_error(&hop.name, e.into())
                )
            })?;
        stream = Box::new(ch.into_stream());
        hops = vec![Rc::new(conn)];
    }
    Ok((stream, hops, note))
}

/// Opens the host in `plan`. Events (output, then one `Closed`) go to
/// `events`; questions to `ask`.
pub async fn open(
    net: &Net,
    plan: &ConnectPlan,
    size: TermSize,
    ask: Rc<dyn Ask>,
    events: Rc<dyn Fn(Event)>,
) -> Result<Session, String> {
    let (qtx, qrx) = mpsc::unbounded();
    answer_questions(ask.clone(), qrx);
    let (stream, hops, note) = reach(net, plan, &ask, &qtx).await?;
    match plan.protocol {
        Protocol::Telnet => Ok(telnet(stream, size, hops, note, events)),
        _ => {
            let conn = sign_in(stream, &plan.target, &plan.known_hosts, &ask, &qtx, hops).await?;
            let conn = Rc::new(conn);
            keepalive(&conn, plan.target.keepalive_secs);
            shell(conn, &plan.target, plan.command(), size, note, events).await
        }
    }
}

/// Signs in to the target of `plan` (SSH only) and starts SFTP on it, for
/// the Files tab. The connection is its own, as in the apps, so the tab
/// works without a terminal open.
pub async fn open_sftp(
    net: &Net,
    plan: &ConnectPlan,
    ask: Rc<dyn Ask>,
) -> Result<SftpConn, String> {
    if plan.protocol != Protocol::Ssh {
        return Err(format!(
            "{} is a {} host. Files need SSH (SFTP).",
            plan.target.name,
            plan.protocol.label()
        ));
    }
    let (qtx, qrx) = mpsc::unbounded();
    answer_questions(ask.clone(), qrx);
    let (stream, hops, note) = reach(net, plan, &ask, &qtx).await?;
    let conn = Rc::new(sign_in(stream, &plan.target, &plan.known_hosts, &ask, &qtx, hops).await?);
    let hop = &plan.target;
    let started = async {
        let ch = conn.handle.channel_open_session().await?;
        ch.request_subsystem(true, "sftp").await?;
        Ok::<_, russh::Error>(ch)
    };
    let ch = match started.await {
        Ok(ch) => ch,
        Err(e) => {
            conn.close().await;
            return Err(ssh_error(&hop.name, e.into()));
        }
    };
    let remote = match opnterm_ssh::sftp::Remote::new(ch.into_stream()).await {
        Ok(r) => r,
        Err(e) => {
            conn.close().await;
            return Err(format!("{}: {e}", hop.name));
        }
    };
    keepalive(&conn, hop.keepalive_secs);
    Ok(SftpConn {
        remote,
        backing: Backing::Direct(conn),
        note,
        name: hop.name.clone(),
    })
}

/// The most output kept from one command.
const COMMAND_MAX_BYTES: usize = 1 << 20;
/// How long a command may run.
const COMMAND_TIMEOUT_MS: u32 = 20_000;

/// Signs in to the target of `plan` (SSH only) to run commands on it, for
/// the tmux tab: listing, renaming and ending tmux sessions. Its own
/// connection, as the Files tab's; for a host only the server connects to,
/// a session there.
pub async fn open_commands(
    net: &Net,
    plan: &ConnectPlan,
    ask: Rc<dyn Ask>,
) -> Result<CommandConn, String> {
    if plan.protocol != Protocol::Ssh {
        return Err(format!(
            "{} is a {} host. tmux sessions need SSH.",
            plan.target.name,
            plan.protocol.label()
        ));
    }
    let over = if plan.server_only {
        CommandsOver::Server(crate::server::Commands::open(net, plan, ask).await?)
    } else {
        CommandsOver::Direct(connect_ssh(net, plan, ask).await?, plan.target.name.clone())
    };
    Ok(CommandConn(over))
}

/// Signs in to the target of `plan` (SSH) on a connection of its own,
/// with keepalives.
pub(crate) async fn connect_ssh(
    net: &Net,
    plan: &ConnectPlan,
    ask: Rc<dyn Ask>,
) -> Result<Rc<Conn>, String> {
    let (qtx, qrx) = mpsc::unbounded();
    answer_questions(ask.clone(), qrx);
    let (stream, hops, _note) = reach(net, plan, &ask, &qtx).await?;
    let conn = Rc::new(sign_in(stream, &plan.target, &plan.known_hosts, &ask, &qtx, hops).await?);
    keepalive(&conn, plan.target.keepalive_secs);
    Ok(conn)
}

/// Runs one command at a time (no terminal), on an SSH connection of its
/// own or in a session on the server.
pub struct CommandConn(CommandsOver);

enum CommandsOver {
    Direct(Rc<Conn>, String),
    Server(crate::server::Commands),
}

impl CommandConn {
    /// Runs `command`; its output (stdout then stderr) and exit status.
    pub async fn run(&self, command: &str) -> Result<(String, Option<u32>), String> {
        match &self.0 {
            CommandsOver::Direct(conn, name) => run_on(conn, name, command).await,
            CommandsOver::Server(s) => s.run(command).await,
        }
    }

    /// Whether the connection is gone.
    pub fn closed(&self) -> bool {
        match &self.0 {
            CommandsOver::Direct(conn, _) => conn.handle.is_closed(),
            CommandsOver::Server(s) => s.closed(),
        }
    }

    pub async fn close(&self) {
        match &self.0 {
            CommandsOver::Direct(conn, _) => conn.close().await,
            CommandsOver::Server(s) => s.end().await,
        }
    }
}

/// Runs `command` on `conn` (host `name`); its output (stdout then stderr)
/// and exit status.
async fn run_on(conn: &Conn, name: &str, command: &str) -> Result<(String, Option<u32>), String> {
    {
        let fail = |e: russh::Error| ssh_error(name, e.into());
        let mut ch = conn.handle.channel_open_session().await.map_err(fail)?;
        ch.exec(true, command.as_bytes()).await.map_err(fail)?;
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut status = None;
        let no_prompt = AtomicUsize::new(0);
        let done = deadline(
            async {
                while let Some(msg) = ch.wait().await {
                    match msg {
                        ChannelMsg::Data { data } if out.len() < COMMAND_MAX_BYTES => {
                            out.extend_from_slice(&data)
                        }
                        ChannelMsg::ExtendedData { data, .. } if err.len() < COMMAND_MAX_BYTES => {
                            err.extend_from_slice(&data)
                        }
                        ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                        ChannelMsg::Failure => {
                            return Err(format!("{name} refused to run the command."));
                        }
                        ChannelMsg::Close => break,
                        _ => {}
                    }
                }
                Ok(())
            },
            COMMAND_TIMEOUT_MS,
            &no_prompt,
        )
        .await;
        match done {
            Some(Ok(())) => {}
            Some(Err(e)) => return Err(e),
            None => {
                let _ = ch.close().await;
                return Err(format!("{name} did not answer in time."));
            }
        }
        out.extend_from_slice(&err);
        Ok((String::from_utf8_lossy(&out).into_owned(), status))
    }
}

/// SFTP for the Files tab: on its own SSH connection from the tab (see
/// [`open_sftp`]), or on a session the server runs
/// ([`crate::server::open_sftp`]).
pub struct SftpConn {
    pub remote: opnterm_ssh::sftp::Remote,
    backing: Backing,
    note: CloseNote,
    name: String,
}

enum Backing {
    Direct(Rc<Conn>),
    /// A Files session on the server, ended when the tab closes.
    Server {
        net: Net,
        id: uuid::Uuid,
    },
}

impl SftpConn {
    pub(crate) fn on_server(
        remote: opnterm_ssh::sftp::Remote,
        net: Net,
        id: uuid::Uuid,
        note: CloseNote,
        name: String,
    ) -> SftpConn {
        SftpConn {
            remote,
            backing: Backing::Server { net, id },
            note,
            name,
        }
    }

    /// Whether the server runs it.
    pub fn on_the_server(&self) -> bool {
        matches!(self.backing, Backing::Server { .. })
    }

    /// Runs one Compress or Extract command line
    /// ([`opnterm_core::archive`]) on the host, as long as it takes, and
    /// reads how it ended. On the tab's own SSH connection it waits on the
    /// command; on a server session (whose command route stops waiting
    /// after a short time and returns only stdout) it starts it in the
    /// background and asks about it every 2 seconds, for up to an hour.
    pub async fn archive(&self, command: &str) -> opnterm_core::archive::Outcome {
        use opnterm_core::archive::{Outcome, outcome};
        let ended = match &self.backing {
            Backing::Direct(conn) => self.archive_direct(conn, command).await,
            Backing::Server { net, id } => self.archive_on_server(net, *id, command).await,
        };
        match ended {
            Ok((status, err)) => outcome(status, &err),
            Err(e) => Outcome::Failed(e),
        }
    }

    /// Runs a short command; what it printed (on a server session only its
    /// stdout) and whether it succeeded.
    pub async fn run(&self, command: &str) -> Result<(String, bool), String> {
        match &self.backing {
            Backing::Direct(conn) => run_on(conn, &self.name, command)
                .await
                .map(|(out, status)| (out, status == Some(0))),
            Backing::Server { net, id } => {
                opnterm_sync::server_session_exec(&net.client, &net.shared, *id, command)
                    .await
                    .map(|o| (o.stdout, o.status == Some(0)))
                    .map_err(|e| e.user_message())
            }
        }
    }

    async fn archive_direct(
        &self,
        conn: &Conn,
        command: &str,
    ) -> Result<(Option<i64>, String), String> {
        let fail = |e: russh::Error| ssh_error(&self.name, e.into());
        let mut ch = conn.handle.channel_open_session().await.map_err(fail)?;
        ch.exec(true, command.as_bytes()).await.map_err(fail)?;
        let mut err = Vec::new();
        let mut status = None;
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::ExtendedData { data, .. } if err.len() < COMMAND_MAX_BYTES => {
                    err.extend_from_slice(&data)
                }
                ChannelMsg::ExitStatus { exit_status } => status = Some(i64::from(exit_status)),
                ChannelMsg::Failure => {
                    return Err(format!("{} refused to run the command.", self.name));
                }
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok((status, String::from_utf8_lossy(&err).into_owned()))
    }

    async fn archive_on_server(
        &self,
        net: &Net,
        id: uuid::Uuid,
        command: &str,
    ) -> Result<(Option<i64>, String), String> {
        use opnterm_core::archive::{background_check, background_start, read_background};
        /// Every 2 seconds, for up to an hour.
        const POLL_MS: u32 = 2_000;
        const POLLS: u32 = 1_800;
        /// Failed asks in a row before giving up.
        const MISSES: u32 = 5;
        let exec = |cmd: String| async move {
            opnterm_sync::server_session_exec(&net.client, &net.shared, id, &cmd)
                .await
                .map_err(|e| e.user_message())
        };
        let started = exec(background_start(command)).await?;
        let dir = started.stdout.trim().to_string();
        if started.status != Some(0) || !dir.starts_with('/') {
            return Err(format!("{} could not start the command.", self.name));
        }
        let mut missed = 0;
        for _ in 0..POLLS {
            crate::browser::sleep_ms(POLL_MS).await;
            if self.closed().is_some() {
                return Err("The connection closed before it finished.".into());
            }
            match exec(background_check(&dir)).await {
                Ok(o) => {
                    missed = 0;
                    if let Some(r) = read_background(&o.stdout) {
                        return r;
                    }
                }
                Err(e) => {
                    missed += 1;
                    if missed >= MISSES {
                        return Err(e);
                    }
                }
            }
        }
        Err(format!(
            "It is still running on {} after an hour; refresh later to see the result.",
            self.name
        ))
    }

    /// Why the connection is gone, once it is.
    pub fn closed(&self) -> Option<String> {
        let why = match &self.backing {
            Backing::Direct(conn) => {
                if !conn.handle.is_closed() {
                    return None;
                }
                self.note
                    .borrow()
                    .clone()
                    .or_else(|| lock(&conn.shared.ended).clone())
            }
            Backing::Server { .. } => Some(self.note.borrow().clone()?),
        };
        Some(match why {
            Some(r) => format!("Disconnected from {}: {r}.", self.name),
            None => format!("{} closed the connection.", self.name),
        })
    }

    /// Ends SFTP and the connection.
    pub async fn close(&self) {
        self.remote.close().await;
        match &self.backing {
            Backing::Direct(conn) => conn.close().await,
            Backing::Server { net, id } => {
                let _ = opnterm_sync::end_server_session(&net.client, &net.shared, *id).await;
            }
        }
    }
}

/// Sends keepalives every `secs` (0: never) while the connection is open.
fn keepalive(conn: &Rc<Conn>, secs: u32) {
    if secs == 0 {
        return;
    }
    let c = conn.clone();
    let every = secs.saturating_mul(1000);
    wasm_bindgen_futures::spawn_local(async move {
        loop {
            sleep_ms(every).await;
            if c.handle.is_closed() || c.handle.send_keepalive(true).await.is_err() {
                break;
            }
        }
    });
}

/// Starts the shell (or `command`) in a PTY and runs the session.
async fn shell(
    conn: Rc<Conn>,
    hop: &Hop,
    command: Option<String>,
    size: TermSize,
    note: CloseNote,
    events: Rc<dyn Fn(Event)>,
) -> Result<Session, String> {
    let fail = |e: russh::Error| ssh_error(&hop.name, e.into());
    let mut ch = conn.handle.channel_open_session().await.map_err(fail)?;
    // Variables first; replies come back in order (see the apps' shell).
    for (name, value) in &hop.env {
        ch.set_env(true, name.as_str(), value.as_str())
            .await
            .map_err(fail)?;
    }
    ch.request_pty(
        false,
        TERM,
        u32::from(size.cols),
        u32::from(size.rows),
        u32::from(size.px_width),
        u32::from(size.px_height),
        &[],
    )
    .await
    .map_err(fail)?;
    match &command {
        Some(c) => ch.exec(true, c.as_bytes()).await.map_err(fail)?,
        None => ch.request_shell(true).await.map_err(fail)?,
    }
    // Wait for the reply; keep output that arrives first.
    let mut early: Vec<Vec<u8>> = Vec::new();
    let no_prompt = AtomicUsize::new(0);
    let mut env_replies = 0;
    let replied = deadline(
        async {
            loop {
                match ch.wait().await {
                    Some(ChannelMsg::Success) if env_replies < hop.env.len() => env_replies += 1,
                    Some(ChannelMsg::Failure) if env_replies < hop.env.len() => {
                        early.push(opnterm_ssh::options::notice_line(
                            &opnterm_ssh::options::env_refused_notice(&hop.env[env_replies].0),
                        ));
                        env_replies += 1;
                    }
                    Some(ChannelMsg::Success) => return Ok(()),
                    Some(ChannelMsg::Failure) => {
                        return Err(format!("{} refused to start a shell.", hop.name));
                    }
                    Some(ChannelMsg::Data { data })
                    | Some(ChannelMsg::ExtendedData { data, .. }) => early.push(data.to_vec()),
                    Some(ChannelMsg::Close) | None => {
                        return Err(format!("{} closed the connection.", hop.name));
                    }
                    Some(_) => {}
                }
            }
        },
        SHELL_TIMEOUT_MS,
        &no_prompt,
    )
    .await;
    match replied {
        Some(r) => r?,
        None => return Err(format!("{} did not start a shell in time.", hop.name)),
    }
    for d in early {
        events(Event::Data(d));
    }

    let (input_tx, mut input_rx) = mpsc::unbounded::<Input>();
    let (mut read, write) = ch.split();
    let (closing_tx, closing_rx) = oneshot::channel::<()>();
    // Page -> host.
    wasm_bindgen_futures::spawn_local(async move {
        while let Some(i) = input_rx.next().await {
            match i {
                Input::Data(d) => {
                    let _ = write.data_bytes(d).await;
                }
                Input::Resize(s) => {
                    let _ = write
                        .window_change(
                            u32::from(s.cols),
                            u32::from(s.rows),
                            u32::from(s.px_width),
                            u32::from(s.px_height),
                        )
                        .await;
                }
                Input::Close => break,
            }
        }
        // Closed by the page (or every Session dropped).
        let _ = closing_tx.send(());
        let _ = write.eof().await;
        let _ = write.close().await;
    });
    // Side commands (host stats) on the same connection.
    let exec = Exec::Direct(conn.clone(), hop.name.clone());
    // Host -> page; ends the session.
    let name = hop.name.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let mut exit: Option<u32> = None;
        let mut closing = closing_rx.fuse();
        let mut by_page = false;
        loop {
            let msg = if by_page {
                match select(Box::pin(read.wait()), Box::pin(sleep_ms(CLOSE_GRACE_MS))).await {
                    Either::Left((m, _)) => m,
                    Either::Right(_) => break,
                }
            } else {
                let wait = read.wait().fuse();
                futures::pin_mut!(wait);
                futures::select! {
                    m = wait => m,
                    _ = closing => {
                        by_page = true;
                        continue;
                    }
                }
            };
            match msg {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    events(Event::Data(data.to_vec()))
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            }
        }
        let ended = lock(&conn.shared.ended).clone();
        let relay_note = note.borrow().clone();
        conn.close().await;
        let (why, reason) = match (by_page, exit) {
            (true, _) => ("Closed.".to_string(), CloseReason::RemoteClosed),
            (_, Some(0)) => (
                "The session ended.".to_string(),
                CloseReason::Exited(Some(0)),
            ),
            (_, Some(n)) => (
                format!("The session ended (exit status {n})."),
                CloseReason::Exited(Some(n as i32)),
            ),
            _ => match relay_note.or(ended) {
                Some(r) => (
                    format!("Disconnected from {name}: {r}."),
                    CloseReason::Error(r),
                ),
                None => (
                    format!("{name} closed the connection."),
                    CloseReason::RemoteClosed,
                ),
            },
        };
        events(Event::Closed(why, reason));
    });
    Ok(Session {
        input: input_tx,
        exec,
    })
}

// ----- Telnet -----

/// Runs Telnet over `stream` (straight from the relay, or a channel from
/// the last jump host, held in `hops`).
fn telnet(
    stream: Stream,
    size: TermSize,
    hops: Vec<Rc<Conn>>,
    note: CloseNote,
    events: Rc<dyn Fn(Event)>,
) -> Session {
    let neg = Rc::new(RefCell::new(opnterm_telnet::Negotiator::new(
        opnterm_telnet::TERM_TYPE,
        size,
    )));
    let (rd, mut wr) = tokio::io::split(stream);
    let (input_tx, mut input_rx) = mpsc::unbounded::<Input>();
    let (reply_tx, mut reply_rx) = mpsc::unbounded::<Vec<u8>>();
    // Page (and negotiation replies) -> host.
    let n = neg.clone();
    wasm_bindgen_futures::spawn_local(async move {
        loop {
            let out = futures::select! {
                r = reply_rx.next() => match r {
                    Some(r) => r,
                    None => break,
                },
                i = input_rx.next() => match i {
                    Some(Input::Data(d)) => n.borrow().encode_input(&d),
                    Some(Input::Resize(s)) => n.borrow_mut().resize(s),
                    Some(Input::Close) | None => break,
                },
            };
            if !out.is_empty() && (wr.write_all(&out).await.is_err() || wr.flush().await.is_err()) {
                break;
            }
        }
        let _ = wr.shutdown().await;
    });
    // Host -> page.
    wasm_bindgen_futures::spawn_local(async move {
        let mut rd = rd;
        let mut buf = vec![0u8; 8192];
        let why = loop {
            match rd.read(&mut buf).await {
                Ok(0) => break None,
                Ok(k) => {
                    let (term, reply) = neg.borrow_mut().on_bytes(&buf[..k]);
                    if !reply.is_empty() {
                        let _ = reply_tx.unbounded_send(reply);
                    }
                    if !term.is_empty() {
                        events(Event::Data(term));
                    }
                }
                Err(e) => break Some(e.to_string()),
            }
        };
        for h in &hops {
            h.close().await;
        }
        let (why, reason) = match note.borrow().clone().or(why) {
            Some(r) => (format!("Disconnected: {r}."), CloseReason::Error(r)),
            None => (
                "The connection was closed.".to_string(),
                CloseReason::RemoteClosed,
            ),
        };
        events(Event::Closed(why, reason));
    });
    Session::new(input_tx)
}
