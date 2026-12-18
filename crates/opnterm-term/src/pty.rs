// SPDX-License-Identifier: GPL-3.0-or-later
//! Local PTY sessions backed by `portable-pty`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput, TermSize};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::sync::mpsc;

const EVENT_CAPACITY: usize = 256;
const INPUT_CAPACITY: usize = 64;
const KILL_GRACE: Duration = Duration::from_secs(2);
const DEFAULT_SHELL: &str = "/bin/zsh";

#[derive(Debug)]
pub enum PtyError {
    Open(String),
    Spawn(String),
    Io(String),
}

impl std::fmt::Display for PtyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PtyError::Open(e) => write!(f, "failed to open pty: {e}"),
            PtyError::Spawn(e) => write!(f, "failed to spawn shell: {e}"),
            PtyError::Io(e) => write!(f, "pty io error: {e}"),
        }
    }
}

impl std::error::Error for PtyError {}

/// Returns `env_shell` if it is non-empty and exists, otherwise `/bin/zsh`
/// (on Windows: PowerShell 7 if installed, else Windows PowerShell).
pub fn resolve_shell(env_shell: Option<&str>) -> PathBuf {
    match env_shell {
        Some(s) if !s.is_empty() && Path::new(s).exists() => PathBuf::from(s),
        _ if cfg!(windows) => windows_shell(std::env::var_os("PATH").as_deref()),
        _ => PathBuf::from(DEFAULT_SHELL),
    }
}

/// `pwsh.exe` when it is on `path`, else `powershell.exe` (always there).
fn windows_shell(path: Option<&std::ffi::OsStr>) -> PathBuf {
    let pwsh = path
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .map(|d| d.join("pwsh.exe"))
        .find(|p| p.is_file());
    pwsh.unwrap_or_else(|| PathBuf::from("powershell.exe"))
}

/// The arguments that start `shell` as a login shell: `-l` for a Unix
/// shell; PowerShell has no login mode (`-NoLogo` hides its banner), and
/// `cmd.exe` takes none.
pub fn login_args(shell: &Path) -> &'static [&'static str] {
    let name = shell
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match name.as_str() {
        "pwsh" | "powershell" => &["-NoLogo"],
        "cmd" => &[],
        _ => &["-l"],
    }
}

fn pty_size(size: TermSize) -> PtySize {
    PtySize {
        rows: size.rows,
        cols: size.cols,
        pixel_width: size.px_width,
        pixel_height: size.px_height,
    }
}

pub fn spawn_local(
    shell: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    size: TermSize,
) -> Result<SessionHandle, PtyError> {
    let pair = native_pty_system()
        .openpty(pty_size(size))
        .map_err(|e| PtyError::Open(e.to_string()))?;

    let mut cmd = CommandBuilder::new(shell);
    cmd.args(args);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if let Some(cwd) = cwd {
        cmd.cwd(cwd);
    }

    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| PtyError::Spawn(e.to_string()))?;
    drop(pair.slave);

    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| PtyError::Io(e.to_string()))?;
    let mut writer = pair
        .master
        .take_writer()
        .map_err(|e| PtyError::Io(e.to_string()))?;
    let mut killer = child.clone_killer();
    let pid = child.process_id();
    let exited = Arc::new(AtomicBool::new(false));
    let exited_reader = exited.clone();
    let master = pair.master;

    let (event_tx, event_rx) = mpsc::channel(EVENT_CAPACITY);
    let (input_tx, mut input_rx) = mpsc::channel::<SessionInput>(INPUT_CAPACITY);

    // Reader: drain to EOF, then report the exit once.
    std::thread::Builder::new()
        .name("opnterm-pty-reader".into())
        .spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let data = Bytes::copy_from_slice(&buf[..n]);
                        if event_tx.blocking_send(SessionEvent::Data(data)).is_err() {
                            // Receiver gone: nobody is listening, stop the child.
                            let _ = child.kill();
                            let _ = child.wait();
                            exited_reader.store(true, Ordering::SeqCst);
                            return;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    // EIO is how Linux reports the slave side closing.
                    Err(_) => break,
                }
            }
            let waited = child.wait();
            exited_reader.store(true, Ordering::SeqCst);
            let reason = match waited {
                Ok(status) => CloseReason::Exited(i32::try_from(status.exit_code()).ok()),
                Err(e) => CloseReason::Error(e.to_string()),
            };
            let _ = event_tx.blocking_send(SessionEvent::Closed { reason });
        })
        .map_err(|e| PtyError::Io(e.to_string()))?;

    // Writer: owns the master so it can resize.
    std::thread::Builder::new()
        .name("opnterm-pty-writer".into())
        .spawn(move || {
            while let Some(msg) = input_rx.blocking_recv() {
                match msg {
                    SessionInput::Data(d) => {
                        if writer.write_all(&d).and_then(|_| writer.flush()).is_err() {
                            break;
                        }
                    }
                    SessionInput::Resize(s) => {
                        let _ = master.resize(pty_size(s));
                    }
                    SessionInput::Close => break,
                }
            }
            // Input side dropped or closed: make sure the child does not linger.
            terminate(&mut *killer, pid, &exited);
        })
        .map_err(|e| PtyError::Io(e.to_string()))?;

    Ok(SessionHandle {
        events: event_rx,
        input: input_tx,
    })
}

/// SIGHUP the child, then SIGKILL it if it has not been reaped within the
/// grace period. Never signals once the reader has reaped the child (the pid
/// could have been reused).
fn terminate(killer: &mut dyn portable_pty::ChildKiller, pid: Option<u32>, exited: &AtomicBool) {
    if exited.load(Ordering::SeqCst) {
        return;
    }
    let _ = killer.kill();
    let deadline = Instant::now() + KILL_GRACE;
    while Instant::now() < deadline {
        if exited.load(Ordering::SeqCst) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if exited.load(Ordering::SeqCst) {
        return;
    }
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        use nix::sys::signal::{Signal, kill, killpg};
        use nix::unistd::Pid;
        let pid = Pid::from_raw(pid);
        // The child is a session leader, so its pid is also its process group.
        let _ = killpg(pid, Signal::SIGKILL);
        let _ = kill(pid, Signal::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = pid;
}
