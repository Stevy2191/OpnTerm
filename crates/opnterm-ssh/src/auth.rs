// SPDX-License-Identifier: GPL-3.0-or-later
//! Signing in: the credential kinds, the questions asked during connect,
//! the errors, and authentication itself. Works over any russh client, so
//! the web client (which carries SSH over a WebSocket) shares it.

use std::path::PathBuf;
use std::sync::Arc;

use futures::future::BoxFuture;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use russh::client::{self, KeyboardInteractiveAuthResponse};
use russh::keys::PrivateKeyWithHashAlg;

use crate::known_hosts::HostKeyStatus;

/// Keyboard-interactive rounds tried when falling back from password auth.
const KBD_PASSWORD_ROUNDS: usize = 3;

#[derive(Clone)]
pub enum SshAuth {
    Password(Secret),
    Key {
        pem: Secret,
        passphrase: Option<Secret>,
    },
    Agent {
        socket: PathBuf,
    },
    KeyboardInteractive,
}

impl std::fmt::Debug for SshAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshAuth::Password(_) => f.write_str("Password(***)"),
            SshAuth::Key { .. } => f.write_str("Key(***)"),
            SshAuth::Agent { socket } => f.debug_struct("Agent").field("socket", socket).finish(),
            SshAuth::KeyboardInteractive => f.write_str("KeyboardInteractive"),
        }
    }
}

/// Asks the user things during connect. Implemented by the UI.
pub trait Prompter: Send + Sync {
    /// Returns one answer per prompt, or `None` if the user cancelled.
    fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool /*echo*/)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>>;

    /// Only called for [`HostKeyStatus::Unknown`].
    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool>;

    /// The handshake finished with a key the user just trusted: the server
    /// has proved it holds that key. Called before authentication, so the
    /// key can be saved even if signing in then fails (the user is not asked
    /// about the same key again). Not called for keys that were already
    /// trusted, nor when the handshake fails.
    fn host_key_verified(&self, _entry: &KnownHostEntry) {}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshError {
    HostKeyMismatch { expected: String, got: String },
    HostKeyRejected,
    AuthFailed,
    NoCommonAlgorithm(String),
    Disconnected,
    Io(String),
}

impl std::fmt::Display for SshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshError::HostKeyMismatch { expected, got } => {
                write!(f, "host key changed: expected {expected}, got {got}")
            }
            SshError::HostKeyRejected => f.write_str("host key not trusted"),
            SshError::AuthFailed => f.write_str("authentication failed"),
            SshError::NoCommonAlgorithm(e) => write!(f, "no common algorithm: {e}"),
            SshError::Disconnected => f.write_str("disconnected"),
            SshError::Io(e) => write!(f, "connection error: {e}"),
        }
    }
}

impl std::error::Error for SshError {}

impl From<russh::Error> for SshError {
    fn from(e: russh::Error) -> Self {
        match e {
            russh::Error::NoCommonAlgo { kind, .. } => {
                SshError::NoCommonAlgorithm(format!("{kind:?}"))
            }
            russh::Error::IO(e) => SshError::Io(e.to_string()),
            russh::Error::Disconnect
            | russh::Error::SendError
            | russh::Error::RecvError
            | russh::Error::HUP => SshError::Disconnected,
            other => SshError::Io(other.to_string()),
        }
    }
}

/// How many of the agent's identities are tried before the saved credential
/// (when both are): sshd's default `MaxAuthTries` is 6, and an agent with
/// many keys would otherwise use them all up before the credential is tried.
pub const AGENT_TRIES_BEFORE_CREDENTIAL: usize = 3;

/// Signs in trying `agent`'s identities first (when given), then `auth`
/// (see [`crate::options::auth_order`]). An agent that cannot be reached
/// or has no accepted identity does not stop the saved credential.
pub async fn authenticate_ordered<H: client::Handler>(
    handle: &mut client::Handle<H>,
    user: &str,
    auth: SshAuth,
    agent: Option<&std::path::Path>,
    prompter: &dyn Prompter,
) -> Result<bool, SshError> {
    let steps = crate::options::auth_order(auth, agent);
    let several = steps.len() > 1;
    for step in steps {
        let extra_agent = several && matches!(step, SshAuth::Agent { .. });
        let limit = if extra_agent {
            AGENT_TRIES_BEFORE_CREDENTIAL
        } else {
            usize::MAX
        };
        match authenticate_limited(handle, user, step, prompter, limit).await {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(_) if extra_agent => {}
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

/// Returns `Ok(false)` for every rejected credential.
pub async fn authenticate<H: client::Handler>(
    handle: &mut client::Handle<H>,
    user: &str,
    auth: SshAuth,
    prompter: &dyn Prompter,
) -> Result<bool, SshError> {
    authenticate_limited(handle, user, auth, prompter, usize::MAX).await
}

/// [`authenticate`]; an agent offers at most `agent_limit` identities.
async fn authenticate_limited<H: client::Handler>(
    handle: &mut client::Handle<H>,
    user: &str,
    auth: SshAuth,
    prompter: &dyn Prompter,
    agent_limit: usize,
) -> Result<bool, SshError> {
    #[cfg(not(feature = "client"))]
    let _ = agent_limit;
    match auth {
        SshAuth::Password(pw) => {
            if handle
                .authenticate_password(user, pw.expose())
                .await?
                .success()
            {
                return Ok(true);
            }
            // Many servers only offer keyboard-interactive for passwords.
            password_via_keyboard_interactive(handle, user, &pw).await
        }
        SshAuth::Key { pem, passphrase } => {
            let key = match russh::keys::decode_secret_key(
                pem.expose(),
                passphrase.as_ref().map(|p| p.expose()),
            ) {
                Ok(k) => k,
                // Wrong passphrase or unreadable key.
                Err(_) => return Ok(false),
            };
            let hash = if key.algorithm().is_rsa() {
                handle.best_supported_rsa_hash().await?.flatten()
            } else {
                None
            };
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            Ok(handle.authenticate_publickey(user, key).await?.success())
        }
        #[cfg(not(feature = "client"))]
        SshAuth::Agent { .. } => Err(SshError::Io("an SSH agent can't be used here".into())),
        #[cfg(feature = "client")]
        SshAuth::Agent { socket } => {
            use russh::keys::agent::client::AgentClient;
            // Windows: the agent is a named pipe (OpenSSH's by default).
            #[cfg(windows)]
            let agent = AgentClient::connect_named_pipe(&socket).await;
            #[cfg(not(windows))]
            let agent = AgentClient::connect_uds(&socket).await;
            let agent = agent.map_err(|e| SshError::Io(format!("ssh agent: {e}")))?;
            agent_auth(handle, user, agent, agent_limit).await
        }
        SshAuth::KeyboardInteractive => {
            let mut reply = handle
                .authenticate_keyboard_interactive_start(user, None::<String>)
                .await?;
            loop {
                match reply {
                    KeyboardInteractiveAuthResponse::Success => return Ok(true),
                    KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
                    KeyboardInteractiveAuthResponse::InfoRequest {
                        name,
                        instructions,
                        prompts,
                    } => {
                        let asked: Vec<(String, bool)> =
                            prompts.into_iter().map(|p| (p.prompt, p.echo)).collect();
                        let n = asked.len();
                        let answers = if n == 0 {
                            Some(Vec::new())
                        } else {
                            prompter
                                .keyboard_interactive(name, instructions, asked)
                                .await
                        };
                        let Some(answers) = answers.filter(|a| a.len() == n) else {
                            return Ok(false);
                        };
                        let responses = answers.iter().map(|s| s.expose().to_owned()).collect();
                        reply = handle
                            .authenticate_keyboard_interactive_respond(responses)
                            .await?;
                    }
                }
            }
        }
    }
}

/// Answers every non-echo keyboard-interactive prompt with `pw`, for at most
/// [`KBD_PASSWORD_ROUNDS`] rounds (rounds without prompts count).
async fn password_via_keyboard_interactive<H: client::Handler>(
    handle: &mut client::Handle<H>,
    user: &str,
    pw: &Secret,
) -> Result<bool, SshError> {
    let mut reply = handle
        .authenticate_keyboard_interactive_start(user, None::<String>)
        .await?;
    for _ in 0..KBD_PASSWORD_ROUNDS {
        match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let responses = prompts
                    .iter()
                    .filter(|p| !p.echo)
                    .map(|_| pw.expose().to_owned())
                    .collect::<Vec<_>>();
                if responses.len() != prompts.len() {
                    // An echoed prompt is not a password prompt.
                    return Ok(false);
                }
                reply = handle
                    .authenticate_keyboard_interactive_respond(responses)
                    .await?;
            }
        }
    }
    Ok(matches!(reply, KeyboardInteractiveAuthResponse::Success))
}

/// Offers the agent's keys one by one (at most `limit`).
#[cfg(feature = "client")]
async fn agent_auth<H, S>(
    handle: &mut russh::client::Handle<H>,
    user: &str,
    mut agent: russh::keys::agent::client::AgentClient<S>,
    agent_limit: usize,
) -> Result<bool, SshError>
where
    H: russh::client::Handler,
    S: russh::keys::agent::client::AgentStream + Send + Unpin + 'static,
{
    use russh::keys::agent::AgentIdentity;
    let identities = agent
        .request_identities()
        .await
        .map_err(|e| SshError::Io(format!("ssh agent: {e}")))?;
    for identity in identities.into_iter().take(agent_limit) {
        let AgentIdentity::PublicKey { key, .. } = identity else {
            continue;
        };
        let hash = if key.algorithm().is_rsa() {
            handle.best_supported_rsa_hash().await?.flatten()
        } else {
            None
        };
        match handle
            .authenticate_publickey_with(user, key, hash, &mut agent)
            .await
        {
            Ok(r) if r.success() => return Ok(true),
            // Rejected, or the agent would not sign: try the next one.
            Ok(_) | Err(_) => continue,
        }
    }
    Ok(false)
}
