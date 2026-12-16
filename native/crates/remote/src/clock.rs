//! Time for the protocol's timers (ipc.ts `timeoutDelay`, ipc.net.ts acks and keepalives), read through a trait so a
//! test advances it by hand (`testing::TestClock`) instead of sleeping.

use std::time::{Duration, Instant};

/// Monotonic time since the clock's start.
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}

/// The real clock: `Instant` since construction.
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self { start: Instant::now() }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_clock_counts_from_its_creation() {
        let clock = SystemClock::default();
        let start = clock.now();
        assert!(start < Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(20));
        assert!(clock.now() >= start + Duration::from_millis(20));
    }
}
