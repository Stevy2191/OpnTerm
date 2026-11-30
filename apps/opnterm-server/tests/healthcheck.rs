// SPDX-License-Identifier: AGPL-3.0-or-later
//! `opnterm-server --healthcheck`, as run by the container HEALTHCHECK.
mod common;

use common::*;
use std::process::{Command, Stdio};

fn healthcheck(port: &str) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_opnterm-server"))
        .arg("--healthcheck")
        .env_clear()
        .env("OPNTERM_PORT", port)
        .stdin(Stdio::null())
        .output()
        .expect("run opnterm-server --healthcheck");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn healthcheck_against_running_server() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    let port = s.base.rsplit(':').next().unwrap().to_string();
    // No secret or public URL needed: only the port.
    let (ok, err) = healthcheck(&port);
    assert!(ok, "healthcheck failed: {err}");
    // Successful health checks are not logged (they would flood the logs):
    // log a later request and wait for it, then look for /healthz.
    assert_eq!(s.get("/v1/info").0, 200);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !s.output().iter().any(|l| l.contains("/v1/info")) {
        assert!(std::time::Instant::now() < deadline, "{:?}", s.output());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        !s.output().iter().any(|l| l.contains("/healthz")),
        "{:?}",
        s.output()
    );
    s.stop();
    let (ok, err) = healthcheck(&port);
    assert!(!ok);
    assert!(err.contains("healthcheck failed"), "{err}");
}

#[test]
fn healthcheck_rejects_bad_port() {
    let (ok, err) = healthcheck("not-a-port");
    assert!(!ok);
    assert!(err.contains("OPNTERM_PORT"), "{err}");
}
