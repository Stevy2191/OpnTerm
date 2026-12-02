// SPDX-License-Identifier: GPL-3.0-or-later
//! Signing in with no one to ask: background work (the Dashboard's metrics
//! probes) uses [`NeverPrompt`], and [`probe_error`] says what a failure
//! means for the host's status.

use std::sync::Arc;

use futures::future::BoxFuture;
use opnterm_core::model::Host;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_metrics::ProbeError;
use opnterm_ssh::client::{Prompter, SshError};
use opnterm_ssh::known_hosts::HostKeyStatus;

use crate::{ConnectError, CredentialPrompter};

/// Whether a proxy command (as written) was approved on this computer.
pub type CommandCheck = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// A prompter that asks nothing: a password, a keyboard-interactive
/// question or a username is "cancel", an unknown host key is refused (and
/// so never reported as verified: nothing is ever saved), port forwards are
/// not started. A proxy command runs only if it was approved on this
/// computer before (see [`NeverPrompt::with_command_check`]).
///
/// This covers prompts inside the app only. Something outside it may still
/// ask: an SSH agent that confirms each use of a key (a Touch ID agent,
/// keys added with `ssh-add -c`) shows its own dialog, and an approved
/// proxy command may open a browser to sign in (a cloud or zero-trust
/// tunnel). Callers that sign in unattended should expect that.
#[derive(Clone, Default)]
pub struct NeverPrompt {
    commands: Option<CommandCheck>,
}

impl NeverPrompt {
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs the proxy commands `check` says were approved (asking nothing
    /// about the others, which then fail to connect).
    pub fn with_command_check(check: CommandCheck) -> Self {
        NeverPrompt {
            commands: Some(check),
        }
    }
}

impl Prompter for NeverPrompt {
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

    fn host_key_verified(&self, _entry: &KnownHostEntry) {
        // Never trusts a new key, so this is never called; saves nothing
        // even if it were.
    }
}

impl CredentialPrompter for NeverPrompt {
    fn ask_credentials(
        &self,
        _host: &Host,
        _username_hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }

    fn command_trusted(&self, command: &str) -> bool {
        self.commands.as_ref().is_some_and(|check| check(command))
    }
}

/// What a failed background sign-in means for the host:
/// - it needs the user (a password or answer to type, an unknown host key,
///   a refused sign-in, a missing saved credential, a proxy command not
///   approved yet) → [`ProbeError::NeedsSignIn`], "Needs sign-in once";
/// - the host key differs from the trusted one → [`ProbeError::HostKeyChanged`];
/// - the network → [`ProbeError::Unreachable`];
/// - anything else → [`ProbeError::Failed`].
///
/// A failure at a jump host counts the same way.
pub fn probe_error(e: &ConnectError) -> ProbeError {
    match e {
        ConnectError::Jump { error, .. } => probe_error(error),
        ConnectError::Cancelled
        | ConnectError::MissingSavedCredential
        | ConnectError::CommandNotApproved
        | ConnectError::Ssh(SshError::AuthFailed)
        // Only refused when the key was unknown and no one could confirm it.
        | ConnectError::Ssh(SshError::HostKeyRejected) => ProbeError::NeedsSignIn,
        ConnectError::Ssh(SshError::HostKeyMismatch { .. }) => ProbeError::HostKeyChanged,
        ConnectError::Io(_) | ConnectError::Ssh(SshError::Io(_) | SshError::Disconnected) => {
            ProbeError::Unreachable
        }
        ConnectError::Ssh(SshError::NoCommonAlgorithm(_))
        | ConnectError::NotAvailableYet(_)
        | ConnectError::ProxyCommand(_) => ProbeError::Failed,
    }
}
