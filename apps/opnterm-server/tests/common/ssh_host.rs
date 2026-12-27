// SPDX-License-Identifier: AGPL-3.0-or-later
//! A small SSH server on 127.0.0.1 with a host key made in the test, so
//! sessions, tunnels, checks and schedules can be tested without Docker.
//! It takes one user and password, opens a shell that answers each line
//! with `> line`, runs `exec` by looking the command up, and forwards to
//! addresses on this machine.

use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
use russh::keys::{HashAlg, PrivateKey};
use russh::server::{Auth, ChannelOpenHandle, Handler, Msg, Session, run_stream};
use russh::{Channel, ChannelId};
use std::sync::{Arc, Mutex};

pub const USER: &str = "ops";
pub const PASSWORD: &str = "pw-made-up-1";

type Reply = Arc<dyn Fn(&str) -> (String, u32) + Send + Sync>;

pub struct SshHost {
    pub port: u16,
    /// Its host key's, `SHA256:...`.
    pub fingerprint: String,
    /// The commands it was asked to run, in order.
    pub ran: Arc<Mutex<Vec<String>>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl SshHost {
    /// Runs until dropped; every command answers `ok`.
    pub fn start() -> SshHost {
        Self::with_replies(|_| ("ok\n".into(), 0))
    }

    /// `reply` gives a command's output and exit status.
    pub fn with_replies(reply: impl Fn(&str) -> (String, u32) + Send + Sync + 'static) -> SshHost {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).unwrap();
        let pair = KeypairData::Ed25519(Ed25519Keypair::from_seed(&seed));
        let key = PrivateKey::new(pair, "test").unwrap();
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let ran = Arc::new(Mutex::new(Vec::new()));
        let host = Client {
            reply: Arc::new(reply),
            ran: ran.clone(),
            line: Vec::new(),
            shells: Vec::new(),
        };
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(l.local_addr().unwrap().port()).unwrap();
                let config = Arc::new(russh::server::Config {
                    auth_rejection_time: std::time::Duration::from_millis(10),
                    auth_rejection_time_initial: Some(std::time::Duration::ZERO),
                    keys: vec![key],
                    ..Default::default()
                });
                let serve = async {
                    while let Ok((tcp, _)) = l.accept().await {
                        let (config, host) = (config.clone(), host.clone());
                        tokio::spawn(async move {
                            if let Ok(s) = run_stream(config, tcp, host).await {
                                let _ = s.await;
                            }
                        });
                    }
                };
                tokio::select! {
                    _ = serve => {}
                    _ = stopped => {}
                }
            });
        });
        SshHost {
            port: rx.recv().unwrap(),
            fingerprint,
            ran,
            stop: Some(stop),
        }
    }
}

impl Drop for SshHost {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

#[derive(Clone)]
struct Client {
    reply: Reply,
    ran: Arc<Mutex<Vec<String>>>,
    line: Vec<u8>,
    /// Channels with a shell: only these get their lines answered.
    shells: Vec<ChannelId>,
}

impl Handler for Client {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(match (user, password) {
            (USER, PASSWORD) => Auth::Accept,
            _ => Auth::reject(),
        })
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _from: &str,
        _from_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        // Only this machine: a test never leaves it.
        if host != "127.0.0.1" {
            return Ok(());
        }
        let Ok(mut to) = tokio::net::TcpStream::connect(("127.0.0.1", port as u16)).await else {
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let mut from = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
        });
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _cols: u32,
        _rows: u32,
        _px_w: u32,
        _px_h: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.shells.push(channel);
        session.channel_success(channel)?;
        session.data(channel, b"ready\r\n".to_vec())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let command = String::from_utf8_lossy(data).into_owned();
        session.channel_success(channel)?;
        let (out, status) = (self.reply)(&command);
        self.ran.lock().unwrap().push(command);
        session.data(channel, out.into_bytes())?;
        session.exit_status_request(channel, status)?;
        session.eof(channel)?;
        session.close(channel)
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.shells.contains(&channel) {
            return Ok(());
        }
        for &b in data {
            if b == b'\r' {
                let line = String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned();
                session.data(channel, format!("> {line}\r\n").into_bytes())?;
            } else if (0x20..0x7f).contains(&b) {
                self.line.push(b);
            }
        }
        Ok(())
    }
}
