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
    /// A zero timeout means auto-lock is off: never true.
    pub fn should_lock(&self, now: Instant) -> bool {
        !self.timeout.is_zero() && now.saturating_duration_since(self.last_activity) >= self.timeout
    }
}

impl Default for AutoLock {
    fn default() -> Self {
        Self::new(Self::DEFAULT_TIMEOUT)
    }
}

/// Notices that the computer slept, without any system notification: the
/// monotonic clock ([`Instant`]) stops while the machine sleeps on macOS and
/// Linux, but the wall clock ([`std::time::SystemTime`]) keeps going. When
/// the wall clock moved [`SleepDetector::GAP`] more than the monotonic one
/// between two observations, the machine was asleep in between.
///
/// A wall clock set forward by hand (or by a large time sync) looks the
/// same and also locks; that only costs an unlock.
#[derive(Debug, Clone, Copy)]
pub struct SleepDetector {
    last_mono: Instant,
    last_wall: std::time::SystemTime,
}

impl SleepDetector {
    /// More than this much unexplained wall-clock time counts as a sleep.
    pub const GAP: Duration = Duration::from_secs(30);

    pub fn new(mono: Instant, wall: std::time::SystemTime) -> Self {
        Self {
            last_mono: mono,
            last_wall: wall,
        }
    }

    /// Records an observation; true if the machine slept since the last one.
    /// A wall clock that went backwards never counts as a sleep.
    pub fn observe(&mut self, mono: Instant, wall: std::time::SystemTime) -> bool {
        let mono_passed = mono.saturating_duration_since(self.last_mono);
        let wall_passed = wall.duration_since(self.last_wall).unwrap_or_default();
        self.last_mono = mono;
        self.last_wall = wall;
        wall_passed > mono_passed + Self::GAP
    }
}
