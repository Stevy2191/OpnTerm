// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]
//! `opnterm-server` entry point: environment -> Config, logging, run.

use opnterm_server::Config;
use std::net::{Ipv4Addr, SocketAddr};

fn main() {
    // Files we create (database, -wal/-shm, journals) are private to this user.
    #[cfg(unix)]
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o077));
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
        let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, config.port));
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        opnterm_server::serve(config, listener).await
    });
    if let Err(e) = result {
        fail(&e);
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("opnterm-server: {msg}");
    std::process::exit(1);
}
