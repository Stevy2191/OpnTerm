// SPDX-License-Identifier: GPL-3.0-or-later
//! The connection prompter: questions asked on the tokio side travel to the
//! GPUI main thread as [`PromptRequest`]s and are shown as dialogs; the
//! answer comes back on a oneshot channel. A dialog closed without an
//! answer (or a window that is gone) counts as "cancel".

use std::sync::{Arc, Mutex, OnceLock};

use futures::future::BoxFuture;
use opnterm_connect::CredentialPrompter;
use opnterm_core::forward::PortForward;
use opnterm_core::ids::HostId;
use opnterm_core::model::Host;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::save_login::{SaveFor, TypedLogin};
use opnterm_core::secret::Secret;
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;
use opnterm_state::approvals::Approvals;
use opnterm_ui::PromptRequest;
use tokio::sync::oneshot;

/// What was approved on this computer (proxy commands, forwards), set once
/// the data folder is known ([`init_approvals`]).
static APPROVED: OnceLock<Arc<Approvals>> = OnceLock::new();

/// Loads the approvals from the data folder.
pub fn init_approvals(data_dir: &std::path::Path) {
    let _ = APPROVED.set(Arc::new(Approvals::load(data_dir)));
}

/// The approvals (none, kept in memory, before [`init_approvals`]).
pub(crate) fn approvals() -> Arc<Approvals> {
    APPROVED
        .get_or_init(|| Arc::new(Approvals::in_memory()))
        .clone()
}

/// One forward in the approval question: what it does, in words.
fn forward_question_line(f: &PortForward) -> String {
    let who = if f.is_remote() {
        if f.allow_others {
            "anyone who can reach the server"
        } else {
            "programs on the server"
        }
    } else {
        "other computers on your networks"
    };
    format!("{} ({who} can use it)", f.describe())
}

pub struct GpuiPrompter {
    requests: async_channel::Sender<PromptRequest>,
    /// Shown in dialog titles.
    host_label: String,
    /// Prefill for the username when the connection does not give one.
    username_hint: Option<String>,
    /// The unknown host keys the user trusted (the host's and any jump
    /// host's), once each handshake has verified them (see
    /// [`Prompter::host_key_verified`]). Shared with the jump hosts' copies.
    trusted: Arc<Mutex<Vec<KnownHostEntry>>>,
    /// What was approved on this computer.
    approvals: Arc<Approvals>,
    /// Asks nothing: every question is answered "no" at once (automatic
    /// reconnects).
    unattended: bool,
    /// Whether the login question offers to save what is typed.
    can_save: bool,
    /// A login typed and to be saved, until it is known to work.
    typed: Arc<Mutex<Option<TypedLogin>>>,
}

impl GpuiPrompter {
    pub fn new(
        requests: async_channel::Sender<PromptRequest>,
        host_label: String,
        username_hint: Option<String>,
    ) -> Self {
        GpuiPrompter {
            requests,
            host_label,
            username_hint,
            trusted: Arc::default(),
            approvals: approvals(),
            unattended: false,
            can_save: true,
            typed: Arc::default(),
        }
    }

    /// The login question does not offer to save (a test in the host's
    /// editor, which saves the host itself).
    pub fn without_saving(mut self) -> GpuiPrompter {
        self.can_save = false;
        self
    }

    /// The same prompter, asking nothing: a password, a host key or any
    /// other question is answered "no" at once, so the connection fails
    /// instead (for automatic reconnects).
    pub fn unattended(&self) -> GpuiPrompter {
        GpuiPrompter {
            requests: self.requests.clone(),
            host_label: self.host_label.clone(),
            username_hint: self.username_hint.clone(),
            trusted: self.trusted.clone(),
            approvals: self.approvals.clone(),
            unattended: true,
            can_save: false,
            typed: Arc::default(),
        }
    }

    /// The host keys the user trusted during this connection (the host's
    /// and any jump host's) and not taken yet, for saving. Each is there
    /// once its handshake has finished with it, even when signing in failed
    /// afterwards, and never for a handshake that failed.
    pub fn take_trusted_keys(&self) -> Vec<KnownHostEntry> {
        self.trusted
            .lock()
            .map(|mut t| std::mem::take(&mut *t))
            .unwrap_or_default()
    }

    fn ask<T: Send + 'static>(
        &self,
        make: impl FnOnce(oneshot::Sender<T>) -> PromptRequest,
    ) -> BoxFuture<'static, Option<T>> {
        if self.unattended {
            return Box::pin(async { None });
        }
        let (reply, answer) = oneshot::channel();
        let req = make(reply);
        let tx = self.requests.clone();
        Box::pin(async move {
            tx.send(req).await.ok()?;
            answer.await.ok()
        })
    }
}

impl Prompter for GpuiPrompter {
    fn keyboard_interactive(
        &self,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<Secret>>> {
        let host = self.host_label.clone();
        let fut = self.ask(|reply| PromptRequest::KeyboardInteractive {
            host,
            name,
            instructions,
            prompts,
            reply,
        });
        Box::pin(async move { fut.await.flatten() })
    }

    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool> {
        // Only unknown keys are asked about; a changed key is an error
        // shown in the tab (Task 23 adds the Replace flow).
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
        let fut = self.ask(|reply| PromptRequest::HostKey {
            host,
            port,
            algorithm,
            fingerprint,
            other_key_types,
            reply,
        });
        Box::pin(async move { fut.await.unwrap_or(false) })
    }

    fn host_key_verified(&self, entry: &KnownHostEntry) {
        if let Ok(mut t) = self.trusted.lock() {
            t.push(entry.clone());
        }
    }
}

impl CredentialPrompter for GpuiPrompter {
    fn ask_credentials(
        &self,
        host: &Host,
        username_hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        let id = host.id;
        let host = self.host_label.clone();
        let username = username_hint.or_else(|| self.username_hint.clone());
        let fut = self.ask(|reply| PromptRequest::Credentials {
            host,
            save_on: self.can_save.then_some(id),
            username,
            reply,
        });
        let typed = self.typed.clone();
        Box::pin(async move {
            let (username, password, save) = fut.await.flatten()?;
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
        if let Some(t) = typed.filter(|t| t.host == host) {
            // Unbounded: full never happens, and a closed window saves nothing.
            let _ = self.requests.try_send(PromptRequest::SaveLogin(t));
        }
    }

    /// A jump host's questions are titled with its name; host keys it
    /// trusts are saved with the rest.
    fn for_hop(&self, name: &str) -> Option<Arc<dyn CredentialPrompter>> {
        Some(Arc::new(GpuiPrompter {
            requests: self.requests.clone(),
            host_label: name.to_string(),
            username_hint: None,
            trusted: self.trusted.clone(),
            approvals: self.approvals.clone(),
            unattended: self.unattended,
            can_save: self.can_save,
            typed: Arc::default(),
        }))
    }

    fn command_trusted(&self, command: &str) -> bool {
        self.approvals.command_approved(command)
    }

    fn forward_trusted(&self, host: HostId, forward: &PortForward) -> bool {
        self.approvals.forward_approved(host, forward)
    }

    /// Asks once about all of them; a yes is remembered on this computer.
    fn approve_forwards(
        &self,
        host_name: &str,
        host: HostId,
        forwards: &[PortForward],
    ) -> BoxFuture<'static, bool> {
        if forwards
            .iter()
            .all(|f| self.approvals.forward_approved(host, f))
        {
            return Box::pin(async { true });
        }
        let shown = forwards.iter().map(forward_question_line).collect();
        let fut = self.ask(|reply| PromptRequest::Forwards {
            host: host_name.to_string(),
            forwards: shown,
            reply,
        });
        let approvals = self.approvals.clone();
        let forwards = forwards.to_vec();
        Box::pin(async move {
            let yes = fut.await.unwrap_or(false);
            if yes && let Err(e) = approvals.approve_forwards(host, &forwards) {
                eprintln!("OpnTerm: could not save the approved forwards: {e}");
            }
            yes
        })
    }

    /// Asks once; a yes is remembered on this computer.
    fn approve_command(&self, host: &str, command: &str) -> BoxFuture<'static, bool> {
        if self.approvals.command_approved(command) {
            return Box::pin(async { true });
        }
        let host = host.to_string();
        let shown = command.trim().to_string();
        let fut = self.ask(|reply| PromptRequest::ProxyCommand {
            host,
            command: shown,
            reply,
        });
        let approvals = self.approvals.clone();
        let command = command.to_string();
        Box::pin(async move {
            let yes = fut.await.unwrap_or(false);
            if yes && let Err(e) = approvals.approve_command(&command) {
                eprintln!("OpnTerm: could not save the approved command: {e}");
            }
            yes
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompter() -> (GpuiPrompter, async_channel::Receiver<PromptRequest>) {
        let (tx, rx) = async_channel::unbounded();
        (
            GpuiPrompter::new(tx, "sw1".into(), Some("admin".into())),
            rx,
        )
    }

    fn block<T>(f: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn credentials_round_trip_with_prefill() {
        let (p, rx) = prompter();
        let host_dummy = opnterm_core::model::Host {
            id: Default::default(),
            workspace: Default::default(),
            folder: None,
            name: "sw1".into(),
            protocol: opnterm_core::model::Protocol::Ssh,
            address: "10.0.0.1".into(),
            port: None,
            order_key: opnterm_core::order::OrderKey::first(),
            settings: Default::default(),
        };
        let fut = p.ask_credentials(&host_dummy, None);
        let answer = block(async {
            let ui = async {
                match rx.recv().await.unwrap() {
                    PromptRequest::Credentials {
                        host,
                        save_on,
                        username,
                        reply,
                    } => {
                        assert_eq!(save_on, Some(host_dummy.id));
                        assert_eq!(host, "sw1");
                        assert_eq!(username.as_deref(), Some("admin"));
                        reply
                            .send(Some(("bob".into(), Secret::from("pw"), SaveFor::Folder)))
                            .ok();
                    }
                    _ => panic!("wrong request"),
                }
            };
            let (a, ()) = futures::join!(fut, ui);
            a
        });
        let (user, pw) = answer.unwrap();
        assert_eq!(user, "bob");
        assert_eq!(pw.expose(), "pw");
        // Saved once it worked, and only then.
        assert!(rx.is_empty());
        p.login_worked(HostId::new());
        assert!(rx.is_empty(), "another host's login");
    }

    #[test]
    fn a_login_is_saved_only_once_it_worked() {
        let (p, rx) = prompter();
        let host = Host {
            id: HostId::new(),
            workspace: Default::default(),
            folder: None,
            name: "sw1".into(),
            protocol: opnterm_core::model::Protocol::Ssh,
            address: "10.0.0.1".into(),
            port: None,
            order_key: opnterm_core::order::OrderKey::first(),
            settings: Default::default(),
        };
        let ask = |save: SaveFor| {
            let fut = p.ask_credentials(&host, None);
            block(async {
                let ui = async {
                    if let PromptRequest::Credentials { reply, .. } = rx.recv().await.unwrap() {
                        reply
                            .send(Some(("bob".into(), Secret::from("pw"), save)))
                            .ok();
                    }
                };
                futures::join!(fut, ui).0
            })
        };
        ask(SaveFor::Host).unwrap();
        assert!(rx.is_empty(), "saved before it worked");
        p.login_worked(host.id);
        match rx.try_recv().unwrap() {
            PromptRequest::SaveLogin(t) => {
                assert_eq!((t.host, t.save), (host.id, SaveFor::Host));
                assert_eq!((t.username.as_str(), t.password.expose()), ("bob", "pw"));
            }
            _ => panic!("wrong request"),
        }
        // Once, and never when the answer was not to save.
        p.login_worked(host.id);
        ask(SaveFor::Nothing).unwrap();
        p.login_worked(host.id);
        assert!(rx.is_empty());
    }

    #[test]
    fn dropped_dialog_cancels() {
        let (p, rx) = prompter();
        let fut = p.keyboard_interactive("".into(), "".into(), vec![("Password:".into(), false)]);
        let r = block(async move {
            let ui = async {
                let req = rx.recv().await.unwrap();
                assert!(matches!(
                    &req,
                    PromptRequest::KeyboardInteractive { prompts, .. } if prompts.len() == 1 && !prompts[0].1
                ));
                drop(req);
            };
            let (a, ()) = futures::join!(fut, ui);
            a
        });
        assert!(r.is_none());
    }

    #[test]
    fn host_keys() {
        let (p, rx) = prompter();
        // A mismatch is never asked about.
        let mismatch = HostKeyStatus::Mismatch {
            expected: "a".into(),
            got: "b".into(),
        };
        assert!(!block(p.confirm_host_key(mismatch)));
        assert!(rx.is_empty());
        assert!(p.take_trusted_keys().is_empty());
        let unknown = HostKeyStatus::Unknown {
            host: "h".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint: "SHA256:x".into(),
            other_key_types: vec!["ssh-rsa".into()],
        };
        let fut = p.confirm_host_key(unknown);
        let ok = block(async move {
            let ui = async {
                if let PromptRequest::HostKey {
                    reply,
                    fingerprint,
                    other_key_types,
                    ..
                } = rx.recv().await.unwrap()
                {
                    assert_eq!(fingerprint, "SHA256:x");
                    // The dialog learns that another key type is trusted.
                    assert_eq!(other_key_types, ["ssh-rsa"]);
                    reply.send(true).ok();
                }
            };
            let (a, ()) = futures::join!(fut, ui);
            a
        });
        assert!(ok);
        // Clicking Trust alone saves nothing: the handshake may still fail.
        assert!(p.take_trusted_keys().is_empty());
        // Once the handshake has verified the key, it is kept for saving.
        p.host_key_verified(&KnownHostEntry {
            host: "h".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "SHA256:x".into(),
        });
        // A jump host's copy adds its key to the same list.
        p.for_hop("bastion")
            .unwrap()
            .host_key_verified(&KnownHostEntry {
                host: "b".into(),
                port: 22,
                algorithm: "ssh-ed25519".into(),
                fingerprint_sha256: "SHA256:y".into(),
            });
        let keys: Vec<String> = p
            .take_trusted_keys()
            .into_iter()
            .map(|k| k.fingerprint_sha256)
            .collect();
        assert_eq!(keys, ["SHA256:x", "SHA256:y"]);
        // Taken once.
        assert!(p.take_trusted_keys().is_empty());
        // Window gone: cancel.
        let (tx, rx2) = async_channel::unbounded();
        drop(rx2);
        let p2 = GpuiPrompter::new(tx, "x".into(), None);
        assert!(!block(p2.confirm_host_key(HostKeyStatus::Unknown {
            host: "h".into(),
            port: 22,
            algorithm: "a".into(),
            fingerprint: "f".into(),
            other_key_types: Vec::new(),
        })));
    }

    #[test]
    fn proxy_commands_are_asked_once() {
        let (p, rx) = prompter();
        let cmd = "nc %h %p # proxy_commands_are_asked_once";
        assert!(!p.command_trusted(cmd));
        // No: nothing is remembered.
        let fut = p.approve_command("sw1", cmd);
        let no = block(async {
            let ui = async {
                match rx.recv().await.unwrap() {
                    PromptRequest::ProxyCommand {
                        host,
                        command,
                        reply,
                    } => {
                        assert_eq!(host, "sw1");
                        assert_eq!(command, cmd);
                        reply.send(false).ok();
                    }
                    _ => panic!("wrong request"),
                }
            };
            let (a, ()) = futures::join!(fut, ui);
            a
        });
        assert!(!no);
        assert!(!p.command_trusted(cmd));
        // Yes: remembered, for the jump hosts' copies too.
        let fut = p.approve_command("sw1", cmd);
        let yes = block(async {
            let ui = async {
                if let PromptRequest::ProxyCommand { reply, .. } = rx.recv().await.unwrap() {
                    reply.send(true).ok();
                }
            };
            let (a, ()) = futures::join!(fut, ui);
            a
        });
        assert!(yes);
        assert!(p.command_trusted(cmd));
        assert!(p.for_hop("bastion").unwrap().command_trusted(cmd));
        assert!(block(p.approve_command("sw1", cmd)));
        assert!(rx.is_empty(), "asked again");
        // A changed command asks again.
        assert!(!p.command_trusted("nc %h %p # changed"));
    }

    #[test]
    fn open_forwards_are_asked_once_per_host() {
        let (p, rx) = prompter();
        let host = HostId::new();
        let remote = PortForward::remote(8080, "192.168.1.1", 80);
        assert!(!p.forward_trusted(host, &remote));
        let fut = p.approve_forwards("sw1", host, std::slice::from_ref(&remote));
        let yes = block(async {
            let ui = async {
                match rx.recv().await.unwrap() {
                    PromptRequest::Forwards {
                        host,
                        forwards,
                        reply,
                    } => {
                        assert_eq!(host, "sw1");
                        assert_eq!(
                            forwards,
                            ["Remote 8080 -> 192.168.1.1:80 (programs on the server can use it)"]
                        );
                        reply.send(true).ok();
                    }
                    _ => panic!("wrong request"),
                }
            };
            let (a, ()) = futures::join!(fut, ui);
            a
        });
        assert!(yes);
        assert!(p.forward_trusted(host, &remote));
        assert!(block(p.approve_forwards(
            "sw1",
            host,
            std::slice::from_ref(&remote)
        )));
        assert!(rx.is_empty(), "asked again");
        // Another host asks again.
        assert!(!p.forward_trusted(HostId::new(), &remote));
    }

    #[test]
    fn unattended_asks_nothing() {
        let (p, rx) = prompter();
        let quiet = p.unattended();
        assert!(!block(quiet.confirm_host_key(HostKeyStatus::Unknown {
            host: "h".into(),
            port: 22,
            algorithm: "a".into(),
            fingerprint: "f".into(),
            other_key_types: Vec::new(),
        })));
        let host = opnterm_core::model::Host {
            id: Default::default(),
            workspace: Default::default(),
            folder: None,
            name: "sw1".into(),
            protocol: opnterm_core::model::Protocol::Ssh,
            address: "10.0.0.1".into(),
            port: None,
            order_key: opnterm_core::order::OrderKey::first(),
            settings: Default::default(),
        };
        assert!(block(quiet.ask_credentials(&host, None)).is_none());
        // A jump host's copy asks nothing either.
        let hop = quiet.for_hop("bastion").unwrap();
        assert!(block(hop.ask_credentials(&host, None)).is_none());
        assert!(rx.is_empty(), "a question was sent");
    }
}
