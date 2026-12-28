// SPDX-License-Identifier: GPL-3.0-or-later
//! A terminal session: connecting (with the questions it may ask), the
//! emulator fed by the connection, and keyboard input.
//!
//! Callbacks into Kotlin arrive on Rust worker threads, never while a lock is
//! held, so Kotlin may call back into the session from inside them. The app
//! moves them to its main thread.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use bytes::Bytes;
use futures::future::BoxFuture;
use opnterm_connect::{CredentialPrompter, Target};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::model::Host;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::save_login::{SaveFor, TypedLogin};
use opnterm_core::secret::Secret;
use opnterm_core::session::{SessionEvent, SessionInput, TermSize};
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;
use opnterm_term::pump::close_reason_text;
use opnterm_term::{Key, KeyInput, TerminalModel, encode_key, paste_bytes};
use tokio::sync::{mpsc, oneshot};

use opnterm_core::tmux::{
    TMUX_MISSING_STATUS, TmuxOp, clean_tmux_name, parse_tmux_list, tmux_list_command,
    tmux_op_command, tmux_session_summary,
};

use crate::core::Core;
use crate::error::MobileError;
use crate::screen::{Screen, snapshot};

/// How a session reaches its host through the server, if it does
/// ([`Core::server_route`]).
pub(crate) type ServerRouteChoice =
    Result<Option<opnterm_state::server_route::ServerRoute>, String>;

/// A session's two halves (as `opnterm_connect::Opened` holds them).
struct Opened {
    session: opnterm_core::session::SessionHandle,
}

/// Receives what happens in a session. Implemented in Kotlin.
#[uniffi::export(with_foreign)]
pub trait SessionListener: Send + Sync {
    /// The screen changed; call [`Session::screen`] to fetch it. Not called
    /// again until the screen has been fetched.
    fn on_screen_changed(&self);
    /// The session needs an answer; reply with the matching `answer_*`
    /// method, or [`Session::cancel_prompt`].
    fn on_prompt(&self, prompt: Prompt);
    /// Signed in; the shell is open.
    fn on_connected(&self);
    /// The session ended (or never started); `reason` is ready to show.
    fn on_closed(&self, reason: String);
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PromptField {
    pub label: String,
    /// Show what is typed (`false`: a password field).
    pub echo: bool,
}

/// One answer to "Save this login for".
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SaveChoice {
    /// For [`Session::answer_credentials`]: "host", "folder" or "nothing".
    pub key: String,
    pub label: String,
    /// The one to start from.
    pub start: bool,
}

fn save_key(to: SaveFor) -> &'static str {
    match to {
        SaveFor::Host => "host",
        SaveFor::Folder => "folder",
        SaveFor::Nothing => "nothing",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Prompt {
    /// First connection to this host (or a new key type): trust the key?
    /// A non-empty `other_key_types` means the host used to show another
    /// type of key, which an attacker would do: warn, don't treat it as new.
    HostKey {
        id: u64,
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        other_key_types: Vec<String>,
    },
    /// Username and password for a host that asks every time.
    Credentials {
        id: u64,
        username: Option<String>,
        /// Where the login can be saved, in order (empty: nowhere).
        save: Vec<SaveChoice>,
    },
    /// Questions from the server (one-time codes and the like).
    KeyboardInteractive {
        id: u64,
        name: String,
        instructions: String,
        fields: Vec<PromptField>,
    },
}

/// Keys that aren't plain text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum KeyCode {
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    F {
        n: u8,
    },
    /// A character key, for Ctrl/Alt combinations (`text` is one character).
    Char {
        text: String,
    },
}

impl KeyCode {
    fn key(&self) -> Option<Key> {
        Some(match self {
            Self::Enter => Key::Enter,
            Self::Tab => Key::Tab,
            Self::Backspace => Key::Backspace,
            Self::Escape => Key::Escape,
            Self::Up => Key::Up,
            Self::Down => Key::Down,
            Self::Left => Key::Left,
            Self::Right => Key::Right,
            Self::Home => Key::Home,
            Self::End => Key::End,
            Self::PageUp => Key::PageUp,
            Self::PageDown => Key::PageDown,
            Self::Delete => Key::Delete,
            Self::Insert => Key::Insert,
            Self::F { n } if (1..=12).contains(n) => Key::F(*n),
            Self::F { .. } => return None,
            Self::Char { text } => {
                let mut chars = text.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                Key::Char(c)
            }
        })
    }
}

enum Pending {
    HostKey(oneshot::Sender<bool>),
    Credentials(oneshot::Sender<Option<(String, Secret, SaveFor)>>),
    Keyboard(oneshot::Sender<Option<Vec<Secret>>>),
}

struct State {
    model: TerminalModel,
    size: TermSize,
    input: Option<mpsc::Sender<SessionInput>>,
    /// `on_screen_changed` was sent and the screen not fetched since.
    notified: bool,
    closed: bool,
    pending: HashMap<u64, Pending>,
    next_prompt: u64,
    /// A command connection (the tmux list): where its commands run, and
    /// the runtime they run on.
    client: Option<(Commands, tokio::runtime::Handle)>,
    /// Where a terminal connected, for pasting images (#94): SFTP to the
    /// same host, its questions asked as the terminal's.
    origin: Option<Origin>,
    /// The session on the server a terminal is attached to.
    server: Option<OnServer>,
    /// The password to offer at sudo prompts (#103): the host's own sudo
    /// password, else the login one, when "Fill the sudo password" is on.
    sudo: Option<Secret>,
    /// The offer was used or dismissed for the prompt on screen.
    sudo_quiet: bool,
    /// The phone's own SSH connection of a terminal, for the host's
    /// figures (#115).
    direct: Option<(Weak<opnterm_connect::Client>, tokio::runtime::Handle)>,
    /// The host's CPU, memory and disk for the terminal's status line.
    bar: opnterm_metrics::BarPoller,
    /// The colours the screen is drawn in (#112).
    colors: Option<crate::look::TermColors>,
    /// The device's `key_rows` setting (JSON), for [`Session::key_page`].
    key_rows: Option<String>,
    /// What the host's terminal does on its own (page 3).
    behaviour: Behaviour,
    /// Follows typed lines, for the `su` prompt.
    tracker: opnterm_core::terminal_behaviour::LineTracker,
    startup_once: opnterm_core::terminal_behaviour::StartupOnce,
    /// How the session ended.
    end: EndKind,
    /// The tab was closed (or disconnected) by the user: nothing reconnects
    /// it any more.
    user_closed: bool,
    /// The tries of "Reconnect on its own" since the connection dropped.
    retry: opnterm_core::terminal_behaviour::AutoReconnect,
    /// The command this terminal runs instead of the login shell (tmux, a
    /// container's shell), for connecting again.
    command: Option<String>,
}

/// A host's terminal behaviours, from its effective settings.
#[derive(Clone, Debug, Default)]
pub(crate) struct Behaviour {
    /// "Fill sudo" is off (the default of a session without a plan is on).
    pub(crate) sudo_off: bool,
    pub(crate) su_on: bool,
    pub(crate) startup: Option<Vec<u8>>,
    pub(crate) auto_reconnect: bool,
    /// A clean exit closes the tab ("Close the tab").
    pub(crate) close_on_exit: bool,
    pub(crate) quick: Vec<opnterm_core::model::QuickAction>,
}

/// How a terminal's session ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum EndKind {
    /// Not ended.
    #[default]
    None,
    /// The shell exited with status 0 (the only end that closes a tab set
    /// to "Close the tab").
    Exited,
    /// The server closed the session, or a signal ended the shell: no exit
    /// status. The tab stays.
    Closed,
    /// The shell exited with an error code.
    Failed,
    /// The connection was lost.
    Lost,
}

/// How a session that ended for `reason` is told to the screen.
pub(crate) fn end_kind_of(reason: &opnterm_core::session::CloseReason) -> EndKind {
    use opnterm_core::session::CloseReason;
    use opnterm_state::reconnect::{SessionEnd, session_end};
    match (session_end(reason), reason) {
        (SessionEnd::Lost, _) => EndKind::Lost,
        (SessionEnd::Ended { error: true }, _) => EndKind::Failed,
        (SessionEnd::Ended { .. }, CloseReason::Exited(Some(0))) => EndKind::Exited,
        (SessionEnd::Ended { .. }, _) => EndKind::Closed,
    }
}

/// A quick action: a labelled command.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuickActionInfo {
    pub label: String,
    pub command: String,
}

/// What a host's terminal does when its connection drops or its shell
/// exits, for the screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TerminalBehaviour {
    /// "Reconnect on its own".
    pub auto_reconnect: bool,
    /// "Keep the tab (Enter reconnects)": else a clean exit closes it.
    pub keep_tab: bool,
    pub quick_actions: Vec<QuickActionInfo>,
}

/// The wait in milliseconds before automatic reconnect try `attempt` (0 is
/// the first), or `None` when the tries are used up.
#[uniffi::export]
pub fn reconnect_delay_ms(attempt: u32) -> Option<u64> {
    opnterm_core::terminal_behaviour::reconnect_delay(attempt).map(|d| d.as_millis() as u64)
}

/// The line shown when a kept tab's shell exited.
#[uniffi::export]
pub fn session_ended_keep_text() -> String {
    opnterm_core::terminal_behaviour::SESSION_ENDED_KEEP.to_string()
}

/// A terminal's session on the server, to end it when its tab closes
/// (#116).
#[derive(Clone)]
struct OnServer {
    client: Arc<opnterm_sync::ServerClient<opnterm_sync::HttpTransport>>,
    shared: opnterm_sync::SharedSession,
    id: uuid::Uuid,
    host_id: String,
    /// It runs tmux (Start in tmux): closing keeps it running.
    tmux: bool,
    core: Weak<Core>,
    handle: tokio::runtime::Handle,
}

/// Where the host's figures are asked for (#115).
enum StatsExec {
    Direct(Weak<opnterm_connect::Client>, tokio::runtime::Handle),
    Server(OnServer),
}

/// How long one run for the host's figures may take.
const STATS_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl StatsExec {
    fn run(&self, command: &str) -> Result<String, String> {
        match self {
            StatsExec::Direct(conn, handle) => {
                let client = conn.upgrade().ok_or("disconnected")?;
                handle
                    .block_on(tokio::time::timeout(
                        STATS_WAIT,
                        client.exec_output(command),
                    ))
                    .map_err(|_| "timed out".to_string())?
                    .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
                    .map_err(|e| e.to_string())
            }
            StatsExec::Server(on) => on
                .handle
                .block_on(tokio::time::timeout(
                    STATS_WAIT,
                    opnterm_sync::server_session_exec(&on.client, &on.shared, on.id, command),
                ))
                .map_err(|_| "timed out".to_string())?
                .map(|out| out.stdout)
                .map_err(|e| e.user_message()),
        }
    }
}

/// Milliseconds since the Unix epoch.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// Where a command connection's commands run.
#[derive(Clone)]
pub(crate) enum Commands {
    /// On the phone's own SSH connection.
    Direct(Arc<opnterm_connect::Client>),
    /// On a Files session the server keeps for it (a host that runs on the
    /// server); ended when the connection is.
    Server {
        client: Arc<opnterm_sync::ServerClient<opnterm_sync::HttpTransport>>,
        shared: opnterm_sync::SharedSession,
        session: uuid::Uuid,
    },
}

impl Commands {
    pub(crate) async fn close(self) {
        match self {
            Commands::Direct(client) => client.close().await,
            Commands::Server {
                client,
                shared,
                session,
            } => {
                let _ = opnterm_sync::end_server_session(&client, &shared, session).await;
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Origin {
    core: Weak<Core>,
    workspace: WorkspaceId,
    /// The host, set by [`Core`]'s connect: the target is made again at each
    /// paste, with the host keys trusted since.
    host_id: Option<String>,
    pub(crate) target: Target,
    username_hint: Option<String>,
    pub(crate) handle: tokio::runtime::Handle,
}

impl Origin {
    /// Opens SFTP on the host: from the phone, or in a Files session on the
    /// server (to end after it) for a host only the server connects to
    /// (#131). Blocking.
    pub(crate) fn open_sftp(
        &self,
        prompter: Arc<MobilePrompter>,
    ) -> Result<(opnterm_ssh::sftp::Sftp, Option<Commands>), String> {
        if !opnterm_core::hub_target::server_only(self.workspace) {
            return self
                .handle
                .block_on(opnterm_connect::open_sftp(&self.target, prompter))
                .map(|(sftp, _)| (sftp, None))
                .map_err(|e| e.to_string());
        }
        let route = match (&self.host_id, self.core.upgrade()) {
            (Some(id), Some(core)) => core.server_route_with(id, None, true)?,
            _ => None,
        };
        let mut route = route.ok_or(opnterm_core::hub_target::SERVER_ONLY)?;
        self.handle.block_on(async {
            let (running, stream) = route.files().await?;
            match opnterm_ssh::sftp::Remote::new(stream).await {
                Ok(remote) => Ok((
                    opnterm_ssh::sftp::Sftp::over(remote),
                    Some(Commands::Server {
                        client: route.client,
                        shared: route.shared,
                        session: running.id,
                    }),
                )),
                Err(e) => {
                    route.end(running.id).await;
                    Err(e.to_string())
                }
            }
        })
    }
}

/// An image to paste: its MIME type, file name (either may be empty) and
/// bytes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PastedImage {
    pub mime: String,
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(uniffi::Object)]
pub struct Session {
    state: Mutex<State>,
    listener: Arc<dyn SessionListener>,
    /// Runs on the server (server sessions), not from the phone.
    on_server: std::sync::atomic::AtomicBool,
    /// The server refused it at the session limit (#116).
    at_limit: std::sync::atomic::AtomicBool,
    /// This session, for the automatic reconnect to hold.
    me: std::sync::OnceLock<Weak<Session>>,
}

fn size(cols: u16, rows: u16) -> TermSize {
    TermSize {
        cols: cols.max(2),
        rows: rows.max(1),
        px_width: 0,
        px_height: 0,
    }
}

/// A command's stdout, stderr and exit status.
type ExecParts = (Vec<u8>, Vec<u8>, Option<u32>);

impl Session {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start(
        core: Arc<Core>,
        workspace: WorkspaceId,
        target: Target,
        username_hint: Option<String>,
        scrollback: u32,
        cols: u16,
        rows: u16,
        listener: Arc<dyn SessionListener>,
        server: (String, ServerRouteChoice),
    ) -> Arc<Session> {
        let size = size(cols, rows);
        let session = Arc::new(Session {
            state: Mutex::new(State {
                model: TerminalModel::new(size, scrollback),
                size,
                input: None,
                notified: false,
                closed: false,
                pending: HashMap::new(),
                next_prompt: 1,
                client: None,
                origin: Some(Origin {
                    core: Arc::downgrade(&core),
                    workspace,
                    host_id: None,
                    target: target.clone(),
                    username_hint: username_hint.clone(),
                    handle: core.runtime.handle().clone(),
                }),
                server: None,
                sudo: None,
                sudo_quiet: false,
                direct: None,
                bar: Default::default(),
                colors: None,
                key_rows: None,
                behaviour: Behaviour::default(),
                tracker: Default::default(),
                startup_once: Default::default(),
                end: EndKind::None,
                user_closed: false,
                retry: Default::default(),
                command: None,
            }),
            listener,
            on_server: Default::default(),
            at_limit: Default::default(),
            me: Default::default(),
        });
        let _ = session.me.set(Arc::downgrade(&session));
        let prompter = Arc::new(MobilePrompter {
            session: Arc::downgrade(&session),
            core: Arc::downgrade(&core),
            workspace,
            username_hint,
            typed: Arc::default(),
        });
        let task = session.clone();
        let weak = Arc::downgrade(&core);
        core.runtime.spawn(async move {
            task.run(target, size, prompter, server, weak).await;
        });
        session
    }

    /// Signs in to run commands on the host (no terminal): the tmux list.
    /// Questions come as for a terminal; `on_connected` once signed in.
    /// With a `route`, the commands run on the server (a Files session);
    /// the phone connects itself when the server can't, saying why if that
    /// fails too.
    pub(crate) fn start_commands(
        core: Arc<Core>,
        workspace: WorkspaceId,
        target: Target,
        username_hint: Option<String>,
        listener: Arc<dyn SessionListener>,
        route: ServerRouteChoice,
    ) -> Arc<Session> {
        let session = Self::start_idle(listener);
        let prompter = Arc::new(MobilePrompter {
            session: Arc::downgrade(&session),
            core: Arc::downgrade(&core),
            workspace,
            username_hint,
            typed: Arc::default(),
        });
        let task = session.clone();
        let handle = core.runtime.handle().clone();
        core.runtime.spawn(async move {
            let why = match route {
                Ok(None) => None,
                Err(why) => Some(why),
                Ok(Some(mut route)) => match route
                    .start(opnterm_proto::server_sessions::Kind::Files, None)
                    .await
                {
                    Ok(running) => {
                        task.on_server
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                        task.commands_ready(
                            Commands::Server {
                                client: route.client.clone(),
                                shared: route.shared.clone(),
                                session: running.id,
                            },
                            handle,
                        )
                        .await;
                        return;
                    }
                    // Files fall back to the phone, even at the limit.
                    Err(why) => why.note(),
                },
            };
            match opnterm_connect::open_client(&target, prompter).await {
                Ok((client, _)) => {
                    task.commands_ready(Commands::Direct(Arc::new(client)), handle)
                        .await;
                }
                Err(e) => task.finish(match why {
                    Some(why) => format!("{e} (it couldn\u{2019}t run on the server: {why})"),
                    None => e.to_string(),
                }),
            }
        });
        session
    }

    /// Keeps a command connection that just opened, or ends it when the
    /// session was disconnected meanwhile.
    async fn commands_ready(&self, commands: Commands, handle: tokio::runtime::Handle) {
        let kept = {
            let mut st = self.state();
            if st.closed {
                false
            } else {
                st.client = Some((commands.clone(), handle));
                true
            }
        };
        if kept {
            self.listener.on_connected();
        } else {
            commands.close().await;
        }
    }

    fn start_idle(listener: Arc<dyn SessionListener>) -> Arc<Session> {
        let size = size(2, 1);
        Arc::new(Session {
            state: Mutex::new(State {
                model: TerminalModel::new(size, 0),
                size,
                input: None,
                notified: false,
                closed: false,
                pending: HashMap::new(),
                next_prompt: 1,
                client: None,
                origin: None,
                server: None,
                sudo: None,
                sudo_quiet: false,
                direct: None,
                bar: Default::default(),
                colors: None,
                key_rows: None,
                behaviour: Behaviour::default(),
                tracker: Default::default(),
                startup_once: Default::default(),
                end: EndKind::None,
                user_closed: false,
                retry: Default::default(),
                command: None,
            }),
            listener,
            on_server: Default::default(),
            at_limit: Default::default(),
            me: Default::default(),
        })
    }

    /// Runs `command` on a command connection: its output and exit status.
    pub(crate) fn exec(&self, command: &str) -> Result<(String, Option<u32>), MobileError> {
        let (client, handle) = self
            .state()
            .client
            .clone()
            .ok_or_else(|| MobileError::Invalid("Not connected".into()))?;
        match client {
            Commands::Direct(client) => {
                let out = handle
                    .block_on(client.exec_output(command))
                    .map_err(|e| MobileError::Invalid(e.to_string()))?;
                let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                Ok((text, out.status))
            }
            Commands::Server {
                client,
                shared,
                session,
            } => {
                let out = handle
                    .block_on(opnterm_sync::server_session_exec(
                        &client, &shared, session, command,
                    ))
                    .map_err(|e| MobileError::Invalid(e.user_message()))?;
                Ok((out.stdout, out.status))
            }
        }
    }

    /// Runs `command` like [`Session::exec`] but keeps stdout and stderr
    /// apart (the server's command route has only stdout).
    pub(crate) fn exec_parts(&self, command: &str) -> Result<ExecParts, MobileError> {
        let (client, handle) = self
            .state()
            .client
            .clone()
            .ok_or_else(|| MobileError::Invalid("Not connected".into()))?;
        match client {
            Commands::Direct(client) => {
                let out = handle
                    .block_on(client.exec_output(command))
                    .map_err(|e| MobileError::Invalid(e.to_string()))?;
                Ok((out.stdout, out.stderr, out.status))
            }
            Commands::Server {
                client,
                shared,
                session,
            } => {
                let out = handle
                    .block_on(opnterm_sync::server_session_exec(
                        &client, &shared, session, command,
                    ))
                    .map_err(|e| MobileError::Invalid(e.user_message()))?;
                Ok((out.stdout.into_bytes(), Vec::new(), out.status))
            }
        }
    }

    /// Runs a Compress or Extract command (`opnterm_core::archive`): its
    /// exit status and stderr. On the server's command route, which stops
    /// waiting after 30 seconds and keeps only stdout, the command runs in
    /// the background on the host and is asked about every 2 seconds.
    pub(crate) fn exec_archive(&self, command: &str) -> Result<(Option<i64>, String), MobileError> {
        use opnterm_core::archive::{background_check, background_start, read_background};
        /// Checks for up to an hour; a few failed checks in a row are let go.
        const POLL: std::time::Duration = std::time::Duration::from_secs(2);
        const CHECKS: u32 = 1800;
        const MISSES: u32 = 5;
        let (client, handle) = self
            .state()
            .client
            .clone()
            .ok_or_else(|| MobileError::Invalid("Not connected".into()))?;
        match client {
            Commands::Direct(client) => {
                let out = handle
                    .block_on(client.exec_output(command))
                    .map_err(|e| MobileError::Invalid(e.to_string()))?;
                Ok((
                    out.status.map(i64::from),
                    String::from_utf8_lossy(&out.stderr).into_owned(),
                ))
            }
            Commands::Server {
                client,
                shared,
                session,
            } => {
                let run = |cmd: &str| {
                    handle
                        .block_on(opnterm_sync::server_session_exec(
                            &client, &shared, session, cmd,
                        ))
                        .map_err(|e| MobileError::Invalid(e.user_message()))
                };
                let started = run(&background_start(command))?;
                let dir = started
                    .stdout
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if dir.is_empty() {
                    return Err(MobileError::Invalid(
                        "The host didn't start the job (no temporary folder).".into(),
                    ));
                }
                let mut misses = 0;
                for _ in 0..CHECKS {
                    std::thread::sleep(POLL);
                    match run(&background_check(&dir)) {
                        Ok(out) => {
                            misses = 0;
                            match read_background(&out.stdout) {
                                None => continue,
                                Some(Ok(done)) => return Ok(done),
                                Some(Err(m)) => return Err(MobileError::Invalid(m)),
                            }
                        }
                        Err(e) => {
                            misses += 1;
                            if misses >= MISSES {
                                return Err(e);
                            }
                        }
                    }
                }
                Err(MobileError::Invalid(
                    "Still running on the host after an hour; OpnTerm stopped waiting. Look in the \
                     folder later."
                        .into(),
                ))
            }
        }
    }

    async fn run(
        self: Arc<Self>,
        target: Target,
        size: TermSize,
        prompter: Arc<MobilePrompter>,
        (host_id, route): (String, ServerRouteChoice),
        core: Weak<Core>,
    ) {
        use opnterm_state::server_route::{RouteError, with_note};
        // On the server, only the resolved sudo password (the host's own, else its folder's) is offered: the
        // login one stays there (#103).
        let server_sudo = match &target {
            Target::Remote { host, settings, .. } => host
                .settings
                .about
                .sudo_password
                .clone()
                .filter(|_| settings.sudo_autofill.value || settings.su_autofill.value),
            Target::Local => None,
        };
        // The server first, for a host that connects from it (it keeps
        // running while the phone sleeps); the phone itself when it can't,
        // saying why.
        let note = match route {
            Ok(None) => None,
            Err(why) => Some(why),
            Ok(Some(route)) => {
                let (client, shared) = (route.client.clone(), route.shared.clone());
                let tmux = route.command.is_some();
                match route.open(size).await {
                    Ok((id, handle)) => {
                        if let Some(core) = core.upgrade() {
                            core.note_on_server(&host_id, Some(id));
                        }
                        self.state().server = Some(OnServer {
                            client,
                            shared,
                            id,
                            host_id: host_id.clone(),
                            tmux,
                            core: core.clone(),
                            handle: tokio::runtime::Handle::current(),
                        });
                        self.on_server
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                        self.state().sudo = server_sudo;
                        self.attached(handle, size).await;
                        return;
                    }
                    // At the limit, the terminal stops and lists the
                    // sessions to end one (#116).
                    Err(RouteError::AtLimit(why)) => {
                        if let Some(core) = core.upgrade() {
                            core.note_on_server(&host_id, None);
                        }
                        self.at_limit
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                        self.finish(why);
                        return;
                    }
                    // Not from the phone either: it could lock the account.
                    Err(RouteError::SignInRefused(why)) => {
                        if let Some(core) = core.upgrade() {
                            core.note_on_server(&host_id, None);
                        }
                        self.give_up(why);
                        return;
                    }
                    Err(RouteError::Unavailable(why)) => {
                        if let Some(core) = core.upgrade() {
                            core.note_on_server(&host_id, None);
                        }
                        Some(why)
                    }
                    // Nothing to say: the phone connects by itself.
                    Err(RouteError::Direct) => {
                        if let Some(core) = core.upgrade() {
                            core.note_on_server(&host_id, None);
                        }
                        None
                    }
                }
            }
        };
        let winrm = target.is_winrm();
        let opened = match opnterm_connect::open(&target, size, prompter).await {
            Ok(o) => o,
            Err(e) => {
                // A refused sign-in on Windows is not tried again by itself.
                let stop = winrm && !opnterm_connect::worth_retrying(&e);
                // A host only the server connects to: why it did not (#131).
                let why = match (e, note) {
                    (opnterm_connect::ConnectError::ServerOnly, Some(why)) => why,
                    (e, _) if winrm => opnterm_connect::winrm_error_text(&e),
                    (e, _) => e.to_string(),
                };
                if stop {
                    self.give_up(why);
                } else {
                    self.finish(why);
                }
                return;
            }
        };
        {
            let mut st = self.state();
            st.sudo = opened.sudo_password.clone();
            st.direct = opened
                .connection
                .clone()
                .map(|c| (c, tokio::runtime::Handle::current()));
        }
        let handle = match note {
            Some(why) => with_note(
                opened.session,
                opnterm_sync::server_run::fallback_note(&why),
            ),
            None => opened.session,
        };
        self.attached(handle, size).await;
    }

    /// Runs an open session until it ends.
    async fn attached(
        self: Arc<Self>,
        session: opnterm_core::session::SessionHandle,
        size: TermSize,
    ) {
        let opened = Opened { session };
        let mut events = opened.session.events;
        {
            let mut st = self.state();
            if st.closed {
                // Disconnected while connecting.
                let _ = opened.session.input.try_send(SessionInput::Close);
                drop(st);
                self.finish("Disconnected".into());
                return;
            }
            // The view may have been resized while connecting.
            if st.size != size {
                let _ = opened.session.input.try_send(SessionInput::Resize(st.size));
            }
            st.input = Some(opened.session.input);
        }
        {
            let mut st = self.state();
            st.retry.connected();
            st.end = EndKind::None;
        }
        self.listener.on_connected();
        while let Some(event) = events.recv().await {
            match event {
                SessionEvent::Data(bytes) => self.output(&bytes),
                SessionEvent::Closed { reason } => {
                    self.state().end = end_kind_of(&reason);
                    self.finish(close_reason_text(&reason));
                    return;
                }
            }
        }
        self.finish("Connection closed".into());
    }

    fn output(&self, bytes: &[u8]) {
        let notify = {
            let mut st = self.state();
            st.model.feed(bytes);
            // Replies the emulator owes the program (cursor reports etc.).
            let replies = st.model.take_pty_writes();
            if !replies.is_empty()
                && let Some(tx) = &st.input
            {
                let _ = tx.try_send(SessionInput::Data(Bytes::from(replies)));
            }
            st.model.take_bell();
            let _ = st.model.take_clipboard();
            !std::mem::replace(&mut st.notified, true)
        };
        self.send_startup();
        if notify {
            self.listener.on_screen_changed();
        }
    }

    /// Types the startup snippet the first time a prompt shows (once per
    /// tab; a reconnect is a new tab here).
    fn send_startup(&self) {
        let bytes = {
            let mut st = self.state();
            if st.closed || st.input.is_none() {
                return;
            }
            let line = st.model.cursor_line();
            let has = st.behaviour.startup.is_some();
            if !st.startup_once.due(has, &line) {
                return;
            }
            st.behaviour.startup.take()
        };
        if let Some(b) = bytes {
            self.send(b);
        }
    }

    /// Ends as [`Self::finish`], with no more tries: another would need the
    /// user.
    fn give_up(&self, reason: String) {
        self.state().retry = Default::default();
        self.finish(reason);
    }

    fn finish(&self, reason: String) {
        let (pending, retry) = {
            let mut st = self.state();
            st.closed = true;
            st.input = None;
            let pending = std::mem::take(&mut st.pending);
            // "Reconnect on its own": a dropped connection, and a try that
            // failed before a shell opened, are tried again (a first
            // connection that fails is not: its cause needs the user).
            let lost = !st.user_closed
                && st.behaviour.auto_reconnect
                && !self.at_limit.load(std::sync::atomic::Ordering::Relaxed)
                && (st.end == EndKind::Lost || (st.retry.active() && st.end == EndKind::None));
            let retry = if lost {
                st.end = EndKind::Lost;
                st.retry.next_try()
            } else {
                None
            };
            (pending, retry)
        };
        drop(pending); // unanswered questions are cancelled
        match retry {
            Some((n, wait)) => {
                self.listener
                    .on_closed(format!("{reason}. Reconnecting by itself (try {n})"));
                self.schedule_reconnect(wait);
            }
            None => self.listener.on_closed(reason),
        }
    }

    /// Connects this session again after `wait`, in the same view (the
    /// scrollback stays), unless the tab was closed meanwhile.
    fn schedule_reconnect(&self, wait: std::time::Duration) {
        let Some(me) = self.me.get().and_then(Weak::upgrade) else {
            return;
        };
        let Some(handle) = self.state().origin.as_ref().map(|o| o.handle.clone()) else {
            return;
        };
        handle.spawn(async move {
            tokio::time::sleep(wait).await;
            me.reconnect().await;
        });
    }

    /// One automatic try: what the host's settings say now (a changed
    /// password counts), opened into this session's own screen.
    async fn reconnect(self: Arc<Self>) {
        let (origin, command, size) = {
            let mut st = self.state();
            if st.user_closed {
                return;
            }
            let Some(origin) = st.origin.clone() else {
                return;
            };
            st.closed = false;
            st.end = EndKind::None;
            (origin, st.command.clone(), st.size)
        };
        let Some(core) = origin.core.upgrade() else {
            self.finish("The app is closing".into());
            return;
        };
        let host_id = origin.host_id.clone().unwrap_or_default();
        let (target, username_hint) = match core.target(&host_id, command.clone()) {
            Ok((target, hint, _, _)) => (target, hint),
            Err(_) => (origin.target.clone(), origin.username_hint.clone()),
        };
        let route = core.server_route(&host_id, command);
        let prompter = Arc::new(MobilePrompter {
            session: Arc::downgrade(&self),
            core: origin.core.clone(),
            workspace: origin.workspace,
            username_hint,
            typed: Arc::default(),
        });
        let weak = origin.core.clone();
        self.run(target, size, prompter, (host_id, route), weak)
            .await;
    }

    pub(crate) fn send_bytes(&self, bytes: Vec<u8>) {
        self.send(bytes);
    }

    fn send(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let mut st = self.state();
        st.model.scroll_to_bottom();
        if let Some(tx) = &st.input {
            let _ = tx.try_send(SessionInput::Data(Bytes::from(bytes)));
        }
    }

    /// Registers a question and tells Kotlin about it.
    fn ask<T>(
        &self,
        wrap: impl FnOnce(oneshot::Sender<T>) -> Pending,
        prompt: impl FnOnce(u64) -> Prompt,
    ) -> oneshot::Receiver<T> {
        let (tx, rx) = oneshot::channel();
        let id = {
            let mut st = self.state();
            let id = st.next_prompt;
            st.next_prompt += 1;
            st.pending.insert(id, wrap(tx));
            id
        };
        self.listener.on_prompt(prompt(id));
        rx
    }

    fn take_pending(&self, id: u64) -> Option<Pending> {
        self.state().pending.remove(&id)
    }
}

#[uniffi::export]
impl Session {
    /// The current screen. Re-arms `on_screen_changed`.
    pub fn screen(&self) -> Screen {
        let mut st = self.state();
        st.notified = false;
        snapshot(&st.model, st.colors.as_ref())
    }

    /// The colours to draw this terminal in: the app's theme, or its
    /// host's own (#112). Takes effect with the next screen.
    pub fn set_colors(&self, colors: crate::look::TermColors) {
        let mut st = self.state();
        st.colors = Some(colors);
        st.notified = false;
    }

    /// A sudo password prompt is on the cursor line and the host's sudo
    /// password can fill it (#103).
    pub fn sudo_offer(&self) -> bool {
        let mut st = self.state();
        if st.sudo.is_none() || st.closed {
            return false;
        }
        let line = st.model.cursor_line();
        let prompt = (!st.behaviour.sudo_off && opnterm_term::sudo::is_sudo_prompt(&line))
            || (st.behaviour.su_on && opnterm_term::sudo::is_su_prompt(&line, st.tracker.last()));
        if !prompt {
            st.sudo_quiet = false;
        }
        prompt && !st.sudo_quiet
    }

    /// How the session ended (`None` while it runs).
    pub fn end_kind(&self) -> EndKind {
        self.state().end
    }

    /// What the host's terminal does on its own, and its quick actions.
    pub fn terminal_behaviour(&self) -> TerminalBehaviour {
        let st = self.state();
        TerminalBehaviour {
            auto_reconnect: st.behaviour.auto_reconnect,
            keep_tab: !st.behaviour.close_on_exit,
            quick_actions: st
                .behaviour
                .quick
                .iter()
                .map(|q| QuickActionInfo {
                    label: q.label.clone(),
                    command: q.command.clone(),
                })
                .collect(),
        }
    }

    /// Types a quick action's command and Enter.
    pub fn run_quick_action(&self, command: String) {
        self.send_text(command);
        self.send_key(KeyCode::Enter, false, false, false);
    }

    /// Types the sudo password and Enter into the prompt.
    pub fn fill_sudo(&self) {
        let bytes = {
            let mut st = self.state();
            let Some(pw) = &st.sudo else { return };
            let mut b = pw.expose().as_bytes().to_vec();
            b.push(b'\r');
            st.sudo_quiet = true;
            b
        };
        self.send(bytes);
    }

    /// The keys of one page of the extra-key row. `Fill sudo` leads the
    /// main page while [`Self::sudo_offer`] is true; the device's own
    /// choice of keys ([`Self::set_key_rows`]) applies to the rest.
    pub fn key_page(&self, page: crate::key_row::KeyPage) -> Vec<crate::key_row::KeyDef> {
        let offer = self.sudo_offer();
        let rows = self.state().key_rows.clone();
        page.keys(offer, rows.as_deref())
    }

    /// The device's `key_rows` setting (JSON; `None`: the default keys),
    /// which Kotlin keeps with the device's other preferences.
    pub fn set_key_rows(&self, rows: Option<String>) {
        self.state().key_rows = rows;
    }

    /// Presses a key of the extra-key row. `Modifier`, `Paste` and `Find`
    /// are the screen's (it holds the Ctrl/Alt latch, reads the clipboard
    /// and draws find), so they send nothing here.
    pub fn press(&self, action: crate::key_row::KeyAction) {
        use crate::key_row::{KeyAction, key_code};
        match action {
            KeyAction::Text { text } => self.send_text(text),
            KeyAction::Key { name } => {
                if let Some(key) = key_code(&name) {
                    self.send_key(key, false, false, false);
                }
            }
            KeyAction::FillSudo => self.fill_sudo(),
            KeyAction::TmuxPrefix { then } => {
                let mut bytes = vec![0x02];
                bytes.extend_from_slice(then.as_bytes());
                self.send(bytes);
            }
            KeyAction::Modifier { .. } | KeyAction::Paste | KeyAction::Find => {}
        }
    }

    /// Hides the offer for the prompt on screen.
    pub fn dismiss_sudo(&self) {
        self.state().sudo_quiet = true;
    }

    /// The host's CPU, memory and root disk for the terminal's status line
    /// ("CPU 12%  MEM 41%  Disk / 62%"), asking the host when due (every
    /// 3 s) over the terminal's own connection or its session on the
    /// server (#115). `None` until known, for a host that gives none, or
    /// after three failures. Blocking: call it off the main thread, while
    /// the terminal is on screen.
    pub fn host_stats(&self) -> Option<String> {
        let label = |st: &State| st.bar.shown().and_then(|s| s.label());
        let exec = {
            let mut st = self.state();
            if st.closed || st.input.is_none() {
                return None;
            }
            let exec = match (&st.server, &st.direct) {
                (Some(on), _) => StatsExec::Server(on.clone()),
                (None, Some((conn, handle))) => StatsExec::Direct(conn.clone(), handle.clone()),
                (None, None) => return None,
            };
            if !st.bar.start(now_ms()) {
                return label(&st);
            }
            exec
        };
        let out = exec.run(opnterm_metrics::BAR_COMMAND);
        let mut st = self.state();
        st.bar.done(now_ms(), out.as_deref().map_err(|_| ()));
        label(&st)
    }

    /// Text from the keyboard (IME). A newline is sent as Enter.
    /// The session runs on the server (server sessions): it keeps going
    /// while the phone sleeps, and connecting again attaches to it.
    /// It closed because the server runs as many sessions as allowed:
    /// the terminal lists them to end one ([`Core::server_sessions_for`]).
    pub fn at_limit(&self) -> bool {
        self.at_limit.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn on_server(&self) -> bool {
        self.on_server.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn send_text(&self, text: String) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        self.state().tracker.text(&text);
        self.send(text.into_bytes());
    }

    /// A special key, or a character with Ctrl/Alt.
    pub fn send_key(&self, key: KeyCode, ctrl: bool, alt: bool, shift: bool) {
        match key {
            KeyCode::Enter => self.state().tracker.enter(),
            KeyCode::Backspace => self.state().tracker.backspace(),
            _ => {}
        }
        let Some(key) = key.key() else {
            return;
        };
        let mode = self.state().model.mode();
        let input = KeyInput {
            key,
            ctrl,
            alt,
            shift,
            cmd: false,
        };
        if let Some(bytes) = encode_key(&input, mode, true) {
            self.send(bytes);
        }
    }

    /// Pasted text (bracketed when the program asked for it).
    pub fn paste(&self, text: String) {
        let mode = self.state().model.mode();
        self.send(paste_bytes(&text, mode));
    }

    /// The view's size in cells changed.
    pub fn resize(&self, cols: u16, rows: u16) {
        let new = size(cols, rows);
        let mut st = self.state();
        if st.size == new {
            return;
        }
        st.size = new;
        st.model.resize(new);
        if let Some(tx) = &st.input {
            let _ = tx.try_send(SessionInput::Resize(new));
        }
        drop(st);
        self.listener.on_screen_changed();
    }

    /// Scrolls the view back (positive) or forward (negative) by lines.
    pub fn scroll(&self, lines: i32) {
        self.state().model.scroll(lines);
    }

    /// The whole scrollback and screen as text (for copy and share).
    pub fn all_text(&self) -> String {
        self.state().model.all_text()
    }

    pub fn is_connected(&self) -> bool {
        let st = self.state();
        st.input.is_some() && !st.closed
    }

    pub fn answer_host_key(&self, id: u64, trust: bool) {
        if let Some(Pending::HostKey(tx)) = self.take_pending(id) {
            let _ = tx.send(trust);
        }
    }

    /// `save`: the key of a [`SaveChoice`]; the login is saved once it has
    /// signed in.
    pub fn answer_credentials(&self, id: u64, username: String, password: String, save: String) {
        if let Some(Pending::Credentials(tx)) = self.take_pending(id) {
            let save = [SaveFor::Host, SaveFor::Folder]
                .into_iter()
                .find(|s| save_key(*s) == save)
                .unwrap_or_default();
            let _ = tx.send(Some((
                username.trim().to_string(),
                Secret::from(password),
                save,
            )));
        }
    }

    pub fn answer_keyboard_interactive(&self, id: u64, answers: Vec<String>) {
        if let Some(Pending::Keyboard(tx)) = self.take_pending(id) {
            let _ = tx.send(Some(answers.into_iter().map(Secret::from).collect()));
        }
    }

    /// Declines a question (the connection attempt is cancelled).
    pub fn cancel_prompt(&self, id: u64) {
        drop(self.take_pending(id));
    }

    /// The session on the server runs tmux (Start in tmux): closing its
    /// tab keeps it running when the setting ends sessions (#116).
    pub fn runs_tmux_on_server(&self) -> bool {
        self.state().server.as_ref().is_some_and(|s| s.tmux)
    }

    /// Ends the session on the server too (a closed tab whose setting, or
    /// choice, ends it), besides [`Self::disconnect`]. Nothing for a
    /// session that doesn't run on the server.
    pub fn end_on_server(&self) {
        let server = self.state().server.take();
        self.disconnect();
        let Some(s) = server else { return };
        if let Some(core) = s.core.upgrade() {
            core.note_on_server(&s.host_id, None);
        }
        s.handle.spawn(async move {
            let _ = opnterm_sync::end_server_session(&s.client, &s.shared, s.id).await;
        });
    }

    /// Ends the session (or the connection attempt). One on the server
    /// keeps running there, to attach to again.
    pub fn disconnect(&self) {
        let (input, pending, client) = {
            let mut st = self.state();
            st.closed = true;
            st.user_closed = true;
            (
                st.input.take(),
                std::mem::take(&mut st.pending),
                st.client.take(),
            )
        };
        drop(pending);
        if let Some(tx) = input {
            let _ = tx.try_send(SessionInput::Close);
        }
        if let Some((commands, handle)) = client {
            handle.spawn(commands.close());
        }
    }
}

/// One tmux session on a host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TmuxInfo {
    /// tmux's id (`$1`), for rename and end.
    pub id: String,
    pub name: String,
    /// "2 windows · attached".
    pub summary: String,
    /// The windows' names.
    pub windows: Vec<String>,
}

/// What the host's tmux shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TmuxListing {
    /// tmux is not installed there.
    NoTmux,
    Sessions {
        list: Vec<TmuxInfo>,
    },
}

impl Session {
    /// The host this terminal is for, so a paste connects with what is
    /// known about it then.
    /// Sets what the host's terminal does on its own.
    pub(crate) fn set_behaviour(&self, b: Behaviour) {
        self.state().behaviour = b;
    }

    /// The command this terminal runs instead of the login shell.
    pub(crate) fn set_command(&self, command: String) {
        self.state().command = Some(command);
    }

    pub(crate) fn set_host(&self, host_id: &str) {
        if let Some(o) = self.state().origin.as_mut() {
            o.host_id = Some(host_id.to_string());
        }
    }
}

/// Pasting images into a terminal (#94). Blocking: call it off the main
/// thread.
#[uniffi::export]
impl Session {
    /// Copies `images` to the host over SFTP (into `folder`, blank: the
    /// default) and types their paths at the cursor; returns the note to
    /// show ("Image pasted as …"). Questions (a password asked every time)
    /// come as the terminal's.
    pub fn paste_images(
        self: Arc<Self>,
        images: Vec<PastedImage>,
        folder: String,
    ) -> Result<String, MobileError> {
        use opnterm_core::paste;
        let list: Vec<(&'static str, Vec<u8>)> = images
            .into_iter()
            .filter_map(|i| {
                let name = (!i.name.is_empty()).then_some(i.name.as_str());
                Some((paste::extension(&i.mime, name)?, i.bytes))
            })
            .collect();
        if list.is_empty() {
            return Err(MobileError::Invalid(
                "That isn't an image OpnTerm can paste (PNG, JPEG, GIF or WebP).".into(),
            ));
        }
        let (origin, prompter) = self.sftp_origin(
            "Connect first: the image is copied to the host.",
            "Pasting images needs SSH: the image is copied to the host over SFTP.",
        )?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let fail = |e: String| MobileError::Invalid(format!("The image wasn't pasted: {e}"));
        let (sftp, on_server) = origin.open_sftp(prompter).map_err(fail)?;
        let paths = origin.handle.block_on(async {
            let refs: Vec<(&str, &[u8])> = list.iter().map(|(e, b)| (*e, b.as_slice())).collect();
            let r = sftp.paste_images(&folder, &refs, now).await;
            sftp.close().await;
            if let Some(s) = on_server {
                s.close().await;
            }
            r.map_err(|e| fail(e.to_string()))
        })?;
        self.send_bytes(paste::typed(&paths).into_bytes());
        Ok(paste::pasted_note(&paths))
    }
}

/// The tmux list of a command connection ([`Core::open_tmux`]). Blocking:
/// call them off the main thread.
#[uniffi::export]
impl Session {
    /// Adds `public_key` to the signed-in user's `authorized_keys` on this
    /// session's host (no terminal; open it with `Core::open_tmux`). Safe to
    /// repeat: a key already there is left alone. Carries only the public
    /// key. Call off the main thread.
    pub fn install_public_key(
        &self,
        public_key: String,
    ) -> Result<crate::keys::InstallOutcome, MobileError> {
        let (stdout, stderr, status) =
            self.exec_parts(&opnterm_core::credentials::install_command(&public_key))?;
        crate::keys::install_result(status, stdout, stderr)
    }

    pub fn tmux_sessions(&self) -> Result<TmuxListing, MobileError> {
        let (text, status) = self.exec(&tmux_list_command())?;
        if status == Some(TMUX_MISSING_STATUS) {
            return Ok(TmuxListing::NoTmux);
        }
        Ok(TmuxListing::Sessions {
            list: parse_tmux_list(&text)
                .iter()
                .map(|s| TmuxInfo {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    summary: tmux_session_summary(s),
                    windows: s.windows.iter().map(|w| w.name.clone()).collect(),
                })
                .collect(),
        })
    }

    pub fn tmux_rename(&self, id: String, name: String) -> Result<(), MobileError> {
        let name =
            clean_tmux_name(&name).ok_or_else(|| MobileError::Invalid("Type a name".into()))?;
        self.tmux_op(TmuxOp::RenameSession { id, name })
    }

    pub fn tmux_end(&self, id: String) -> Result<(), MobileError> {
        self.tmux_op(TmuxOp::KillSession(id))
    }
}

impl Session {
    fn tmux_op(&self, op: TmuxOp) -> Result<(), MobileError> {
        match self.exec(&tmux_op_command(&op))? {
            (_, Some(0) | None) => Ok(()),
            // The server gives only standard output, so the text may be
            // empty.
            (text, status) if text.trim().is_empty() => Err(MobileError::Invalid(format!(
                "tmux failed (exit status {})",
                status.unwrap_or_default()
            ))),
            (text, _) => Err(MobileError::Invalid(text.trim().to_string())),
        }
    }
}

/// Answers nothing (Test connection, #103): an unknown host key is not
/// trusted, and no password is asked.
pub(crate) struct NoAsk;

impl Prompter for NoAsk {
    fn keyboard_interactive(
        &self,
        _name: String,
        _instructions: String,
        _prompts: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        Box::pin(async { None })
    }

    fn confirm_host_key(&self, _status: HostKeyStatus) -> BoxFuture<'static, bool> {
        Box::pin(async { false })
    }
}

impl CredentialPrompter for NoAsk {
    fn ask_credentials(
        &self,
        _host: &Host,
        _username_hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }
}

/// Why a test failed, in words; a question it would have asked says so.
pub(crate) fn test_error_text(e: &opnterm_connect::ConnectError, winrm: bool) -> String {
    use opnterm_connect::ConnectError;
    use opnterm_ssh::client::SshError;
    match e {
        ConnectError::Ssh(_) if winrm => opnterm_connect::winrm_error_text(e),
        ConnectError::Ssh(SshError::HostKeyRejected) => {
            "Its host key isn't trusted yet: connect once to check and trust it, then test.".into()
        }
        ConnectError::Cancelled => {
            "It asks for a password that isn't saved: connecting asks for it.".into()
        }
        ConnectError::Jump { host, error } => format!("{host}: {}", test_error_text(error, false)),
        other => other.to_string(),
    }
}

/// Turns the connection's questions into [`Prompt`]s.
pub(crate) struct MobilePrompter {
    session: Weak<Session>,
    core: Weak<Core>,
    /// Where the host is: its known host keys are saved there.
    workspace: WorkspaceId,
    username_hint: Option<String>,
    /// A login typed and to be saved, until it is known to work.
    typed: Arc<Mutex<Option<TypedLogin>>>,
}

impl Prompter for MobilePrompter {
    fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        let Some(session) = self.session.upgrade() else {
            return Box::pin(async { None });
        };
        let rx = session.ask(Pending::Keyboard, |id| Prompt::KeyboardInteractive {
            id,
            name,
            instructions,
            fields: prompts
                .into_iter()
                .map(|(label, echo)| PromptField { label, echo })
                .collect(),
        });
        Box::pin(async move { rx.await.ok().flatten() })
    }

    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool> {
        let HostKeyStatus::Unknown {
            host,
            port,
            algorithm,
            fingerprint,
            other_key_types,
        } = status
        else {
            return Box::pin(async { false });
        };
        let Some(session) = self.session.upgrade() else {
            return Box::pin(async { false });
        };
        let rx = session.ask(Pending::HostKey, |id| Prompt::HostKey {
            id,
            host,
            port,
            algorithm,
            fingerprint,
            other_key_types,
        });
        Box::pin(async move { rx.await.unwrap_or(false) })
    }

    fn host_key_verified(&self, entry: &KnownHostEntry) {
        // Saved as soon as the server proved it holds the key, even if
        // signing in then fails, so the question isn't asked again.
        if let Some(core) = self.core.upgrade() {
            core.save_known_host(self.workspace, entry);
        }
    }
}

impl CredentialPrompter for MobilePrompter {
    fn ask_credentials(
        &self,
        host: &Host,
        username_hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        let id = host.id;
        let offer = self
            .core
            .upgrade()
            .and_then(|c| c.data().offer_to_save_login(id));
        let save = offer.map_or_else(Vec::new, |o| {
            o.choices()
                .into_iter()
                .map(|(to, label)| SaveChoice {
                    key: save_key(to).into(),
                    label,
                    start: to == o.start,
                })
                .collect()
        });
        let Some(session) = self.session.upgrade() else {
            return Box::pin(async { None });
        };
        let username = username_hint.or_else(|| self.username_hint.clone());
        let rx = session.ask(Pending::Credentials, |id| Prompt::Credentials {
            id,
            username,
            save,
        });
        let typed = self.typed.clone();
        Box::pin(async move {
            let (username, password, save) = rx.await.ok().flatten()?;
            if let Ok(mut t) = typed.lock() {
                *t = (save != SaveFor::Nothing).then(|| TypedLogin {
                    host: id,
                    save,
                    username: username.clone(),
                    password: password.clone(),
                });
            }
            Some((username, password))
        })
    }

    fn login_worked(&self, host: HostId) {
        let typed = self.typed.lock().ok().and_then(|mut t| t.take());
        if let (Some(t), Some(core)) = (typed.filter(|t| t.host == host), self.core.upgrade())
            && !matches!(core.data().save_typed_login(&t), Ok(true))
        {
            eprintln!("OpnTerm: a login that worked was not saved");
        }
    }
}

impl Session {
    /// The host this SSH session is on, made again with the host keys
    /// trusted since, for a second connection (SFTP) that asks its questions
    /// as the terminal's.
    pub(crate) fn sftp_origin(
        self: &Arc<Self>,
        not_connected: &str,
        not_ssh: &str,
    ) -> Result<(Origin, Arc<MobilePrompter>), MobileError> {
        let origin = {
            let st = self.state();
            if st.closed || st.input.is_none() {
                return Err(MobileError::Invalid(not_connected.into()));
            }
            st.origin.clone()
        }
        .ok_or_else(|| MobileError::Invalid(not_ssh.into()))?;
        let fresh = match (&origin.host_id, origin.core.upgrade()) {
            (Some(id), Some(core)) => Some(core.target(id, None)?.0),
            _ => None,
        };
        let origin = Origin {
            target: fresh.unwrap_or(origin.target.clone()),
            ..origin
        };
        if !matches!(&origin.target, Target::Remote { host, .. } if host.protocol == opnterm_core::model::Protocol::Ssh)
        {
            return Err(MobileError::Invalid(not_ssh.into()));
        }
        let prompter = Arc::new(MobilePrompter {
            session: Arc::downgrade(self),
            core: origin.core.clone(),
            workspace: origin.workspace,
            username_hint: origin.username_hint.clone(),
            typed: Arc::default(),
        });
        Ok((origin, prompter))
    }
}

/// What closing a tab that runs on the server does (#116), from Settings >
/// Terminal > "When I close a server tab".
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ServerCloseAction {
    /// End the session there ([`Session::end_on_server`]).
    End,
    /// Keep it running ([`Session::disconnect`]).
    Keep,
    /// Keep it, though the setting ends sessions: it runs tmux. Say so
    /// ([`ServerCloseTexts::kept_tmux`]), offering to end it.
    KeepTmux,
    /// Ask ([`ServerCloseTexts::ask_title`]), with "Don't ask again".
    Ask,
}

/// The words for closing a server tab, the same as on the desktop and the
/// web page.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerCloseTexts {
    pub ask_title: String,
    pub ask_body: String,
    pub kept_tmux: String,
}

/// The setting's choices: `(key, label)`, in order; the first is the
/// default.
#[uniffi::export]
pub fn server_close_choices() -> Vec<Vec<String>> {
    opnterm_sync::server_tabs::CloseServerTab::ALL
        .into_iter()
        .map(|c| vec![c.key().to_string(), c.label().to_string()])
        .collect()
}

/// What closing a tab does, for `setting` (a key from
/// [`server_close_choices`]; unknown: the default) and a session that
/// runs tmux or not.
#[uniffi::export]
pub fn server_close_action(setting: String, tmux: bool) -> ServerCloseAction {
    use opnterm_sync::server_tabs::{CloseServerTab, OnClose, on_close};
    match on_close(CloseServerTab::from_key(&setting), tmux) {
        OnClose::End => ServerCloseAction::End,
        OnClose::Keep => ServerCloseAction::Keep,
        OnClose::KeepTmux => ServerCloseAction::KeepTmux,
        OnClose::Ask => ServerCloseAction::Ask,
    }
}

#[uniffi::export]
pub fn server_close_texts(host: String) -> ServerCloseTexts {
    let (ask_title, ask_body) = opnterm_sync::server_tabs::ask_text(&host);
    ServerCloseTexts {
        ask_title,
        ask_body,
        kept_tmux: opnterm_sync::server_tabs::kept_tmux_text(&host),
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    struct Listener(Mutex<Sender<String>>);

    impl SessionListener for Listener {
        fn on_screen_changed(&self) {}
        fn on_prompt(&self, _: Prompt) {}
        fn on_connected(&self) {}
        fn on_closed(&self, reason: String) {
            let _ = self.0.lock().unwrap().send(reason);
        }
    }

    /// A session to a port nobody listens on (a host that went away for
    /// good), set to "Reconnect on its own", whose first try already failed.
    fn gone() -> (tempfile::TempDir, Arc<Core>, Arc<Session>, Receiver<String>) {
        gone_with(|_| {})
    }

    /// The same with another host.
    fn gone_with(
        change: impl FnOnce(&mut crate::HostInput),
    ) -> (tempfile::TempDir, Arc<Core>, Arc<Session>, Receiver<String>) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        core.create_vault("correct horse".into()).unwrap();
        let mut host = crate::HostInput {
            id: None,
            name: "gone".into(),
            address: "127.0.0.1".into(),
            port: Some(1),
            protocol: "ssh".into(),
            username: "u".into(),
            password: Some("p".into()),
            network: crate::NetworkChoice::Inherit,
            workspace_id: None,
            tmux: None,
            private_key: None,
            key_passphrase: None,
            jump_host_id: None,
            about: None,
            credential_id: None,
            sections: None,
            winrm_http: None,
        };
        change(&mut host);
        let id = core.save_host(host).unwrap();
        let (tx, rx) = channel();
        let session = core
            .clone()
            .connect(id, 80, 24, Arc::new(Listener(Mutex::new(tx))))
            .unwrap();
        // The first connection failed: a bad first connect is not retried.
        let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!first.contains("Reconnecting"), "{first}");
        assert!(rx.recv_timeout(Duration::from_millis(2500)).is_err());
        session.set_behaviour(Behaviour {
            auto_reconnect: true,
            ..Behaviour::default()
        });
        (dir, core, session, rx)
    }

    #[test]
    fn connect_failures_keep_retrying_in_the_same_session() {
        let (_dir, _core, session, rx) = gone();
        session.send_text("echo kept\n".into());
        // The connection dropped.
        session.state().end = EndKind::Lost;
        session.finish("Connection lost".into());
        let one = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(one.ends_with("Reconnecting by itself (try 1)"), "{one}");
        // 2 s later the try fails before a shell exists; the next follows
        // (4 s), and the end stays "lost".
        let two = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(two.ends_with("Reconnecting by itself (try 2)"), "{two}");
        assert_eq!(session.end_kind(), EndKind::Lost);
        // Closing the tab stops it.
        session.disconnect();
        assert!(rx.recv_timeout(Duration::from_secs(6)).is_err());
    }

    /// In place of a Windows host on HTTP that refuses every login: its port
    /// and how many it refused.
    fn refusing() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        // "NTLMSSP", type 2: no target, session security, a challenge.
        let mut challenge = b"NTLMSSP\0\x02\0\0\0".to_vec();
        challenge.extend([0; 8]);
        challenge.extend(0xE288_8235u32.to_le_bytes());
        challenge.extend([7; 8]);
        challenge.extend([0; 8]);
        // The target info: a computer and a domain name ("W"), and its end.
        challenge.extend([16, 0, 16, 0, 48, 0, 0, 0]);
        challenge.extend([1, 0, 2, 0, b'W', 0, 2, 0, 2, 0, b'W', 0, 0, 0, 0, 0]);
        let challenge = STANDARD.encode(challenge);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let refused = Arc::new(AtomicUsize::new(0));
        let count = refused.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let (challenge, count) = (challenge.clone(), count.clone());
                std::thread::spawn(move || {
                    loop {
                        let mut head = Vec::new();
                        while !head.ends_with(b"\r\n\r\n") {
                            let mut b = [0];
                            if c.read_exact(&mut b).is_err() {
                                return;
                            }
                            head.push(b[0]);
                        }
                        let head = String::from_utf8(head).unwrap().to_lowercase();
                        let value = |name: &str| {
                            let l = head.lines().find(|l| l.starts_with(name))?;
                            Some(l[name.len()..].trim().to_string())
                        };
                        let length = value("content-length:").map_or(0, |v| v.parse().unwrap());
                        let _ = c.read_exact(&mut vec![0; length]);
                        // The base64 of "NTLMSSP\0" and type 1 or 3, in lower case.
                        let token = value("authorization:").unwrap_or_default();
                        let offer = if token.contains("tlrmtvntuaab") {
                            format!("Negotiate {challenge}")
                        } else {
                            if token.contains("tlrmtvntuaad") {
                                count.fetch_add(1, Ordering::SeqCst);
                            }
                            "Negotiate".into()
                        };
                        let answer = format!(
                            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: {offer}\r\n\
                             Content-Length: 0\r\n\r\n"
                        );
                        let _ = c.write_all(answer.as_bytes());
                    }
                });
            }
        });
        (port, refused)
    }

    #[test]
    fn a_login_windows_refuses_is_not_tried_again() {
        use std::sync::atomic::Ordering;
        let (port, refused) = refusing();
        let (_dir, _core, session, rx) = gone_with(|h| {
            h.protocol = "winrm".into();
            h.winrm_http = Some(true);
            h.port = Some(port);
        });
        assert_eq!(refused.load(Ordering::SeqCst), 1);
        session.state().end = EndKind::Lost;
        session.finish("Connection lost".into());
        let one = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(one.ends_with("Reconnecting by itself (try 1)"), "{one}");
        // The password was changed meanwhile, say: more tries could lock the
        // account.
        let two = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(two.starts_with("Windows refused the sign-in."), "{two}");
        assert!(!two.contains("Reconnecting"), "{two}");
        assert!(rx.recv_timeout(Duration::from_secs(6)).is_err());
        assert_eq!(refused.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_session_set_to_show_reconnect_does_not_retry() {
        let (_dir, _core, session, rx) = gone();
        session.set_behaviour(Behaviour::default());
        session.state().end = EndKind::Lost;
        session.finish("Connection lost".into());
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            "Connection lost"
        );
        assert!(rx.recv_timeout(Duration::from_secs(3)).is_err());
    }

    #[test]
    fn only_a_clean_exit_is_exited() {
        use opnterm_core::session::CloseReason::*;
        assert_eq!(end_kind_of(&Exited(Some(0))), EndKind::Exited);
        assert_eq!(end_kind_of(&Exited(Some(2))), EndKind::Failed);
        assert_eq!(end_kind_of(&Exited(None)), EndKind::Closed);
        assert_eq!(end_kind_of(&RemoteClosed), EndKind::Closed);
        assert_eq!(end_kind_of(&Timeout), EndKind::Lost);
        assert_eq!(end_kind_of(&Error("x".into())), EndKind::Lost);
    }
}
