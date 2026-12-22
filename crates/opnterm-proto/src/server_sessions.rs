// SPDX-License-Identifier: GPL-3.0-or-later
//! Server sessions (option 2): what an app hands the server so it can
//! connect to one host by itself, and the API around that.
//!
//! The server has an X25519 key pair of its own (the "sessions key"),
//! published in `/v1/info` and pinned by the apps on first sign-in, like an
//! SSH host key. An app seals a [`Target`] (address, credential and the
//! host keys it trusts) to that key: an ephemeral X25519 key agreement,
//! HKDF-SHA256 and XChaCha20-Poly1305, bound to the account, the host, the
//! level and the time in the clear [`SealedBundle`] header. Only a holder of
//! the server's private key can open it; the private key is kept apart from
//! the database and its backups.
//!
//! Sealing and opening are behind the `seal` feature; the types are always
//! here.

use crate::B64;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

/// The format of [`SealedBundle`]s this version writes and reads.
pub const BUNDLE_FORMAT: u32 = 1;

/// How long a bundle's `created` may be from the server's clock, in seconds.
pub const BUNDLE_MAX_SKEW_SECS: i64 = 10 * 60;

/// How long the server keeps a level 1 handoff that no session has used, in
/// seconds.
pub const HANDOFF_TTL_SECS: i64 = 5 * 60;

/// The level a host is opted in at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Level 1: the credential lives in the server's memory, for one session.
    PerSession,
    /// Level 2: the credential is kept on the server.
    Stored,
}

impl Level {
    #[cfg(feature = "seal")]
    fn tag(self) -> u8 {
        match self {
            Self::PerSession => 1,
            Self::Stored => 2,
        }
    }
}

/// `GET /v1/server-sessions`: what this account may do here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// An admin turned level 1 on for this server.
    pub per_session: bool,
    /// An admin turned level 2 on for this server.
    pub stored: bool,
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
    pub per_session: bool,
    pub stored: bool,
}

/// `PUT /v1/admin/users/{id}/server-sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowRequest {
    pub allowed: bool,
}

/// A host the server is to connect to, as sealed in a bundle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub protocol: Protocol,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub secret: Secret,
    /// The host keys the app trusts for this address (and the jump hosts'
    /// for theirs). The server checks the host's key against these and
    /// never trusts a key it was not given.
    pub known_hosts: Vec<KnownKey>,
    /// The host to connect through, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<Box<Target>>,
    /// The SSH algorithms the app allows for this host, by their names in
    /// the app's settings (`opnterm_core::algorithms::SshAlgorithm`). Empty:
    /// the modern defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub algorithms: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Ssh,
    Telnet,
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

/// A [`Target`] sealed to the server's sessions key. The header fields are
/// in the clear (the server needs them before opening it) and bound to the
/// ciphertext, so none of them can be changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SealedBundle {
    pub format: u32,
    /// The fingerprint ([`fingerprint`]) of the key it is sealed to.
    pub key: String,
    /// The account it is for.
    pub user: Uuid,
    /// The host it is for (its id in the encrypted vault).
    pub host: Uuid,
    pub level: Level,
    /// When it was sealed, Unix seconds.
    pub created: i64,
    /// The app's one-time X25519 public key.
    pub ephemeral: B64,
    /// `nonce (24) || ciphertext and tag`.
    pub sealed: B64,
}

/// `POST /v1/server-sessions/handoff` answers with the handoff's id, which
/// [`StartRequest`] uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffResponse {
    pub handoff: Uuid,
    /// Unix seconds.
    pub expires_at: i64,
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
/// workspace the server was handed (#131), from a handoff, which it uses
/// up, or (level 2) with the credential the server keeps for `stored` (a
/// host id). Exactly one of the three.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartRequest {
    /// The host's id: the server reads its address and login from the
    /// workspace, as last synced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<Uuid>,
    /// This device starts none of the host's port forwards for the session
    /// (a phone, a browser, a Files tab), so they don't keep the session
    /// from the server.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_forwards: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored: Option<Uuid>,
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
}

/// A session running on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Running {
    pub id: Uuid,
    /// The host's id in the encrypted vault (the app shows its name).
    pub host: Uuid,
    pub level: Level,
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
    /// The session ended, why in plain words. Last.
    Ended { reason: String },
}

/// One line of the server-sessions log (metadata only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub at: i64,
    pub user: Uuid,
    pub email: String,
    pub host: Uuid,
    pub level: Level,
    /// `handoff`, `withdrawn`, `expired`, `refused`, `started`, `failed`,
    /// `ended`.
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

/// Why a bundle could not be made or opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealError {
    /// Not a key, or a key that gives no shared secret.
    BadKey,
    /// Sealed to another key, changed, or not a bundle.
    Unreadable,
    /// A format this version does not know.
    Format,
}

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BadKey => "not a usable sessions key",
            Self::Unreadable => "the bundle cannot be opened with this key",
            Self::Format => "a bundle format this version does not know",
        })
    }
}

impl std::error::Error for SealError {}

#[cfg(feature = "seal")]
pub use seal::{fingerprint, generate_secret, open, public_key, seal};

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

    const INFO: &[u8] = b"opnterm server sessions bundle v1";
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

    fn aad(b: &SealedBundle) -> Vec<u8> {
        let mut a = Vec::with_capacity(96);
        a.extend_from_slice(INFO);
        a.extend_from_slice(&b.format.to_be_bytes());
        a.extend_from_slice(&(b.key.len() as u32).to_be_bytes());
        a.extend_from_slice(b.key.as_bytes());
        a.extend_from_slice(b.user.as_bytes());
        a.extend_from_slice(b.host.as_bytes());
        a.push(b.level.tag());
        a.extend_from_slice(&b.created.to_be_bytes());
        a.extend_from_slice(b.ephemeral.as_bytes());
        a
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

    /// Seals `target` to the server's public sessions key.
    pub fn seal(
        server: &[u8; 32],
        user: Uuid,
        host: Uuid,
        level: Level,
        created: i64,
        target: &Target,
    ) -> Result<SealedBundle, SealError> {
        let eph = generate_secret();
        let eph_public = public_key(&eph);
        let shared = MontgomeryPoint(*server).mul_clamped(*eph);
        let k = derive(&shared, &eph_public, server, INFO)?;
        let mut bundle = SealedBundle {
            format: BUNDLE_FORMAT,
            key: fingerprint(server),
            user,
            host,
            level,
            created,
            ephemeral: B64(eph_public.to_vec()),
            sealed: B64(Vec::new()),
        };
        let plain = Zeroizing::new(serde_json::to_vec(target).expect("a target serializes"));
        bundle.sealed = B64(encrypt(&k, &aad(&bundle), &plain));
        Ok(bundle)
    }

    /// Opens a bundle with the server's private sessions key. A bundle for
    /// another key, or with anything changed (header included), is
    /// `Unreadable`.
    pub fn open(secret: &[u8; 32], bundle: &SealedBundle) -> Result<Target, SealError> {
        if bundle.format != BUNDLE_FORMAT {
            return Err(SealError::Format);
        }
        let server = public_key(secret);
        if bundle.key != fingerprint(&server) {
            return Err(SealError::Unreadable);
        }
        let eph: [u8; 32] = bundle
            .ephemeral
            .as_bytes()
            .try_into()
            .map_err(|_| SealError::Unreadable)?;
        let shared = MontgomeryPoint(eph).mul_clamped(*secret);
        let k = derive(&shared, &eph, &server, INFO).map_err(|_| SealError::Unreadable)?;
        let plain = decrypt(&k, &aad(bundle), bundle.sealed.as_bytes())?;
        serde_json::from_slice(&plain).map_err(|_| SealError::Unreadable)
    }
}
