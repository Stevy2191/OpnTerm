// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reaching a host from a handed-over [`Target`]: TCP to the first hop
//! (an address the relay's policy allowed), then SSH through any jump
//! hosts, with the apps' own SSH and Telnet clients.
//!
//! The server never trusts a host key it was not given: an unknown key is
//! reported back, so the person decides on their device as when connecting
//! directly. Nothing asks questions here, and the credential goes no
//! further than signing in: the [`Target`] (and its zeroizing secrets) is
//! dropped once the connection is up.

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use opnterm_core::algorithms::{AlgorithmPolicy, SshAlgorithm};
use opnterm_core::repo::KnownHostEntry;
use opnterm_core::secret::Secret as CoreSecret;
use opnterm_core::session::{SessionHandle, TermSize};
use opnterm_proto::server_sessions::{Kind, Protocol, Secret, Size, Target};
use opnterm_ssh::client::{Prompter, SshAuth, SshClient, SshConnectOptions, SshError};
use opnterm_ssh::known_hosts::{HostKeyStatus, trusted_key_types};
use opnterm_winrm::{CERT_ALGORITHM, Dial, WinRmError, WinRmOptions};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

/// Connecting to one address.
const TCP_TIMEOUT: Duration = Duration::from_secs(10);
/// The whole of connecting, through every hop, and signing in.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(45);
/// SSH keepalives, so a dropped network ends the session.
const KEEPALIVE_SECS: u32 = 30;
/// Hops at most (the host and its jump hosts).
pub const MAX_HOPS: usize = 8;
const TERM: &str = "xterm-256color";
/// Said to a Files tab on a PowerShell host.
pub const NO_FILES: &str = "Files are not available on PowerShell hosts.";

/// Why a host could not be reached, as [`StartResponse`] reports it.
///
/// [`StartResponse`]: opnterm_proto::server_sessions::StartResponse
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    HostKeyUnknown {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        other_key_types: Vec<String>,
    },
    HostKeyChanged {
        host: String,
        port: u16,
        expected: String,
        got: String,
    },
    /// Signing in failed (the credential, or questions the host asks).
    SignIn(String),
    /// A Windows host refused the login: more tries could lock the account.
    Refused(String),
    Failed(String),
}

/// A connection the session runs on.
pub struct Opened {
    /// The host's SSH connection (SSH hosts): SFTP opens channels on it.
    pub ssh: Option<Arc<SshClient>>,
    /// The terminal (terminals).
    pub session: Option<SessionHandle>,
    /// Jump hosts a Telnet or PowerShell session runs through (SSH connections keep
    /// theirs themselves): kept open as long as it is.
    pub hops: Vec<Arc<SshClient>>,
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
type Stream = Box<dyn Io>;

/// The hops of `target`, first hop first, and the host last.
pub fn chain(target: Target) -> Vec<Target> {
    let mut hops = Vec::new();
    let mut next = Some(Box::new(target));
    while let Some(mut t) = next {
        next = t.jump.take();
        hops.push(*t);
    }
    hops.reverse();
    hops
}

/// Answers no question: unknown host keys are refused (and remembered, to
/// report them), and keyboard-interactive prompts get no answer.
#[derive(Default)]
struct Refuse {
    unknown: Mutex<Option<HostKeyStatus>>,
}

impl Prompter for Refuse {
    fn keyboard_interactive(
        &self,
        _: String,
        _: String,
        prompts: Vec<(String, bool)>,
    ) -> BoxFuture<'static, Option<Vec<CoreSecret>>> {
        // A server that asks nothing in a round (some do, before success)
        // gets its empty answer; any real question ends signing in.
        let answer = prompts.is_empty().then(Vec::new);
        Box::pin(async move { answer })
    }

    fn confirm_host_key(&self, status: HostKeyStatus) -> BoxFuture<'static, bool> {
        *self.unknown.lock().unwrap_or_else(|p| p.into_inner()) = Some(status);
        Box::pin(async { false })
    }
}

fn policy(names: &[String]) -> AlgorithmPolicy {
    let enabled: std::collections::BTreeSet<SshAlgorithm> = names
        .iter()
        .filter_map(|n| serde_json::from_value(serde_json::Value::String(n.clone())).ok())
        .collect();
    if enabled.is_empty() {
        return AlgorithmPolicy::modern();
    }
    AlgorithmPolicy {
        legacy_enabled: enabled.iter().any(|a| a.is_legacy()),
        enabled,
    }
}

fn auth(secret: &Secret) -> SshAuth {
    match secret {
        Secret::Password { password } => SshAuth::Password(CoreSecret::from(password.as_str())),
        Secret::Key {
            private_key,
            passphrase,
        } => SshAuth::Key {
            pem: CoreSecret::from(private_key.as_str()),
            passphrase: passphrase.as_ref().map(|p| CoreSecret::from(p.as_str())),
        },
        // Hosts that let anyone in (or ask an empty question).
        Secret::None => SshAuth::KeyboardInteractive,
    }
}

fn known(hop: &Target) -> Vec<KnownHostEntry> {
    hop.known_hosts
        .iter()
        .map(|k| KnownHostEntry {
            host: k.host.clone(),
            port: k.port,
            algorithm: k.algorithm.clone(),
            fingerprint_sha256: k.fingerprint_sha256.clone(),
        })
        .collect()
}

/// Signs in to `hop` over `stream`.
async fn ssh(stream: Stream, hop: &Target) -> Result<SshClient, Failure> {
    let prompter = Arc::new(Refuse::default());
    let opts = SshConnectOptions {
        host: hop.address.clone(),
        port: hop.port,
        username: hop.username.clone(),
        auth: auth(&hop.secret),
        policy: policy(&hop.algorithms),
        keepalive_secs: KEEPALIVE_SECS,
        known_hosts: known(hop),
        extras: Default::default(),
    };
    match SshClient::connect(stream, opts, prompter.clone()).await {
        Ok((client, _)) => Ok(client),
        Err(SshError::HostKeyMismatch { expected, got }) => Err(Failure::HostKeyChanged {
            host: hop.address.clone(),
            port: hop.port,
            expected,
            got,
        }),
        Err(SshError::HostKeyRejected) => {
            let seen = prompter
                .unknown
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
            match seen {
                Some(HostKeyStatus::Unknown {
                    host,
                    port,
                    algorithm,
                    fingerprint,
                    other_key_types,
                }) => Err(Failure::HostKeyUnknown {
                    host,
                    port,
                    algorithm,
                    fingerprint,
                    other_key_types,
                }),
                _ => Err(Failure::Failed(format!(
                    "{}: the host key was not accepted",
                    hop.address
                ))),
            }
        }
        Err(SshError::AuthFailed) => Err(Failure::SignIn(format!(
            "{}: signing in failed (check the username and the password or key; the server \
             can't answer questions the host asks while signing in)",
            hop.address
        ))),
        Err(e) => Err(Failure::Failed(ssh_text(&hop.address, &e))),
    }
}

/// Why the SSH connection to `address` failed, in the apps' words.
fn ssh_text(address: &str, e: &SshError) -> String {
    match e {
        SshError::NoCommonAlgorithm(k) => format!(
            "{address} and OpnTerm have no {k} algorithm in common. If it is an older device, \
             edit the host and set SSH algorithms to Also older ones."
        ),
        e => format!("{address}: {e}"),
    }
}

/// Opens TCP to the first address that answers.
async fn tcp(addrs: &[SocketAddr], name: &str) -> Result<TcpStream, Failure> {
    let mut last = String::from("no address to connect to");
    for a in addrs {
        match tokio::time::timeout(TCP_TIMEOUT, TcpStream::connect(a)).await {
            Ok(Ok(s)) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Ok(Err(e)) => last = crate::relay::connect_error(&e),
            Err(_) => last = "the host did not answer in time".into(),
        }
    }
    Err(Failure::Failed(format!(
        "could not connect to {name}: {last}"
    )))
}

fn term_size(size: Size) -> TermSize {
    TermSize {
        cols: size.cols,
        rows: size.rows,
        px_width: 0,
        px_height: 0,
    }
}

/// A connection from the signed-in `hop` on to `next`.
async fn onward(conn: &SshClient, hop: &Target, next: &Target) -> Result<Stream, Failure> {
    let origin = SocketAddr::from(([127, 0, 0, 1], 0));
    match conn
        .open_direct_tcpip(&next.address, next.port, origin)
        .await
    {
        Ok(ch) => Ok(Box::new(ch)),
        Err(e) => Err(Failure::Failed(format!(
            "{} could not connect on to {}: {e:?}",
            hop.address, next.address
        ))),
    }
}

/// Makes the connections of a PowerShell session, which needs several and
/// may need more later: always to the addresses checked when it started
/// (the name is never looked up again), or through its last jump host.
struct WinRmDial {
    first: Vec<SocketAddr>,
    /// The last jump host, its place in messages, and the host.
    hop: Option<(Arc<SshClient>, String)>,
    address: String,
    port: u16,
}

impl Dial for WinRmDial {
    fn dial(&self) -> BoxFuture<'static, io::Result<Box<dyn opnterm_winrm::Io>>> {
        if let Some((conn, hop)) = self.hop.clone() {
            let (address, port) = (self.address.clone(), self.port);
            return Box::pin(async move {
                let origin = SocketAddr::from(([127, 0, 0, 1], 0));
                match conn.open_direct_tcpip(&address, port, origin).await {
                    Ok(ch) => Ok(Box::new(ch) as Box<dyn opnterm_winrm::Io>),
                    Err(e) => Err(io::Error::other(format!(
                        "{hop} could not connect on to {address}: {e:?}"
                    ))),
                }
            });
        }
        let addrs = self.first.clone();
        Box::pin(async move {
            let mut last = io::Error::from(io::ErrorKind::HostUnreachable);
            for a in addrs {
                match tokio::time::timeout(TCP_TIMEOUT, TcpStream::connect(a)).await {
                    Ok(Ok(s)) => {
                        let _ = s.set_nodelay(true);
                        return Ok(Box::new(s) as Box<dyn opnterm_winrm::Io>);
                    }
                    Ok(Err(e)) => last = e,
                    Err(_) => last = io::ErrorKind::TimedOut.into(),
                }
            }
            Err(last)
        })
    }
}

fn winrm_failure(e: WinRmError) -> Failure {
    match e {
        WinRmError::SignIn => Failure::Refused(e.to_string()),
        e => Failure::Failed(e.to_string()),
    }
}

/// Whether the certificate `got` is the one trusted for `host`.
fn certificate_ok(host: &Target, got: &str) -> Result<(), Failure> {
    let known = known(host);
    let name = host.address.trim().to_lowercase();
    let saved = known.iter().find(|k| {
        k.port == host.port && k.algorithm == CERT_ALGORITHM && k.host.trim().to_lowercase() == name
    });
    match saved {
        Some(k) if k.fingerprint_sha256.eq_ignore_ascii_case(got) => Ok(()),
        Some(k) => Err(Failure::HostKeyChanged {
            host: host.address.clone(),
            port: host.port,
            expected: k.fingerprint_sha256.clone(),
            got: got.into(),
        }),
        None => Err(Failure::HostKeyUnknown {
            other_key_types: trusted_key_types(&known, &name, host.port),
            host: name,
            port: host.port,
            algorithm: CERT_ALGORITHM.into(),
            fingerprint: got.into(),
        }),
    }
}

/// A PowerShell host that showed the certificate trusted for it; nobody has
/// signed in to it yet.
pub struct Ready {
    options: WinRmOptions,
    dial: Arc<WinRmDial>,
}

impl Ready {
    /// Runs a script in a session of its own (see [`opnterm_winrm::run_script`]).
    pub async fn run(
        self,
        body: &str,
        values: &std::collections::BTreeMap<String, String>,
        log: &mut (dyn FnMut(String) + Send),
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<Option<u32>, WinRmError> {
        opnterm_winrm::run_script(self.options, self.dial, body, values, log, stop).await
    }
}

/// Reaches the PowerShell host `target` (through its jump hosts) and checks
/// its certificate. `first` as for [`open`].
pub async fn ready(target: Target, first: &[SocketAddr]) -> Result<Ready, Failure> {
    let mut hops = chain(target);
    let host = hops.pop().expect("a chain holds the host");
    reach(&host, &hops, first).await
}

async fn reach(host: &Target, hops: &[Target], first: &[SocketAddr]) -> Result<Ready, Failure> {
    let Secret::Password { password } = &host.secret else {
        return Err(Failure::SignIn(
            "PowerShell hosts sign in with a password.".into(),
        ));
    };
    let mut via: Option<(Arc<SshClient>, String)> = None;
    for (i, hop) in hops.iter().enumerate() {
        let stream: Stream = match (&via, i) {
            (Some((conn, _)), i) if i > 0 => onward(conn, &hops[i - 1], hop).await?,
            _ => Box::new(tcp(first, &hop.address).await?),
        };
        let conn = ssh(stream, hop).await?;
        let before = via.take().map(|(c, _)| c).into_iter().collect();
        via = Some((Arc::new(conn.through(before)), hop.address.clone()));
    }
    let address = host.address.trim().to_string();
    let dial = Arc::new(WinRmDial {
        first: first.to_vec(),
        hop: via,
        address: address.clone(),
        port: host.port,
    });
    let pin = match host.winrm_http {
        true => None,
        false => {
            let got = opnterm_winrm::certificate(&*dial, &address)
                .await
                .map_err(winrm_failure)?;
            certificate_ok(host, &got)?;
            Some(got)
        }
    };
    let options = WinRmOptions {
        address,
        port: host.port,
        https: !host.winrm_http,
        username: host.username.clone(),
        domain: host.domain.clone(),
        password: CoreSecret::from(password.as_str()),
        pin,
    };
    Ok(Ready { options, dial })
}

/// [`open`] for a PowerShell host.
async fn powershell(
    host: &Target,
    hops: &[Target],
    first: &[SocketAddr],
    kind: Kind,
    size: Size,
) -> Result<Opened, Failure> {
    if kind == Kind::Files {
        return Err(Failure::Failed(NO_FILES.into()));
    }
    let Ready { options, dial } = reach(host, hops, first).await?;
    let hops = dial.hop.iter().map(|(c, _)| c.clone()).collect();
    let session = opnterm_winrm::open(options, dial, term_size(size))
        .await
        .map_err(winrm_failure)?;
    Ok(Opened {
        ssh: None,
        session: Some(session),
        hops,
    })
}

/// Connects to `target` (through its jump hosts). `first` are the first
/// hop's addresses, already checked against the relay's policy.
pub async fn open(
    target: Target,
    first: &[SocketAddr],
    kind: Kind,
    size: Size,
    command: Option<String>,
) -> Result<Opened, Failure> {
    let mut hops = chain(target);
    let host = hops.pop().expect("a chain holds the host");
    if host.protocol == Protocol::WinRm {
        return powershell(&host, &hops, first, kind, size).await;
    }
    let mut stream: Stream = Box::new(tcp(first, &hops.first().unwrap_or(&host).address).await?);
    let mut via: Vec<Arc<SshClient>> = Vec::new();
    for (i, hop) in hops.iter().enumerate() {
        let conn = ssh(stream, hop).await?;
        let next = hops.get(i + 1).unwrap_or(&host);
        stream = onward(&conn, hop, next).await?;
        let before = std::mem::take(&mut via);
        via.push(Arc::new(conn.through(before)));
    }
    drop(hops);
    let term_size = term_size(size);
    match host.protocol {
        Protocol::Telnet => {
            drop(host);
            let session = opnterm_telnet::start(stream, term_size).await;
            Ok(Opened {
                ssh: None,
                session: Some(session),
                hops: via,
            })
        }
        Protocol::WinRm => unreachable!("opened above"),
        Protocol::Ssh => {
            let conn = ssh(stream, &host).await?;
            drop(host);
            let conn = Arc::new(conn.through(via));
            let session = match kind {
                Kind::Files => None,
                Kind::Terminal => Some(
                    conn.open_shell(term_size, TERM, command.as_deref())
                        .await
                        .map_err(|e| Failure::Failed(format!("the shell did not start: {e}")))?,
                ),
            };
            Ok(Opened {
                ssh: Some(conn),
                session,
                hops: Vec::new(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::server_sessions::KnownKey;

    fn t(address: &str, jump: Option<Target>) -> Target {
        Target {
            protocol: Protocol::Ssh,
            address: address.into(),
            port: 22,
            username: "u".into(),
            secret: Secret::None,
            known_hosts: vec![KnownKey {
                host: address.into(),
                port: 22,
                algorithm: "ssh-ed25519".into(),
                fingerprint_sha256: "SHA256:x".into(),
            }],
            jump: jump.map(Box::new),
            algorithms: vec![],
            winrm_http: false,
            domain: None,
        }
    }

    #[test]
    fn no_common_algorithm_says_what_to_change() {
        let t = ssh_text("10.0.0.2", &SshError::NoCommonAlgorithm("Kex".into()));
        assert!(t.starts_with("10.0.0.2 and OpnTerm have no Kex"), "{t}");
        assert!(t.contains("Also older ones"), "{t}");
        assert_eq!(
            ssh_text("10.0.0.2", &SshError::Io("reset".into())),
            format!("10.0.0.2: {}", SshError::Io("reset".into()))
        );
    }

    fn windows(known: &[(&str, &str)]) -> Target {
        Target {
            protocol: Protocol::WinRm,
            port: 5986,
            secret: Secret::Password {
                password: "made-up".to_string().into(),
            },
            known_hosts: known
                .iter()
                .map(|(algorithm, fingerprint)| KnownKey {
                    host: "WIN-01".into(),
                    port: 5986,
                    algorithm: (*algorithm).into(),
                    fingerprint_sha256: (*fingerprint).into(),
                })
                .collect(),
            ..t("win-01", None)
        }
    }

    #[test]
    fn a_certificate_is_trusted_changed_or_unknown() {
        let host = windows(&[("ssh-ed25519", "SHA256:x"), ("x509-sha256", "ab")]);
        assert_eq!(certificate_ok(&host, "ab"), Ok(()));
        assert!(matches!(
            certificate_ok(&host, "cd"),
            Err(Failure::HostKeyChanged { expected, got, .. }) if expected == "ab" && got == "cd"
        ));
        let host = windows(&[("ssh-ed25519", "SHA256:x")]);
        assert!(matches!(
            certificate_ok(&host, "ab"),
            Err(Failure::HostKeyUnknown { algorithm, other_key_types, .. })
                if algorithm == "x509-sha256" && other_key_types == ["ssh-ed25519"]
        ));
    }

    /// Every connection goes to the addresses that were checked, whatever
    /// the host's name leads to by then.
    #[tokio::test]
    async fn powershell_never_looks_the_name_up_again() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                let _ = c.read(&mut [0; 4096]).await;
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let busy = b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = c.write_all(busy).await;
            }
        });
        let mut host = windows(&[]);
        host.address = "win-01.invalid".into();
        host.winrm_http = true;
        for n in 1..=2 {
            let size = Size { cols: 80, rows: 24 };
            let e = open(host.clone(), &[addr], Kind::Terminal, size, None).await;
            assert!(matches!(e, Err(Failure::Failed(_))));
            assert!(count.load(std::sync::atomic::Ordering::SeqCst) >= n);
        }
        // Nothing answers at the checked address: said as such.
        let size = Size { cols: 80, rows: 24 };
        let closed = SocketAddr::from(([127, 0, 0, 1], 1));
        let e = open(host, &[closed], Kind::Terminal, size, None).await;
        let Err(Failure::Failed(why)) = e else {
            panic!("it opened");
        };
        assert!(
            why.starts_with("Nothing answered on the HTTP port."),
            "{why}"
        );
    }

    #[test]
    fn the_chain_starts_at_the_first_hop() {
        let target = t("host", Some(t("inner", Some(t("outer", None)))));
        let names: Vec<String> = chain(target).into_iter().map(|h| h.address).collect();
        assert_eq!(names, ["outer", "inner", "host"]);
        assert_eq!(chain(t("only", None)).len(), 1);
    }

    #[test]
    fn algorithms_by_name() {
        assert_eq!(policy(&[]), AlgorithmPolicy::modern());
        let p = policy(&["Ed25519".into(), "SshRsaSha1".into(), "nonsense".into()]);
        assert!(p.legacy_enabled);
        assert_eq!(p.enabled.len(), 2);
        assert!(!policy(&["Ed25519".into()]).legacy_enabled);
        // The app writes them with serde, as this reads them.
        assert_eq!(
            serde_json::to_value(SshAlgorithm::Ed25519).unwrap(),
            serde_json::Value::String("Ed25519".into())
        );
    }

    #[test]
    fn unknown_keys_are_refused_and_kept() {
        let r = Refuse::default();
        let status = HostKeyStatus::Unknown {
            host: "h".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint: "SHA256:y".into(),
            other_key_types: vec![],
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert!(!rt.block_on(r.confirm_host_key(status.clone())));
        assert_eq!(r.unknown.lock().unwrap().clone(), Some(status));
        assert_eq!(
            rt.block_on(r.keyboard_interactive(String::new(), String::new(), vec![])),
            Some(vec![])
        );
        assert!(
            rt.block_on(r.keyboard_interactive(
                String::new(),
                String::new(),
                vec![("Code:".into(), true)]
            ))
            .is_none()
        );
    }
}
