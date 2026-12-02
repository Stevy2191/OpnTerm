// SPDX-License-Identifier: GPL-3.0-or-later
//! When the page locks itself: after a while without activity, or after the
//! tab has been in the background for a while. Times are milliseconds.

/// Lock after this long without a key press, click or scroll.
pub const IDLE_MS: f64 = 15.0 * 60.0 * 1000.0;
/// Lock after the tab has been hidden this long.
pub const HIDDEN_MS: f64 = 5.0 * 60.0 * 1000.0;
/// How long a copied password or key stays on the clipboard.
pub const CLIPBOARD_CLEAR_MS: u32 = 30_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoLock {
    pub idle_ms: f64,
    pub hidden_ms: f64,
    last_activity: f64,
    hidden_since: Option<f64>,
}

impl AutoLock {
    pub fn new(now: f64) -> Self {
        AutoLock {
            idle_ms: IDLE_MS,
            hidden_ms: HIDDEN_MS,
            last_activity: now,
            hidden_since: None,
        }
    }

    pub fn activity(&mut self, now: f64) {
        self.last_activity = now;
    }

    pub fn visibility(&mut self, hidden: bool, now: f64) {
        self.hidden_since = match (hidden, self.hidden_since) {
            (true, Some(t)) => Some(t),
            (true, None) => Some(now),
            (false, _) => {
                self.last_activity = now;
                None
            }
        };
    }

    /// Checked on a timer and when the tab comes back.
    pub fn due(&self, now: f64) -> bool {
        now - self.last_activity >= self.idle_ms
            || self.hidden_since.is_some_and(|t| now - t >= self.hidden_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_and_hidden() {
        let mut l = AutoLock::new(0.0);
        assert!(!l.due(IDLE_MS - 1.0));
        assert!(l.due(IDLE_MS));
        l.activity(IDLE_MS);
        assert!(!l.due(IDLE_MS + 1.0));

        let mut l = AutoLock::new(0.0);
        l.visibility(true, 1000.0);
        l.visibility(true, 2000.0); // still hidden: keeps the first time
        assert!(!l.due(1000.0 + HIDDEN_MS - 1.0));
        assert!(l.due(1000.0 + HIDDEN_MS));
        // Coming back in time counts as activity.
        let mut l = AutoLock::new(0.0);
        l.visibility(true, 1000.0);
        l.visibility(false, 2000.0);
        assert!(!l.due(1000.0 + HIDDEN_MS));
        assert!(!l.due(2000.0 + IDLE_MS - 1.0));
    }
}
