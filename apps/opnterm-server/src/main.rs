// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]
//! `opnterm-server` entry point: environment -> Config, logging, run.

use opnterm_server::Config;
use std::net::SocketAddr;

fn main() {
    // Files we create (database, -wal/-shm, journals) are private to this user.
    #[cfg(unix)]
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o077));
    if std::env::args().nth(1).as_deref() == Some("--healthcheck") {
        healthcheck();
    }
    match std::env::args().nth(1).as_deref() {
        Some("restore") => restore(),
        Some("verify-release") => release_command(),
        Some("create-admin") => admin_command(opnterm_server::admin_cli::create_admin),
        Some("reset-admin-password") => {
            admin_command(opnterm_server::admin_cli::reset_admin_password)
        }
        _ => {}
    }
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => fail(&e),
    };
    tracing_subscriber::fmt()
        .with_writer(std::io::stdout)
        .with_ansi(false)
        .with_target(false)
        .init();
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => fail(&format!("cannot start the runtime: {e}")),
    };
    let result = rt.block_on(async {
        let addr = SocketAddr::from((config.bind, config.port));
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        opnterm_server::serve(config, listener).await
    });
    if let Err(e) = result {
        fail(&e);
    }
}

/// `--healthcheck`: exit 0 when the server on OPNTERM_PORT answers /healthz.
fn healthcheck() -> ! {
    let port = match std::env::var("OPNTERM_PORT") {
        Ok(s) if !s.trim().is_empty() => match s.trim().parse::<u16>() {
            Ok(p) => p,
            Err(_) => fail(&format!("OPNTERM_PORT must be a port number, got {s:?}")),
        },
        _ => opnterm_server::config::DEFAULT_PORT,
    };
    match opnterm_server::healthcheck(port) {
        Ok(()) => std::process::exit(0),
        Err(e) => fail(&format!("healthcheck failed: {e}")),
    }
}

/// `restore ...`: see `opnterm_server::restore`.
fn restore() -> ! {
    let args: Vec<String> = std::env::args().skip(2).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", opnterm_server::RESTORE_USAGE);
        std::process::exit(if args.is_empty() { 2 } else { 0 });
    }
    let key = match std::env::var("OPNTERM_BACKUP_KEY") {
        Ok(k) if !k.trim().is_empty() => zeroize::Zeroizing::new(k),
        _ => match read_key() {
            Ok(k) => k,
            Err(e) => fail(&format!("cannot read the backup key: {e}")),
        },
    };
    match opnterm_server::restore(&args, &key) {
        Ok(lines) => {
            for l in lines {
                println!("{l}");
            }
            std::process::exit(0);
        }
        Err(e) => fail(&e),
    }
}

/// `verify-release TAG MANIFEST SIG`: the host updater's check of a release's
/// signed image manifest. Prints the verified image digest.
fn release_command() -> ! {
    let args: Vec<String> = std::env::args().skip(2).collect();
    match opnterm_server::release::cli(&args) {
        Ok(lines) => {
            for l in lines {
                println!("{l}");
            }
            std::process::exit(0);
        }
        Err(e) => fail(&e),
    }
}

/// `create-admin ...` and `reset-admin-password`: see
/// `opnterm_server::admin_cli`. The temporary password goes to stdout only.
fn admin_command(run: fn(&[String]) -> Result<Vec<String>, String>) -> ! {
    let args: Vec<String> = std::env::args().skip(2).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        let usage = if std::env::args().nth(1).as_deref() == Some("create-admin") {
            opnterm_server::admin_cli::CREATE_USAGE
        } else {
            opnterm_server::admin_cli::RESET_USAGE
        };
        println!("{usage}");
        std::process::exit(0);
    }
    match run(&args) {
        Ok(lines) => {
            for l in lines {
                println!("{l}");
            }
            std::process::exit(0);
        }
        Err(e) => fail(&e),
    }
}

/// Asks for the backup key on the terminal without echoing it.
fn read_key() -> std::io::Result<zeroize::Zeroizing<String>> {
    use std::io::{BufRead, Write};
    eprint!("Backup key: ");
    std::io::stderr().flush()?;
    let stdin = std::io::stdin();
    #[cfg(unix)]
    let saved = {
        use nix::sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr};
        match tcgetattr(&stdin) {
            Ok(t) => {
                let mut quiet = t.clone();
                quiet.local_flags.remove(LocalFlags::ECHO);
                let _ = tcsetattr(&stdin, SetArg::TCSANOW, &quiet);
                Some(t)
            }
            Err(_) => None,
        }
    };
    let mut line = zeroize::Zeroizing::new(String::new());
    let r = stdin.lock().read_line(&mut line);
    #[cfg(unix)]
    if let Some(t) = saved {
        let _ = nix::sys::termios::tcsetattr(&stdin, nix::sys::termios::SetArg::TCSANOW, &t);
        eprintln!();
    }
    r?;
    Ok(line)
}

fn fail(msg: &str) -> ! {
    eprintln!("opnterm-server: {msg}");
    std::process::exit(1);
}
