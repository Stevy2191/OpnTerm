// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use opnterm_core::session::{CloseReason, SessionEvent, SessionHandle, SessionInput, TermSize};
use opnterm_term::{resolve_shell, spawn_local};
use tokio::time::timeout;

const SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    px_width: 0,
    px_height: 0,
};

async fn collect(h: &mut SessionHandle) -> (Vec<u8>, CloseReason) {
    let mut out = Vec::new();
    timeout(Duration::from_secs(10), async {
        loop {
            match h.events.recv().await.expect("channel closed before Closed") {
                SessionEvent::Data(d) => out.extend_from_slice(&d),
                SessionEvent::Closed { reason } => return (out, reason),
            }
        }
    })
    .await
    .expect("timed out")
}

#[test]
fn shell_fallback() {
    assert_eq!(resolve_shell(None), Path::new("/bin/zsh"));
    assert_eq!(resolve_shell(Some("")), Path::new("/bin/zsh"));
    assert_eq!(resolve_shell(Some("/nope/sh")), Path::new("/bin/zsh"));
    assert_eq!(resolve_shell(Some("/bin/sh")), Path::new("/bin/sh"));
}

#[tokio::test]
async fn pty_echo() {
    let mut h = spawn_local(Path::new("/bin/sh"), &["-c", "printf hi"], None, SIZE).unwrap();
    let (data, reason) = collect(&mut h).await;
    assert!(String::from_utf8_lossy(&data).contains("hi"));
    assert_eq!(reason, CloseReason::Exited(Some(0)));
}

#[tokio::test]
async fn pty_resize_reaches_child() {
    let mut h = spawn_local(
        Path::new("/bin/sh"),
        &["-c", "sleep 1; stty size"],
        None,
        SIZE,
    )
    .unwrap();
    let new = TermSize {
        cols: 100,
        rows: 30,
        px_width: 0,
        px_height: 0,
    };
    h.input.send(SessionInput::Resize(new)).await.unwrap();
    let (data, reason) = collect(&mut h).await;
    assert!(
        String::from_utf8_lossy(&data).contains("30 100"),
        "{data:?}"
    );
    assert_eq!(reason, CloseReason::Exited(Some(0)));
}

#[tokio::test]
async fn pty_close_kills_child() {
    let mut h = spawn_local(Path::new("/bin/sh"), &["-c", "sleep 60"], None, SIZE).unwrap();
    h.input
        .send(SessionInput::Data(Bytes::from_static(b"")))
        .await
        .unwrap();
    h.input.send(SessionInput::Close).await.unwrap();
    let (_, reason) = collect(&mut h).await;
    assert!(matches!(reason, CloseReason::Exited(_)));
}

#[tokio::test]
async fn close_kills_hup_ignoring_child() {
    let mut h = spawn_local(
        Path::new("/bin/sh"),
        &["-c", "trap '' HUP; sleep 30"],
        None,
        SIZE,
    )
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    h.input.send(SessionInput::Close).await.unwrap();
    let (_, reason) = collect(&mut h).await;
    assert!(matches!(reason, CloseReason::Exited(_)));
}
