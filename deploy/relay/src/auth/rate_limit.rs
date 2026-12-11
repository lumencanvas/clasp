//! Attempt counters for the auth endpoints, and the delay a user's logins
//! get after repeated failures.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The longest a login waits because of earlier failures against its user.
const MAX_USER_DELAY: Duration = Duration::from_secs(8);

/// How long a login for a user with `failures` failed attempts in the
/// window waits before its password is checked: nothing below `max`, then
/// 250 ms doubling per further failure, up to 8 s. A delay rather than a
/// lockout, so failures someone else causes cannot keep the owner out.
pub(super) fn user_delay(failures: u32, max: u32) -> Duration {
    if failures < max {
        return Duration::ZERO;
    }
    let doublings = (failures - max).min(5);
    (Duration::from_millis(250) * (1 << doublings)).min(MAX_USER_DELAY)
}

/// Per-key rate limiter for auth endpoints (H7, M6).
/// See pentest ADM-01: Brute-Force Login
pub(super) struct RateLimiter {
    /// key -> (attempt_count, window_start)
    attempts: HashMap<String, (u32, Instant)>,
}

impl RateLimiter {
    pub(super) fn new() -> Self {
        Self {
            attempts: HashMap::new(),
        }
    }

    /// Check if the key is currently rate-limited. Returns true if blocked.
    pub(super) fn is_blocked(&mut self, key: &str, max_attempts: u32, window: Duration) -> bool {
        let now = Instant::now();
        if let Some((count, start)) = self.attempts.get(key) {
            if now.duration_since(*start) > window {
                self.attempts.remove(key);
                return false;
            }
            *count >= max_attempts
        } else {
            false
        }
    }

    /// Record an attempt. Returns the current count.
    pub(super) fn record(&mut self, key: &str, window: Duration) -> u32 {
        let now = Instant::now();
        let entry = self.attempts.entry(key.to_string()).or_insert((0, now));
        if now.duration_since(entry.1) > window {
            *entry = (1, now);
            1
        } else {
            entry.0 += 1;
            entry.0
        }
    }

    /// Attempts recorded for `key` in the current window.
    pub(super) fn count(&self, key: &str, window: Duration) -> u32 {
        match self.attempts.get(key) {
            Some((count, start)) if start.elapsed() <= window => *count,
            _ => 0,
        }
    }

    /// Clear attempts for a key (on success).
    pub(super) fn clear(&mut self, key: &str) {
        self.attempts.remove(key);
    }

    /// Prune entries older than the window.
    pub(super) fn prune(&mut self, window: Duration) {
        let now = Instant::now();
        self.attempts
            .retain(|_, (_, start)| now.duration_since(*start) <= window);
    }
}
