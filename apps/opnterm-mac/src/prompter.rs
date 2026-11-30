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
    /// The unknown host key the user trusted, once the handshake has
    /// verified it (see [`Prompter::host_key_verified`]).
    trusted: Arc<Mutex<Option<KnownHostEntry>>>,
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
        }
    }

    /// The host key the user trusted during this connection, for saving.
    /// Set once the handshake has finished with it, so it is there even when
    /// signing in failed afterwards, and never for a handshake that failed.
    pub fn trusted_key(&self) -> Option<KnownHostEntry> {
        self.trusted.lock().ok().and_then(|t| t.clone())
    }

    fn ask<T: Send + 'static>(
        &self,
        make: impl FnOnce(oneshot::Sender<T>) -> PromptRequest,
    ) -> BoxFuture<'static, Option<T>> {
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
            *t = Some(entry.clone());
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
        assert!(p.trusted_key().is_none());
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
        assert!(p.trusted_key().is_none());
        // Once the handshake has verified the key, it is kept for saving.
        p.host_key_verified(&KnownHostEntry {
            host: "h".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: "SHA256:x".into(),
        });
        assert_eq!(p.trusted_key().unwrap().fingerprint_sha256, "SHA256:x");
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
}
