// SPDX-License-Identifier: GPL-3.0-or-later
//! Server sessions: what the server needs to connect to a host by itself,
//! and the API around the sessions it runs.
//!
//! The server has an X25519 key pair of its own (the "sessions key"),
//! published in `/v1/info` and pinned by the apps on first sign-in, like an
//! SSH host key. The apps seal the keys of the server's workspaces to it
//! ([`crate::hub`]); the server reads a [`Target`] (address, credential and
//! trusted host keys) from the workspace, in memory only. The private key is
//! kept apart from the database and its backups.
//!
//! Keys and sealing are behind the `seal` feature; the types are always
//! here.

use crate::B64;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

/// `GET /v1/server-sessions`: what this account may do here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// An admin turned server sessions on for this server.
    pub on: bool,
    /// An admin allowed this account to use server sessions.
    pub allowed: bool,
    /// The server's sessions key (X25519 public key, 32 bytes), when it has
    /// one. Check it against the pinned key before sealing anything to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<B64>,
}

/// The admin settings of server sessions (part of
/// [`crate::AdminSettings`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Policy {
    /// The server runs sessions, tunnels, checks and scheduled snippets.
    pub on: bool,
}

/// `PUT /v1/admin/users/{id}/server-sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowRequest {
    pub allowed: bool,
}

/// A host the server is to connect to, read from its workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub protocol: Protocol,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub secret: Secret,
    /// The host keys the workspace trusts for this address (and the jump hosts'
    /// for theirs). The server checks the host's key against these and
    /// never trusts a key it was not given.
    pub known_hosts: Vec<KnownKey>,
    /// The host to connect through, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<Box<Target>>,
    /// The SSH algorithms the workspace allows for this host, by their names in
    /// the app's settings (`opnterm_core::algorithms::SshAlgorithm`). Empty:
    /// the modern defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub algorithms: Vec<String>,
    /// PowerShell hosts: over HTTP instead of HTTPS.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub winrm_http: bool,
    /// PowerShell hosts: the user's Windows domain, when it has one of its
    /// own (not written with the name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Ssh,
    Telnet,
    /// PowerShell remoting.
    #[serde(rename = "winrm")]
    WinRm,
}

/// A trusted host key, as the apps keep them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownKey {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint_sha256: String,
}

/// How the server signs in. The secrets are wiped from memory when dropped.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Secret {
    /// Nothing to send (Telnet, or a host that asks for nothing).
    None,
    Password {
        password: Zeroizing<String>,
    },
    Key {
        private_key: Zeroizing<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passphrase: Option<Zeroizing<String>>,
    },
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "Secret::None",
            Self::Password { .. } => "Secret::Password(<redacted>)",
            Self::Key { .. } => "Secret::Key(<redacted>)",
        })
    }
}

/// The largest terminal the server keeps a screen for.
pub const MAX_COLS: u16 = 1000;
pub const MAX_ROWS: u16 = 500;

/// How long an attach ticket can be used, from when it was issued.
pub const TICKET_TTL_SECS: u64 = 30;

/// WebSocket close codes of an attachment (besides 1000, 1001 and the
/// relay's `CLOSE_REFUSED` for a ticket that is unknown, used or expired).
pub mod close {
    /// The session ended (its reason is the close reason and the last
    /// [`super::Notice::Ended`]).
    pub const ENDED: u16 = 4010;
    /// This viewer could not keep up and missed output: attach again.
    pub const TOO_SLOW: u16 = 4011;
    /// The sign-in that attached ended (signed out or account disabled).
    pub const SIGNED_OUT: u16 = 4012;
    /// The session has as many viewers as the server allows.
    pub const FULL: u16 = 4013;
}

/// A terminal size, in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    /// Within what the server keeps (at least 2 x 1).
    pub fn clamped(self) -> Size {
        Size {
            cols: self.cols.clamp(2, MAX_COLS),
            rows: self.rows.clamp(1, MAX_ROWS),
        }
    }
}

/// What a session runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A shell (or a command) in a terminal, kept on the server.
    Terminal,
    /// Only SFTP, for a Files tab. It ends a minute after its last viewer
    /// leaves.
    Files,
}

/// `POST /v1/server-sessions/start`: start a session on a host of a
/// workspace the server was handed (#131).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartRequest {
    /// The host's id: the server reads its address and login from the
    /// workspace, as last synced.
    pub host: Uuid,
    /// This device starts none of the host's port forwards for the session
    /// (a phone, a browser, a Files tab), so they don't keep the session
    /// from the server.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_forwards: bool,
    pub kind: Kind,
    /// The terminal size (terminals).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    /// Run this instead of the login shell (SSH terminals), e.g. to attach
    /// to a tmux session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// An approved request (#110), when an approval rule holds opening this
    /// host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<Uuid>,
}

/// How a start went. Refusals by the server itself (server sessions off,
/// too many sessions, an address it may not connect to) are API errors
/// instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum StartResponse {
    Started {
        session: Running,
    },
    /// The host showed a key that is not trusted yet: ask the person (as
    /// when connecting directly), save and sync the answer, and start
    /// again.
    HostKeyUnknown {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        /// Key types already trusted for this host: not empty is suspicious
        /// (see `opnterm_ssh::known_hosts::HostKeyStatus::Unknown`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        other_key_types: Vec<String>,
    },
    /// The host showed another key than the trusted one.
    HostKeyChanged {
        host: String,
        port: u16,
        expected: String,
        got: String,
    },
    /// Connecting or signing in failed (`message` says why, for people).
    Failed {
        message: String,
    },
    /// A Windows host refused the login. Trying again, from here or from a
    /// device, could lock the account: only when the person asks.
    SignInRefused {
        message: String,
    },
}

/// The longest script [`ScriptRequest`] takes, in bytes.
pub const SCRIPT_MAX: usize = 256 * 1024;
/// The most bytes of all its values together, with their names.
pub const SCRIPT_VALUES_MAX: usize = 64 * 1024;
/// Scripts an account may have running at once.
pub const SCRIPTS_PER_USER: usize = 32;

/// `POST /v1/server-sessions/script`: runs a script on a PowerShell host of a
/// workspace the server was handed, for the web page. The answer is one
/// [`ScriptLine`] a line, as they come, with empty lines in between so that a
/// proxy keeps it open. Closing the request stops the script.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptRequest {
    pub host: Uuid,
    /// The script, ready to run.
    pub body: String,
    /// What its `param()` block gets.
    #[serde(default)]
    pub values: std::collections::BTreeMap<String, String>,
    /// An approved request (#110), when an approval rule holds running
    /// scripts on this host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<Uuid>,
}

impl std::fmt::Debug for ScriptRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptRequest")
            .field("host", &self.host)
            .field("body", &"<redacted>")
            .field("values", &"<redacted>")
            .field("approval", &self.approval)
            .finish()
    }
}

/// One line of the answer to a [`ScriptRequest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptLine {
    /// Output.
    Out(String),
    /// It is over. Last.
    End(ScriptEnd),
    /// It never ran: what a session's start would say (a certificate to
    /// check, or why it failed). The only line.
    Refused(StartResponse),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptEnd {
    /// Its exit status.
    Status(u32),
    /// Why it stopped before its end.
    Error(String),
}

/// A session running on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Running {
    pub id: Uuid,
    /// The host's id in the encrypted vault (the app shows its name).
    pub host: Uuid,
    pub kind: Kind,
    pub protocol: Protocol,
    /// The address and port the server connected to (the host's, also
    /// behind jump hosts).
    pub address: String,
    pub port: u16,
    /// Unix seconds.
    pub started: i64,
    /// When someone last attached, left or typed, Unix seconds.
    pub active: i64,
    /// Devices attached now.
    pub viewers: u32,
    /// The terminal's title, as the host set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// `GET /v1/server-sessions/running`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningList {
    pub sessions: Vec<Running>,
    /// Sessions an account may have running at once.
    pub max_per_user: u32,
    /// A terminal nobody has attached to for this long ends, in seconds.
    pub idle_secs: u64,
    /// The same for a terminal that runs tmux (#116); 0 from a server that
    /// predates it.
    #[serde(default)]
    pub idle_tmux_secs: u64,
}

/// The server's session limits (#116), set by an admin on the server's
/// Settings (`AdminSettings::session_limits`). The environment variables
/// give the values until an admin saves others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// Sessions an account may have running at once (1 to 1000).
    pub max_per_user: u32,
    /// Sessions running on the whole server (1 to 10000).
    pub max_total: u32,
    /// A terminal nobody attached to for this many hours ends (1 to 8760).
    pub idle_hours: u32,
    /// The same for one that runs tmux (1 to 8760).
    pub idle_tmux_hours: u32,
}

impl Limits {
    pub const MAX_PER_USER: u32 = 1000;
    pub const MAX_TOTAL: u32 = 10_000;
    pub const MAX_HOURS: u32 = 24 * 365;

    /// Why these limits can't be saved, if they can't.
    pub fn check(&self) -> Result<(), &'static str> {
        if !(1..=Self::MAX_PER_USER).contains(&self.max_per_user) {
            return Err("sessions per account must be 1 to 1000");
        }
        if !(1..=Self::MAX_TOTAL).contains(&self.max_total) {
            return Err("sessions on the server must be 1 to 10000");
        }
        if !(1..=Self::MAX_HOURS).contains(&self.idle_hours)
            || !(1..=Self::MAX_HOURS).contains(&self.idle_tmux_hours)
        {
            return Err("idle times must be 1 to 8760 hours");
        }
        Ok(())
    }
}

/// What an attachment carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// The terminal: output and input as binary messages, [`Control`] and
    /// [`Notice`] as text.
    Terminal,
    /// An SFTP channel on the session's connection, as binary messages
    /// both ways.
    Sftp,
}

/// `POST /v1/server-sessions/running/{id}/ticket`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketRequest {
    pub purpose: Purpose,
    /// The viewer's terminal size (terminals): the session takes it before
    /// sending the screen, so the screen fits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
}

/// `POST /v1/server-sessions/running/{id}/exec`: runs one command on the
/// session's SSH connection, without a terminal, and waits for it (the
/// tmux browser of a host that runs on the server). Servers before 0.4.10
/// answer 404.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecRequest {
    pub command: String,
}

/// The most bytes of a command [`ExecRequest`] takes.
pub const EXEC_COMMAND_MAX: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecResponse {
    /// Its output (lossy UTF-8), at most what the server keeps.
    pub stdout: String,
    /// Its exit status, if it sent one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u32>,
}

/// A one-time ticket for `GET /v1/server-sessions/attach?ticket=`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketResponse {
    pub ticket: String,
    pub expires_in: u64,
}

impl std::fmt::Debug for TicketResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TicketResponse")
            .field("ticket", &"<redacted>")
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

/// Text messages a terminal viewer sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Control {
    /// The viewer's terminal changed size: the session follows the viewer
    /// that resized last.
    Resize { cols: u16, rows: u16 },
}

/// Text messages the server sends a terminal viewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Notice {
    /// First, before the screen: the session as it is now.
    Attached { session: Running },
    /// The session ended, why in plain words. Last. Servers before 0.7.3
    /// send only the reason.
    Ended {
        reason: String,
        /// What the shell exited with, when it did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<i32>,
        /// The server lost the connection to the host.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lost: bool,
    },
}

/// One line of the server-sessions log (metadata only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub at: i64,
    pub user: Uuid,
    pub email: String,
    pub host: Uuid,
    /// `refused`, `started`, `failed`, `ended`, `scheduled`, `snippet run`
    /// (and what older servers wrote).
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogResponse {
    pub entries: Vec<LogEntry>,
}

/// Why something could not be sealed or opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealError {
    /// Not a key, or a key that gives no shared secret.
    BadKey,
    /// Sealed to another key, changed, or not sealed at all.
    Unreadable,
    /// A format this version does not know.
    Format,
}

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BadKey => "not a usable sessions key",
            Self::Unreadable => "it cannot be opened with this key",
            Self::Format => "a format this version does not know",
        })
    }
}

impl std::error::Error for SealError {}

#[cfg(feature = "seal")]
pub use seal::{fingerprint, generate_secret, public_key};

#[cfg(feature = "seal")]
pub(crate) mod seal {
    use super::*;
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD_NO_PAD;
    use chacha20poly1305::aead::{Aead, Generate, Payload};
    use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
    use curve25519_dalek::montgomery::MontgomeryPoint;
    use hkdf::Hkdf;
    use sha2::{Digest, Sha256};

    const NONCE_LEN: usize = 24;
    const TAG_LEN: usize = 16;

    /// A new private sessions key.
    pub fn generate_secret() -> Zeroizing<[u8; 32]> {
        Zeroizing::new(<[u8; 32]>::generate())
    }

    /// The public key of a private sessions key.
    pub fn public_key(secret: &[u8; 32]) -> [u8; 32] {
        MontgomeryPoint::mul_base_clamped(*secret).to_bytes()
    }

    /// `SHA256:` and the unpadded base64 of the key's SHA-256, as SSH shows
    /// host keys.
    pub fn fingerprint(public: &[u8]) -> String {
        format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(public)))
    }

    /// The key of one seal; `info` keeps the kinds of seal apart.
    pub(crate) fn derive(
        shared: &MontgomeryPoint,
        ephemeral: &[u8; 32],
        server: &[u8; 32],
        info: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, SealError> {
        let shared = Zeroizing::new(shared.to_bytes());
        // A low-order point gives an all-zero secret: refuse it.
        if shared.iter().all(|b| *b == 0) {
            return Err(SealError::BadKey);
        }
        let mut salt = [0u8; 64];
        salt[..32].copy_from_slice(ephemeral);
        salt[32..].copy_from_slice(server);
        let mut out = Zeroizing::new([0u8; 32]);
        Hkdf::<Sha256>::new(Some(&salt), shared.as_ref())
            .expand(info, out.as_mut())
            .expect("32 bytes is a valid HKDF-SHA256 output length");
        Ok(out)
    }

    /// `nonce (24) || ciphertext and tag`.
    pub(crate) fn encrypt(key: &[u8; 32], aad: &[u8], msg: &[u8]) -> Vec<u8> {
        let nonce = XNonce::generate();
        let ct = XChaCha20Poly1305::new(key.into())
            .encrypt(&nonce, Payload { msg, aad })
            .expect("XChaCha20Poly1305 encryption cannot fail for in-memory input");
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out
    }

    pub(crate) fn decrypt(
        key: &[u8; 32],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, SealError> {
        if sealed.len() < NONCE_LEN + TAG_LEN {
            return Err(SealError::Unreadable);
        }
        let (nonce, msg) = sealed.split_at(NONCE_LEN);
        XChaCha20Poly1305::new(key.into())
            .decrypt(
                &XNonce::try_from(nonce).map_err(|_| SealError::Unreadable)?,
                Payload { msg, aad },
            )
            .map(Zeroizing::new)
            .map_err(|_| SealError::Unreadable)
    }
}
