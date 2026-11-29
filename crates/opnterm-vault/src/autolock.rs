// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::{Duration, Instant};

/// Inactivity timer for locking the vault. Time is injected for testability.
#[derive(Debug, Clone, Copy)]
pub struct AutoLock {
    timeout: Duration,
    last_activity: Instant,
}

impl AutoLock {
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15 * 60);

    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            last_activity: Instant::now(),
        }
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn touch(&mut self, now: Instant) {
        self.last_activity = now;
    }

    /// True once `timeout` has elapsed since the last activity (inclusive).
    pub fn should_lock(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_activity) >= self.timeout
    }
}

impl Default for AutoLock {
    fn default() -> Self {
        Self::new(Self::DEFAULT_TIMEOUT)
    }
}
