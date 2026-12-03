// SPDX-License-Identifier: GPL-3.0-or-later
//! Noticing that the computer slept: the wall clock keeps running while it
//! sleeps, the monotonic clock does not. Used by SSH tunnels and WireGuard
//! networks to reconnect or re-handshake once, right after a wake.

use std::time::{Duration, SystemTime};

/// The wall clock running this far ahead of the monotonic clock means the
/// computer just woke.
pub const SLEPT: Duration = Duration::from_secs(5);

/// The time between two wall-clock readings ran ahead of the monotonic
/// time between them: the computer slept in between. A clock set back is
/// not sleep.
pub fn slept(before: SystemTime, after: SystemTime, monotonic: Duration) -> bool {
    after
        .duration_since(before)
        .is_ok_and(|wall| wall > monotonic + SLEPT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_is_noticed() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        // Awake: wall and monotonic time agree.
        assert!(!slept(
            t0,
            t0 + Duration::from_secs(1),
            Duration::from_secs(1)
        ));
        // A small drift is not sleep.
        assert!(!slept(
            t0,
            t0 + Duration::from_secs(3),
            Duration::from_secs(1)
        ));
        // Ten minutes of wall time in one second of monotonic time.
        assert!(slept(
            t0,
            t0 + Duration::from_secs(600),
            Duration::from_secs(1)
        ));
        // The clock set back is not sleep.
        assert!(!slept(
            t0 + Duration::from_secs(600),
            t0,
            Duration::from_secs(1)
        ));
    }
}
