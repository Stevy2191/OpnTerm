// SPDX-License-Identifier: GPL-3.0-or-later
//! Signing in with no one to ask: background work (the Dashboard's metrics
//! probes) uses [`NeverPrompt`], and [`probe_error`] says what a failure
//! means for the host's status. [`run_probe`] runs the metrics probe on a
//! signed-in connection and says why it gave nothing ([`probe_output`],
//! [`exec_error`]); [`run_detail`] does the same for the Metrics page's
//! detail command.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_core::model::Host;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_metrics::{
    DETAIL_COMMAND, HostDetail, MetricsIssue, ProbeError, ProbeResult, parse_detail, parse_probe,
    probe_command_in,
};
use opnterm_ssh::client::{ExecOutput, Prompter, SshClient, SshError};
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
/// - no SSH algorithm in common → [`ProbeError::NoCommonAlgorithm`] (legacy
///   SSH support may help);
/// - the proxy command cannot be used or start → [`ProbeError::ProxyCommand`];
/// - a WireGuard network whose endpoint or host did not answer →
///   [`ProbeError::Unreachable`]; one this device has no key for, or a
///   network setting that cannot work → [`ProbeError::Failed`];
/// - anything else → [`ProbeError::Failed`].
///
/// A failure at a jump host counts the same way, and so does the network's
/// failure when a host used "Only when away" got through neither way.
pub fn probe_error(e: &ConnectError) -> ProbeError {
    match e {
        ConnectError::Jump { error, .. } => probe_error(error),
        // "Only when away" and neither way got through: the network's
        // answer counts, as the way that should work anywhere.
        ConnectError::Paths { network, .. } => probe_error(network),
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
        ConnectError::Ssh(SshError::NoCommonAlgorithm(_)) => ProbeError::NoCommonAlgorithm,
        ConnectError::ProxyCommand(_) => ProbeError::ProxyCommand,
        ConnectError::NotAvailableYet(_) | ConnectError::ServerOnly => ProbeError::Failed,
        // The network's endpoint or the host did not answer: unreachable,
        // like a direct host. No key on this device, or a setting: failed.
        ConnectError::Network { .. } if crate::worth_retrying(e) => ProbeError::Unreachable,
        ConnectError::Network { .. } => ProbeError::Failed,
    }
}

/// Runs [`PROBE_COMMAND`] on a signed-in `client`, giving up after
/// `timeout`. Only the parsed figures, or a [`ProbeError`] without text,
/// leave here: the output itself is never logged or kept.
pub async fn run_probe(client: &SshClient, timeout: Duration) -> Result<ProbeResult, ProbeError> {
    run_probe_watching(client, timeout, &[]).await
}

/// [`run_probe`] that also reports the usage of `watch_paths` (the host's
/// "Also watch paths").
pub async fn run_probe_watching(
    client: &SshClient,
    timeout: Duration,
    watch_paths: &[String],
) -> Result<ProbeResult, ProbeError> {
    run_probe_scoped(client, timeout, watch_paths, false).await
}

/// [`run_probe_watching`] that also checks for failed scheduled jobs
/// (`jobs`: the host's "Scheduled job alerts" is on).
pub async fn run_probe_scoped(
    client: &SshClient,
    timeout: Duration,
    watch_paths: &[String],
    jobs: bool,
) -> Result<ProbeResult, ProbeError> {
    let command = probe_command_in(watch_paths, jobs);
    match tokio::time::timeout(timeout, client.exec_output(&command)).await {
        Ok(Ok(out)) => probe_output(&out),
        Ok(Err(e)) => Err(exec_error(&e, client.is_closed())),
        // A connection that died meanwhile is the network; one still open
        // signed in and then did not answer the command.
        Err(_) if client.is_closed() => Err(ProbeError::Unreachable),
        Err(_) => Err(ProbeError::TimedOut),
    }
}

/// The failure for output without figures, by what `uname -sr` printed.
fn no_figures(uname: Option<&str>) -> ProbeError {
    match opnterm_metrics::no_figures(uname) {
        MetricsIssue::NotLinux => ProbeError::NotLinux,
        _ => ProbeError::NoUnixShell,
    }
}

/// Runs [`DETAIL_COMMAND`] (the Metrics page's detail) on a signed-in
/// `client`, giving up after `timeout`, with failures mapped as
/// [`run_probe`] maps them. Only the parsed detail, or a [`ProbeError`]
/// without text, leaves here: the output is never logged or kept.
pub async fn run_detail(client: &SshClient, timeout: Duration) -> Result<HostDetail, ProbeError> {
    match tokio::time::timeout(timeout, client.exec_output(DETAIL_COMMAND)).await {
        Ok(Ok(out)) => detail_output(&out),
        Ok(Err(e)) => Err(exec_error(&e, client.is_closed())),
        Err(_) if client.is_closed() => Err(ProbeError::Unreachable),
        Err(_) => Err(ProbeError::TimedOut),
    }
}

/// What the detail command's output says, by the rule of
/// [`probe_output`]. Looks at the output only to decide this.
pub fn detail_output(out: &ExecOutput) -> Result<HostDetail, ProbeError> {
    if blank(&out.stdout) && blank(&out.stderr) {
        return Err(ProbeError::CommandRefused);
    }
    let parsed = parse_detail(&String::from_utf8_lossy(&out.stdout));
    if parsed.found_anything() {
        Ok(parsed)
    } else {
        Err(no_figures(parsed.system.kernel.as_deref()))
    }
}

fn blank(b: &[u8]) -> bool {
    b.iter().all(u8::is_ascii_whitespace)
}

/// What the probe's output says:
/// - figures we recognise → the parsed result;
/// - no output at all (the channel closed at once, as a device does that
///   runs no commands over SSH) → [`ProbeError::CommandRefused`];
/// - output, but none of the probe's sections (a switch or router CLI
///   answering "% Invalid input", a non-Unix shell) →
///   [`ProbeError::NoUnixShell`];
/// - a Unix shell without Linux's `/proc` (macOS, BSD) →
///   [`ProbeError::NotLinux`].
///
/// Looks at the output only to decide this; none of it is kept.
pub fn probe_output(out: &ExecOutput) -> Result<ProbeResult, ProbeError> {
    if blank(&out.stdout) && blank(&out.stderr) {
        return Err(ProbeError::CommandRefused);
    }
    let parsed = parse_probe(&String::from_utf8_lossy(&out.stdout));
    if parsed.found_anything() {
        Ok(parsed)
    } else {
        Err(no_figures(parsed.os.as_deref()))
    }
}

/// What a failed command means, given whether the connection is closed
/// now: a dead connection is the network ([`ProbeError::Unreachable`]); a
/// live one refused the session or the command
/// ([`ProbeError::CommandRefused`]).
pub fn exec_error(e: &SshError, closed: bool) -> ProbeError {
    match e {
        _ if closed => ProbeError::Unreachable,
        SshError::Disconnected => ProbeError::Unreachable,
        _ => ProbeError::CommandRefused,
    }
}
