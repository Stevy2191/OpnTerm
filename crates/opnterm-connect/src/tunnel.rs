// SPDX-License-Identifier: GPL-3.0-or-later
//! Tunnels: a host's port forwards on an SSH connection of their own, with
//! no terminal tab. [`tunnel`] returns a handle and the future that runs the
//! tunnel (the caller spawns it on tokio). The future signs in, starts the
//! forwards and, when the connection drops, signs in again, waiting a little
//! longer each time: 1, 2, 5, 10, then every 30 seconds until stopped.
//!
//! Only the first sign-in may ask the user anything. Reconnects never do:
//! one that would need a password or a host key confirmation stops and says
//! so, and so does one the server refuses (a changed host key, a rejected
//! sign-in). Every reconnect asks the [`TargetSource`] for a fresh target,
//! so it uses the host's current settings and no credential is kept between
//! attempts, except an SSH agent socket, which holds no secret.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures::future::BoxFuture;
use opnterm_core::forward::{ForwardState, ForwardStatus, PortForward, TunnelPhase, TunnelReport};
use opnterm_core::ids::HostId;
use opnterm_core::inherit::ResolvedCredential;
use opnterm_core::model::{CredentialKind, Host, Protocol};
use opnterm_core::secret::Secret;
use opnterm_ssh::client::{Prompter, SshClient, SshError};
use opnterm_ssh::forward::Forwards;
use opnterm_ssh::known_hosts::HostKeyStatus;
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use crate::{ConnectError, CredentialPrompter, Target, connect_ssh};

/// Waits between attempts; the last one repeats.
const DELAYS: [u64; 5] = [1, 2, 5, 10, 30];
/// A connection that stayed up this long starts the waits over.
const STABLE: Duration = Duration::from_secs(60);
/// How often a tunnel waiting for the vault looks again.
const LOCKED_RECHECK: Duration = Duration::from_secs(30);
/// How often a wait checks whether the computer slept.
const WAKE_CHECK: Duration = Duration::from_secs(1);
/// The wall clock running this far ahead of the monotonic clock (which
/// stops while the computer sleeps) means the computer just woke.
const SLEPT: Duration = Duration::from_secs(5);

/// How long to wait before attempt `attempt + 1` (`attempt` counts from 0).
pub fn retry_delay(attempt: u32) -> Duration {
    let i = usize::try_from(attempt).map_or(DELAYS.len() - 1, |a| a.min(DELAYS.len() - 1));
    Duration::from_secs(DELAYS[i])
}

/// What a [`TargetSource`] has for a reconnect.
pub enum Fetched {
    Target(Box<Target>),
    /// The host's workspace is locked: wait for [`TunnelHandle::nudge`].
    Locked,
    /// The host is gone or no longer has forwards: the tunnel stops.
    Gone(String),
}

/// Gives a tunnel the host's current target before each reconnect.
pub trait TargetSource: Send + Sync + 'static {
    fn fetch(&self) -> BoxFuture<'static, Fetched>;
}

/// Controls a running tunnel. Dropping it stops the tunnel.
pub struct TunnelHandle {
    report: watch::Receiver<TunnelReport>,
    stop: watch::Sender<bool>,
    nudge: Arc<Notify>,
}

impl TunnelHandle {
    /// Follows the tunnel's phase and forwards. Closes once it has stopped
    /// for good.
    pub fn subscribe(&self) -> watch::Receiver<TunnelReport> {
        self.report.clone()
    }

    pub fn report(&self) -> TunnelReport {
        self.report.borrow().clone()
    }

    /// Try again now instead of after the current wait: the vault was
    /// unlocked or the network came back.
    pub fn nudge(&self) {
        self.nudge.notify_waiters();
    }

    /// Stops the tunnel: closes its listeners, its forwarded connections
    /// and its SSH connection.
    pub fn stop(&self) {
        let _ = self.stop.send(true);
    }
}

impl Drop for TunnelHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A tunnel for `first`, whose forwards are the ones to run. `prompter`
/// answers the first sign-in's questions. Spawn the future on tokio.
pub fn tunnel(
    first: Target,
    prompter: Arc<dyn CredentialPrompter>,
    source: Arc<dyn TargetSource>,
) -> (TunnelHandle, impl Future<Output = ()> + Send + 'static) {
    let (report_tx, report_rx) = watch::channel(TunnelReport::new(&forwards_of(&first)));
    let (stop_tx, stop_rx) = watch::channel(false);
    let nudge = Arc::new(Notify::new());
    let handle = TunnelHandle {
        report: report_rx,
        stop: stop_tx,
        nudge: nudge.clone(),
    };
    let run = Run {
        report: report_tx,
        stop: stop_rx,
        nudge,
        source,
        last_up: None,
    };
    (handle, run.run(first, prompter))
}

struct Run {
    report: watch::Sender<TunnelReport>,
    stop: watch::Receiver<bool>,
    nudge: Arc<Notify>,
    source: Arc<dyn TargetSource>,
    /// How long the last connection stayed up.
    last_up: Option<Duration>,
}

/// Why an attempt did not end in a running tunnel.
enum Outcome {
    /// Try again after a wait.
    Retry(String),
    /// Give up and say why.
    GiveUp(String),
    /// The user stopped the tunnel.
    Stopped,
}

impl Run {
    async fn run(mut self, first: Target, prompter: Arc<dyn CredentialPrompter>) {
        let mut next = Some(first);
        let original = prompter.clone();
        let mut prompter = prompter;
        let mut attended = true;
        // An agent sign-in holds no secret, so it may reconnect while the
        // vault is locked.
        let mut agent_target: Option<Target> = None;
        let mut attempt = 0u32;
        let reason = loop {
            let target = match next.take() {
                Some(t) => t,
                None => match self.fetch(&agent_target).await {
                    Ok(t) => t,
                    Err(Outcome::GiveUp(r)) => break Some(r),
                    Err(_) => break None,
                },
            };
            agent_target = signs_in_with_agent(&target).then(|| target.clone());
            let outcome = self.attempt(&target, prompter.clone(), attended).await;
            prompter = Arc::new(Unattended(original.clone()));
            attended = false;
            let reason = match outcome {
                Outcome::Stopped => break None,
                Outcome::GiveUp(r) => break Some(r),
                Outcome::Retry(r) => r,
            };
            let delay = retry_delay(attempt);
            attempt = attempt.saturating_add(1);
            self.report.send_modify(|r| {
                r.phase = TunnelPhase::Retrying {
                    reason,
                    delay_secs: delay.as_secs(),
                };
                for f in &mut r.forwards {
                    f.state = ForwardState::Stopped;
                    f.connections = 0;
                }
            });
            if !self.wait(Some(delay)).await {
                break None;
            }
            // A connection that held for a while starts the waits over.
            if self.last_up.take().is_some_and(|d| d >= STABLE) {
                attempt = 0;
            }
        };
        self.report.send_modify(|r| {
            r.phase = TunnelPhase::Stopped { reason };
            for f in &mut r.forwards {
                if f.state != ForwardState::Stopped && !matches!(f.state, ForwardState::Failed(_)) {
                    f.state = ForwardState::Stopped;
                }
                f.connections = 0;
            }
        });
    }

    /// The host's current target, waiting while the vault is locked.
    async fn fetch(&mut self, agent_target: &Option<Target>) -> Result<Target, Outcome> {
        loop {
            if *self.stop.borrow() {
                return Err(Outcome::Stopped);
            }
            match self.source.fetch().await {
                Fetched::Target(t) => return Ok(*t),
                Fetched::Gone(reason) => return Err(Outcome::GiveUp(reason)),
                Fetched::Locked => {
                    if let Some(t) = agent_target {
                        return Ok(t.clone());
                    }
                    self.report
                        .send_modify(|r| r.phase = TunnelPhase::WaitingForUnlock);
                    // Unlocking nudges; looking again now and then covers a
                    // nudge that came while this was not waiting.
                    if !self.wait(Some(LOCKED_RECHECK)).await {
                        return Err(Outcome::Stopped);
                    }
                }
            }
        }
    }

    /// Signs in and runs the forwards until the connection ends.
    async fn attempt(
        &mut self,
        target: &Target,
        prompter: Arc<dyn CredentialPrompter>,
        attended: bool,
    ) -> Outcome {
        let forwards = forwards_of(target);
        self.report.send_modify(|r| {
            *r = TunnelReport::new(&forwards);
        });
        let connected = tokio::select! {
            r = connect(target, prompter) => r,
            _ = stopping(&mut self.stop) => return Outcome::Stopped,
        };
        let (client, running) = match connected {
            Ok(c) => c,
            Err(e) => return failure(&e, attended),
        };
        let up = Instant::now();
        let mut statuses = running.subscribe();
        let first: Vec<ForwardStatus> = statuses.borrow_and_update().clone();
        self.report.send_modify(|r| {
            r.phase = TunnelPhase::Running;
            r.forwards = first;
        });
        let ended = {
            let closed = client.closed();
            tokio::pin!(closed);
            loop {
                tokio::select! {
                    reason = &mut closed => break Some(reason),
                    _ = stopping(&mut self.stop) => break None,
                    changed = statuses.changed() => {
                        if changed.is_err() {
                            continue;
                        }
                        let now: Vec<ForwardStatus> = statuses.borrow_and_update().clone();
                        self.report.send_modify(|r| r.forwards = now);
                    }
                }
            }
        };
        self.last_up = Some(up.elapsed());
        drop(running);
        client.close().await;
        match ended {
            Some(reason) => Outcome::Retry(reason),
            None => Outcome::Stopped,
        }
    }

    /// Waits `delay` (forever when `None`), or until nudged or the computer
    /// wakes from sleep. False when the tunnel was stopped meanwhile.
    async fn wait(&mut self, delay: Option<Duration>) -> bool {
        let deadline = delay.map(|d| Instant::now() + d);
        let mut tick = tokio::time::interval(WAKE_CHECK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let (mut wall, mut mono) = (SystemTime::now(), Instant::now());
        // Made once, before the first await below returns: a nudge counts
        // from here even while the loop is between two selects.
        let nudge = self.nudge.clone();
        let nudged = nudge.notified();
        tokio::pin!(nudged);
        nudged.as_mut().enable();
        tick.tick().await; // the first tick is immediate
        loop {
            tokio::select! {
                _ = until(deadline) => return true,
                _ = &mut nudged => return true,
                _ = stopping(&mut self.stop) => return false,
                _ = tick.tick() => {
                    let (w, m) = (SystemTime::now(), Instant::now());
                    if slept(wall, w, m - mono) {
                        return true;
                    }
                    (wall, mono) = (w, m);
                }
            }
        }
    }
}

/// The time between two wall-clock readings ran ahead of the monotonic
/// time between them: the computer slept in between.
fn slept(before: SystemTime, after: SystemTime, monotonic: Duration) -> bool {
    after
        .duration_since(before)
        .is_ok_and(|wall| wall > monotonic + SLEPT)
}

async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending().await,
    }
}

async fn stopping(stop: &mut watch::Receiver<bool>) {
    // Drop the borrow at once: it must not be held across an await.
    let _ = stop.wait_for(|s| *s).await.map(|_| ());
}

/// Signs in and starts the forwards. The client is shared with them.
async fn connect(
    target: &Target,
    prompter: Arc<dyn CredentialPrompter>,
) -> Result<(Arc<SshClient>, Forwards), ConnectError> {
    let Target::Remote {
        host,
        settings,
        known_hosts,
        forwards,
        jumps,
        ..
    } = target
    else {
        return Err(ConnectError::Io("tunnels need an SSH host".into()));
    };
    if host.protocol != Protocol::Ssh {
        return Err(ConnectError::NotAvailableYet(host.protocol));
    }
    let (client, _) = connect_ssh(host, settings, known_hosts, jumps, prompter.clone()).await?;
    let client = Arc::new(client);
    let refused = crate::refused_forwards(host, forwards, &*prompter).await;
    let running = Forwards::start_except(client.clone(), forwards, &refused).await;
    Ok((client, running))
}

/// Whether a failed sign-in is worth retrying, and the words for it.
/// `attended`: the user could answer questions during this attempt.
fn failure(e: &ConnectError, attended: bool) -> Outcome {
    let give_up = |s: &str| Outcome::GiveUp(s.to_string());
    match e {
        // At a jump host: the same rules, and the words say where.
        ConnectError::Jump { host, error } => match failure(error, attended) {
            Outcome::Retry(r) => Outcome::Retry(format!("{r} (at {host})")),
            Outcome::GiveUp(r) => Outcome::GiveUp(format!("{r} (at {host})")),
            Outcome::Stopped => Outcome::Stopped,
        },
        ConnectError::Ssh(SshError::HostKeyMismatch { .. }) => give_up(
            "the host key changed, which may be an attack; open a terminal to the host to check it",
        ),
        ConnectError::Ssh(SshError::HostKeyRejected) if attended => {
            give_up("the host key was not trusted")
        }
        ConnectError::Ssh(SshError::HostKeyRejected) => {
            give_up("the host key needs checking; choose Restart to see it")
        }
        ConnectError::Ssh(SshError::AuthFailed) => give_up("the server rejected the sign-in"),
        ConnectError::Ssh(SshError::NoCommonAlgorithm(a)) => {
            Outcome::GiveUp(format!("no common algorithm: {a}"))
        }
        ConnectError::MissingSavedCredential => give_up("the saved credential is missing"),
        ConnectError::Cancelled if attended => give_up("cancelled"),
        ConnectError::Cancelled => {
            give_up("signing in again needs a password; choose Restart to enter it")
        }
        ConnectError::NotAvailableYet(_) => give_up("tunnels need an SSH host"),
        ConnectError::CommandNotApproved if attended => {
            give_up("the proxy command was not approved")
        }
        ConnectError::CommandNotApproved => {
            give_up("the proxy command needs approving; choose Restart to see it")
        }
        ConnectError::ProxyCommand(e) => Outcome::GiveUp(format!("proxy command: {e}")),
        ConnectError::Ssh(SshError::Disconnected) => {
            Outcome::Retry("the server closed the connection".into())
        }
        ConnectError::Ssh(SshError::Io(e)) | ConnectError::Io(e) => {
            Outcome::Retry(format!("could not connect: {e}"))
        }
    }
}

fn forwards_of(target: &Target) -> Vec<PortForward> {
    match target {
        Target::Remote { forwards, .. } => forwards.clone(),
        Target::Local => Vec::new(),
    }
}

fn signs_in_with_agent(target: &Target) -> bool {
    match target {
        Target::Remote { settings, .. } => matches!(
            &settings.credential.value,
            ResolvedCredential::Saved(c) | ResolvedCredential::Own(c)
                if matches!(c.kind, CredentialKind::Agent { .. })
        ),
        Target::Local => false,
    }
}

/// Answers no question: reconnects never ask the user anything. A proxy
/// command approved before (as the first prompter knows) still runs.
struct Unattended(Arc<dyn CredentialPrompter>);

impl Prompter for Unattended {
    fn keyboard_interactive(
        &self,
        _: String,
        _: String,
        _: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        Box::pin(async { None })
    }

    fn confirm_host_key(&self, _: HostKeyStatus) -> BoxFuture<'static, bool> {
        Box::pin(async { false })
    }
}

impl CredentialPrompter for Unattended {
    fn ask_credentials(
        &self,
        _: &Host,
        _: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        Box::pin(async { None })
    }

    fn command_trusted(&self, command: &str) -> bool {
        self.0.command_trusted(command)
    }

    fn forward_trusted(&self, host: HostId, forward: &PortForward) -> bool {
        self.0.forward_trusted(host, forward)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_then_repeat() {
        let secs: Vec<u64> = (0..8).map(|a| retry_delay(a).as_secs()).collect();
        assert_eq!(secs, [1, 2, 5, 10, 30, 30, 30, 30]);
        assert_eq!(retry_delay(u32::MAX).as_secs(), 30);
    }

    #[test]
    fn sleep_is_noticed() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        // Awake: wall and monotonic time agree.
        assert!(!slept(
            t0,
            t0 + Duration::from_secs(1),
            Duration::from_secs(1)
        ));
        // A small drift is not sleep.
        assert!(!slept(
            t0,
            t0 + Duration::from_secs(3),
            Duration::from_secs(1)
        ));
        // Ten minutes of wall time in one second of monotonic time.
        assert!(slept(
            t0,
            t0 + Duration::from_secs(600),
            Duration::from_secs(1)
        ));
        // The clock set back is not sleep.
        assert!(!slept(
            t0 + Duration::from_secs(600),
            t0,
            Duration::from_secs(1)
        ));
    }

    #[test]
    fn what_is_retried() {
        let retried = |e: ConnectError| matches!(failure(&e, false), Outcome::Retry(_));
        assert!(retried(ConnectError::Io("timed out".into())));
        assert!(retried(ConnectError::Ssh(SshError::Io("refused".into()))));
        assert!(retried(ConnectError::Ssh(SshError::Disconnected)));
        assert!(!retried(ConnectError::Ssh(SshError::AuthFailed)));
        assert!(!retried(ConnectError::Ssh(SshError::HostKeyRejected)));
        assert!(!retried(ConnectError::Ssh(SshError::HostKeyMismatch {
            expected: "a".into(),
            got: "b".into(),
        })));
        assert!(!retried(ConnectError::Cancelled));
        assert!(!retried(ConnectError::MissingSavedCredential));
        assert!(!retried(ConnectError::NotAvailableYet(Protocol::Telnet)));
        // At a jump host: the same, named.
        let at = |e: ConnectError| ConnectError::Jump {
            host: "bastion".into(),
            error: Box::new(e),
        };
        assert!(retried(at(ConnectError::Io("timed out".into()))));
        match failure(&at(ConnectError::Ssh(SshError::AuthFailed)), false) {
            Outcome::GiveUp(t) => assert_eq!(t, "the server rejected the sign-in (at bastion)"),
            _ => panic!("retried"),
        }
    }

    #[test]
    fn a_reconnect_that_needs_the_user_says_so() {
        let text = |e: ConnectError, attended| match failure(&e, attended) {
            Outcome::GiveUp(t) => t,
            _ => panic!("retried"),
        };
        assert_eq!(text(ConnectError::Cancelled, true), "cancelled");
        assert!(text(ConnectError::Cancelled, false).contains("needs a password"));
        assert!(
            text(ConnectError::Ssh(SshError::HostKeyRejected), false).contains("choose Restart")
        );
    }

    /// Always locked: the tunnel waits until stopped.
    struct LockedSource;

    impl TargetSource for LockedSource {
        fn fetch(&self) -> BoxFuture<'static, Fetched> {
            Box::pin(async { Fetched::Locked })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_ends_a_wait() {
        let (report, _) = watch::channel(TunnelReport::new(&[]));
        let (stop_tx, stop_rx) = watch::channel(false);
        let mut run = Run {
            report,
            stop: stop_rx,
            nudge: Arc::new(Notify::new()),
            source: Arc::new(LockedSource),
            last_up: None,
        };
        let waiting = tokio::spawn(async move { run.fetch(&None).await.is_err() });
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert!(
            !waiting.is_finished(),
            "locked waits until nudged or stopped"
        );
        stop_tx.send(true).unwrap();
        assert!(waiting.await.unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn a_nudge_cuts_a_wait_short() {
        let (report, _) = watch::channel(TunnelReport::new(&[]));
        let (_stop_tx, stop_rx) = watch::channel(false);
        let nudge = Arc::new(Notify::new());
        let mut run = Run {
            report,
            stop: stop_rx,
            nudge: nudge.clone(),
            source: Arc::new(LockedSource),
            last_up: None,
        };
        let start = Instant::now();
        let waiting = tokio::spawn(async move { run.wait(Some(Duration::from_secs(30))).await });
        tokio::time::sleep(Duration::from_secs(2)).await;
        nudge.notify_waiters();
        assert!(waiting.await.unwrap());
        assert!(start.elapsed() < Duration::from_secs(30));
    }
}
