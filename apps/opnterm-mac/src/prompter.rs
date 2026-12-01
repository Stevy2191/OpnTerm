// SPDX-License-Identifier: GPL-3.0-or-later
//! The connection prompter: questions asked on the tokio side travel to the
//! GPUI main thread as [`PromptRequest`]s and are shown as dialogs; the
//! answer comes back on a oneshot channel. A dialog closed without an
//! answer (or a window that is gone) counts as "cancel".

use std::sync::{Arc, Mutex};

use futures::future::BoxFuture;
use opnterm_connect::CredentialPrompter;
use opnterm_core::model::Host;
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret;
use opnterm_ssh::client::Prompter;
use opnterm_ssh::known_hosts::HostKeyStatus;
use opnterm_ui::PromptRequest;
use tokio::sync::oneshot;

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
    /// Asks nothing: every question is answered "no" at once (automatic
    /// reconnects).
    unattended: bool,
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
            unattended: false,
        }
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
            unattended: true,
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
        _host: &Host,
        username_hint: Option<String>,
    ) -> BoxFuture<'static, Option<(String, Secret)>> {
        let host = self.host_label.clone();
        let username = username_hint.or_else(|| self.username_hint.clone());
        let fut = self.ask(|reply| PromptRequest::Credentials {
            host,
            username,
            reply,
        });
        Box::pin(async move { fut.await.flatten() })
    }

    /// A jump host's questions are titled with its name; host keys it
    /// trusts are saved with the rest.
    fn for_hop(&self, name: &str) -> Option<Arc<dyn CredentialPrompter>> {
        Some(Arc::new(GpuiPrompter {
            requests: self.requests.clone(),
            host_label: name.to_string(),
            username_hint: None,
            trusted: self.trusted.clone(),
            unattended: self.unattended,
        }))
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
        let answer = block(async move {
            let ui = async {
                match rx.recv().await.unwrap() {
                    PromptRequest::Credentials {
                        host,
                        username,
                        reply,
                    } => {
                        assert_eq!(host, "sw1");
                        assert_eq!(username.as_deref(), Some("admin"));
                        reply.send(Some(("bob".into(), Secret::from("pw")))).ok();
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
