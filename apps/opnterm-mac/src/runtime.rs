// SPDX-License-Identifier: GPL-3.0-or-later
//! The tokio runtime that runs all network and PTY work, bridged to GPUI.

use std::future::Future;
use std::sync::Arc;

use gpui::{App, AsyncApp, Global, Task};

/// One multi-threaded tokio runtime, created at startup and installed as a
/// GPUI global. Results come back to the GPUI main thread through an
/// `async_channel` drained by `cx.spawn`.
pub struct Runtime {
    /// Always `Some` until dropped.
    rt: Option<tokio::runtime::Runtime>,
}

impl Global for Runtime {}

impl Drop for Runtime {
    /// Quitting never waits for tasks: a blocking PTY or network task may
    /// never finish on its own.
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

impl Runtime {
    pub fn new() -> std::io::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("opnterm-tokio")
            .build()?;
        Ok(Runtime { rt: Some(rt) })
    }

    /// Runs `fut` on the tokio runtime.
    pub fn spawn<F>(&self, fut: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.handle().spawn(fut)
    }

    /// A spawner for blocking jobs on this runtime's blocking pool (key
    /// derivation, export encryption), for `opnterm_ui::Offload`.
    pub fn blocking_spawner(&self) -> opnterm_ui::Spawner {
        let handle = self.handle().clone();
        Arc::new(move |job| {
            handle.spawn_blocking(job);
        })
    }

    /// A spawner for futures on this runtime (network calls from views),
    /// for `opnterm_ui::AsyncRuntime`.
    pub fn async_spawner(&self) -> opnterm_ui::offload::AsyncSpawner {
        let handle = self.handle().clone();
        Arc::new(move |fut| {
            handle.spawn(fut);
        })
    }

    fn handle(&self) -> &tokio::runtime::Handle {
        self.rt
            .as_ref()
            .expect("runtime is only taken on drop")
            .handle()
    }

    /// Runs `fut` on the tokio runtime and returns a channel that yields its
    /// output once. The channel closes without a value if `fut` panics.
    pub fn spawn_channel<F>(&self, fut: F) -> async_channel::Receiver<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let (tx, rx) = async_channel::bounded(1);
        self.spawn(async move {
            // The receiver may be gone (e.g. the window closed); nothing to do.
            let _ = tx.send(fut.await).await;
        });
        rx
    }

    /// Runs `fut` on tokio, then `then` with its output on the GPUI main
    /// thread. The task yields `None` if `fut` panicked or the app quit.
    pub fn spawn_bridged<F, R>(
        &self,
        cx: &App,
        fut: F,
        then: impl FnOnce(F::Output, &mut App) -> R + 'static,
    ) -> Task<Option<R>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
        R: 'static,
    {
        let rx = self.spawn_channel(fut);
        cx.spawn(async move |cx: &mut AsyncApp| {
            let value = rx.recv().await.ok()?;
            Some(cx.update(|cx| then(value, cx)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_channel_delivers_from_runtime_thread() {
        let rt = Runtime::new().unwrap();
        let rx = rt.spawn_channel(async {
            tokio::task::yield_now().await;
            std::thread::current().name().map(str::to_owned)
        });
        assert_eq!(
            rx.recv_blocking().unwrap().as_deref(),
            Some("opnterm-tokio")
        );
        assert!(rx.recv_blocking().is_err(), "yields exactly once");
    }

    #[test]
    fn drop_does_not_wait_for_blocking_tasks() {
        let rt = Runtime::new().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (started_tx, started) = std::sync::mpsc::channel::<()>();
        rt.spawn(async move {
            // Blocks until the test ends, like a pty read that never returns.
            let _ = tokio::task::spawn_blocking(move || {
                let _ = started_tx.send(());
                rx.recv()
            })
            .await;
        });
        started.recv().unwrap();
        let start = std::time::Instant::now();
        drop(rt);
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        drop(tx);
    }

    #[test]
    fn blocking_jobs_run_on_the_runtime() {
        let rt = Runtime::new().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        (rt.blocking_spawner())(Box::new(move || {
            let _ = tx.send(std::thread::current().name().map(str::to_owned));
        }));
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .as_deref(),
            Some("opnterm-tokio")
        );
    }

    #[test]
    fn spawn_channel_closes_on_panic() {
        let rt = Runtime::new().unwrap();
        let rx = rt.spawn_channel(async {
            if true {
                panic!("boom");
            }
        });
        assert!(rx.recv_blocking().is_err());
    }
}
