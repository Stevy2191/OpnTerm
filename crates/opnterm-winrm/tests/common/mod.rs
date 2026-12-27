// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(dead_code)]
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use opnterm_winrm::{BoxFuture, Dial, Io};
use tokio::net::TcpStream;

/// Dials a listener of the test, whatever name the host has.
pub struct TestDial {
    pub to: Mutex<SocketAddr>,
    pub calls: AtomicUsize,
}

impl TestDial {
    pub fn new(to: SocketAddr) -> Arc<Self> {
        Arc::new(Self {
            to: Mutex::new(to),
            calls: AtomicUsize::new(0),
        })
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Dial for TestDial {
    fn dial(&self) -> BoxFuture<'static, std::io::Result<Box<dyn Io>>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let to = *self.to.lock().unwrap();
        Box::pin(async move { Ok(Box::new(TcpStream::connect(to).await?) as Box<dyn Io>) })
    }
}
