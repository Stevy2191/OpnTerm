// SPDX-License-Identifier: GPL-3.0-or-later
//! Ping on Windows, through the system's own echo function (no
//! administrator rights). Compiled on Windows only.
#![cfg(windows)]

use std::net::Ipv4Addr;
use std::time::Duration;

use opnterm_scan::*;

#[tokio::test(flavor = "multi_thread")]
async fn windows_pings_this_computer() {
    let reply = tokio::time::timeout(
        Duration::from_secs(2),
        ping(Ipv4Addr::LOCALHOST, 1, Duration::from_millis(1500)),
    )
    .await
    .expect("the ping came back within 2 s")
    .expect("ping is available on Windows");
    assert!(reply.is_some(), "127.0.0.1 answers ping");

    let opts = ScanOptions {
        connect_timeout: Duration::from_millis(300),
        ping_wait: Duration::from_millis(500),
        resolve_names: false,
        ..ScanOptions::default()
    }
    .with_ports(vec![1]);
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    scan(vec![Ipv4Addr::LOCALHOST], opts, tx).await;
    let mut available = None;
    while let Ok(ev) = rx.try_recv() {
        if let ScanEvent::Finished { ping_available, .. } = ev {
            available = Some(ping_available);
        }
    }
    assert_eq!(available, Some(true));
}
