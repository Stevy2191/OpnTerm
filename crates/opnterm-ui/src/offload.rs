// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs slow blocking work (Argon2 key derivation, export encryption) off
//! the GPUI main thread. The app installs an [`Offload`] that hands jobs to
//! its tokio runtime; without one (tests) a plain thread is used.

use std::sync::Arc;

use gpui::{App, Global};

/// Runs one boxed blocking job.
pub type Spawner = Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>;

/// Where blocking jobs run.
#[derive(Clone)]
pub struct Offload(pub Spawner);

impl Global for Offload {}

/// Runs `job` off the main thread; the receiver yields its result once
/// (or closes if the job panicked).
pub fn offload<T: Send + 'static>(
    cx: &App,
    job: impl FnOnce() -> T + Send + 'static,
) -> async_channel::Receiver<T> {
    let (tx, rx) = async_channel::bounded(1);
    let run: Box<dyn FnOnce() + Send> = Box::new(move || {
        let _ = tx.send_blocking(job());
    });
    match cx.try_global::<Offload>() {
        Some(o) => (o.0)(run),
        None => {
            std::thread::spawn(run);
        }
    }
    rx
}
