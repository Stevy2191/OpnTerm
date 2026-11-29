// SPDX-License-Identifier: GPL-3.0-or-later
//! The tokio runtime that runs all network and PTY work, bridged to GPUI.

use std::future::Future;

use gpui::{App, AsyncApp, Global, Task};

/// One multi-threaded tokio runtime, created at startup and installed as a
/// GPUI global. Results come back to the GPUI main thread through an
/// `async_channel` drained by `cx.spawn`.
pub struct Runtime {
    rt: tokio::runtime::Runtime,
}

impl Global for Runtime {}

impl Runtime {
    pub fn new() -> std::io::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("opnterm-tokio")
            .build()?;
        Ok(Runtime { rt })
    }

    /// Runs `fut` on the tokio runtime.
    pub fn spawn<F>(&self, fut: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.rt.spawn(fut)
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
            cx.update(|cx| then(value, cx)).ok()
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
