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
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::Host;
use opnterm_core::repo::KnownHostEntry;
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
    Credentials { id: u64, username: Option<String> },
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
    Credentials(oneshot::Sender<Option<(String, Secret)>>),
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
    /// A command connection (the tmux list): the signed-in client and the
    /// runtime its commands run on.
    client: Option<(Arc<opnterm_connect::Client>, tokio::runtime::Handle)>,
}

#[derive(uniffi::Object)]
pub struct Session {
    state: Mutex<State>,
    listener: Arc<dyn SessionListener>,
}

fn size(cols: u16, rows: u16) -> TermSize {
    TermSize {
        cols: cols.max(2),
        rows: rows.max(1),
        px_width: 0,
        px_height: 0,
    }
}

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
            }),
            listener,
        });
        let prompter = Arc::new(MobilePrompter {
            session: Arc::downgrade(&session),
            core: Arc::downgrade(&core),
            workspace,
            username_hint,
        });
        let task = session.clone();
        core.runtime.spawn(async move {
            task.run(target, size, prompter).await;
        });
        session
    }

    /// Signs in to run commands on the host (no terminal): the tmux list.
    /// Questions come as for a terminal; `on_connected` once signed in.
    pub(crate) fn start_commands(
        core: Arc<Core>,
        workspace: WorkspaceId,
        target: Target,
        username_hint: Option<String>,
        listener: Arc<dyn SessionListener>,
    ) -> Arc<Session> {
        let session = Self::start_idle(listener);
        let prompter = Arc::new(MobilePrompter {
            session: Arc::downgrade(&session),
            core: Arc::downgrade(&core),
            workspace,
            username_hint,
        });
        let task = session.clone();
        let handle = core.runtime.handle().clone();
        core.runtime.spawn(async move {
            match opnterm_connect::open_client(&target, prompter).await {
                Ok((client, _)) => {
                    let client = Arc::new(client);
                    let kept = {
                        let mut st = task.state();
                        if st.closed {
                            false
                        } else {
                            st.client = Some((client.clone(), handle));
                            true
                        }
                    };
                    if kept {
                        task.listener.on_connected();
                    } else {
                        client.close().await;
                    }
                }
                Err(e) => task.finish(e.to_string()),
            }
        });
        session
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
            }),
            listener,
        })
    }

    /// Runs `command` on a command connection: its output and exit status.
    fn exec(&self, command: &str) -> Result<(String, Option<u32>), MobileError> {
        let (client, handle) = self
            .state()
            .client
            .clone()
            .ok_or_else(|| MobileError::Invalid("Not connected".into()))?;
        let out = handle
            .block_on(client.exec_output(command))
            .map_err(|e| MobileError::Invalid(e.to_string()))?;
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        Ok((text, out.status))
    }

    async fn run(self: Arc<Self>, target: Target, size: TermSize, prompter: Arc<MobilePrompter>) {
        let opened = match opnterm_connect::open(&target, size, prompter).await {
            Ok(o) => o,
            Err(e) => {
                self.finish(e.to_string());
                return;
            }
        };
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
        self.listener.on_connected();
        while let Some(event) = events.recv().await {
            match event {
                SessionEvent::Data(bytes) => self.output(&bytes),
                SessionEvent::Closed { reason } => {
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
        if notify {
            self.listener.on_screen_changed();
        }
    }

    fn finish(&self, reason: String) {
        let pending = {
            let mut st = self.state();
            st.closed = true;
            st.input = None;
            std::mem::take(&mut st.pending)
        };
        drop(pending); // unanswered questions are cancelled
        self.listener.on_closed(reason);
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
        snapshot(&st.model)
    }

    /// Text from the keyboard (IME). A newline is sent as Enter.
    pub fn send_text(&self, text: String) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        self.send(text.into_bytes());
    }

    /// A special key, or a character with Ctrl/Alt.
    pub fn send_key(&self, key: KeyCode, ctrl: bool, alt: bool, shift: bool) {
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

    pub fn answer_credentials(&self, id: u64, username: String, password: String) {
        if let Some(Pending::Credentials(tx)) = self.take_pending(id) {
            let _ = tx.send(Some((username.trim().to_string(), Secret::from(password))));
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

    /// Ends the session (or the connection attempt).
    pub fn disconnect(&self) {
        let (input, pending, client) = {
            let mut st = self.state();
            st.closed = true;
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
        if let Some((client, handle)) = client {
            handle.spawn(async move { client.close().await });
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

/// The tmux list of a command connection ([`Core::open_tmux`]). Blocking:
/// call them off the main thread.
#[uniffi::export]
impl Session {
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
            (text, _) => Err(MobileError::Invalid(text.trim().to_string())),
        }
    }
}

/// Turns the connection's questions into [`Prompt`]s.
struct MobilePrompter {
    session: Weak<Session>,
    core: Weak<Core>,
    /// Where the host is: its known host keys are saved there.
    workspace: WorkspaceId,
    username_hint: Option<String>,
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
        _host: &Host,
        username_hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        let Some(session) = self.session.upgrade() else {
            return Box::pin(async { None });
        };
        let username = username_hint.or_else(|| self.username_hint.clone());
        let rx = session.ask(Pending::Credentials, |id| Prompt::Credentials {
            id,
            username,
        });
        Box::pin(async move { rx.await.ok().flatten() })
    }
}
