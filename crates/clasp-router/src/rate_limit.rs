//! Per-session rate limiting: a token bucket.
//!
//! A session may send `per_second` operations per second on average and up
//! to `burst` at once, so a controller that sends 60 updates a second, or
//! a client that sends a BUNDLE of many writes now and then, is not cut
//! off, while a client that floods is. A BUNDLE costs one token per message
//! it carries. MQTT PUBLISH and SUBSCRIBE and each OSC message cost one.

use clasp_core::Message;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// A sustained rate and a burst. `per_second == 0` turns limiting off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    pub per_second: u32,
    pub burst: u32,
}

impl RateLimit {
    pub const OFF: Self = Self {
        per_second: 0,
        burst: 0,
    };

    /// `burst == 0` means twice the rate.
    pub fn new(per_second: u32, burst: u32) -> Self {
        let burst = if burst == 0 {
            per_second.saturating_mul(2)
        } else {
            burst
        };
        Self { per_second, burst }
    }

    pub fn is_off(&self) -> bool {
        self.per_second == 0
    }
}

/// The tokens a message costs: one, or for a BUNDLE one per message it
/// carries.
pub fn cost_of(message: &Message) -> u32 {
    match message {
        Message::Bundle(b) => b
            .messages
            .iter()
            .map(cost_of)
            .fold(0u32, u32::saturating_add)
            .max(1),
        _ => 1,
    }
}

/// What [`TokenBucket::take`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateAdmit {
    Allowed,
    /// Refused. `first` is true for the first refusal after an admitted
    /// operation, so a flood is answered with one error, not one per frame.
    Refused {
        first: bool,
    },
}

#[derive(Debug)]
struct Bucket {
    limit: RateLimit,
    /// Tokens and when they were last refilled. `None` until first use: a
    /// new session starts with a full bucket.
    tokens: Option<(f64, Instant)>,
}

/// A session's bucket. Its limit is set when the session is attached to
/// delivery; until then (and with the limit off) everything passes.
#[derive(Debug)]
pub(crate) struct TokenBucket {
    bucket: Mutex<Bucket>,
    refusing: AtomicBool,
}

impl Default for TokenBucket {
    fn default() -> Self {
        Self {
            bucket: Mutex::new(Bucket {
                limit: RateLimit::OFF,
                tokens: None,
            }),
            refusing: AtomicBool::new(false),
        }
    }
}

impl TokenBucket {
    pub(crate) fn set_limit(&self, limit: RateLimit) {
        let mut bucket = self.bucket.lock();
        bucket.limit = limit;
        bucket.tokens = None;
    }

    pub(crate) fn take(&self, cost: u32) -> RateAdmit {
        self.take_at(cost, Instant::now())
    }

    pub(crate) fn take_at(&self, cost: u32, now: Instant) -> RateAdmit {
        let allowed = {
            let mut bucket = self.bucket.lock();
            let limit = bucket.limit;
            if limit.is_off() {
                return RateAdmit::Allowed;
            }
            let burst = f64::from(limit.burst.max(1));
            let cost = f64::from(cost.max(1));
            let (tokens, last) = bucket.tokens.get_or_insert((burst, now));
            let elapsed = now.saturating_duration_since(*last).as_secs_f64();
            *tokens = (*tokens + elapsed * f64::from(limit.per_second)).min(burst);
            *last = now;
            // An operation larger than the burst passes on a full bucket and
            // leaves it in debt, or it could never pass.
            if *tokens >= cost || *tokens >= burst {
                *tokens -= cost;
                true
            } else {
                false
            }
        };
        if allowed {
            self.refusing.store(false, Ordering::Relaxed);
            RateAdmit::Allowed
        } else {
            let first = !self.refusing.swap(true, Ordering::Relaxed);
            RateAdmit::Refused { first }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_burst_passes_then_the_rate_holds() {
        let bucket = TokenBucket::default();
        bucket.set_limit(RateLimit::new(10, 20));
        let t0 = Instant::now();
        for _ in 0..20 {
            assert_eq!(bucket.take_at(1, t0), RateAdmit::Allowed);
        }
        assert_eq!(bucket.take_at(1, t0), RateAdmit::Refused { first: true });
        assert_eq!(bucket.take_at(1, t0), RateAdmit::Refused { first: false });
        // 10 per second: one token every 100 ms.
        let later = t0 + Duration::from_millis(100);
        assert_eq!(bucket.take_at(1, later), RateAdmit::Allowed);
        assert_eq!(bucket.take_at(1, later), RateAdmit::Refused { first: true });
    }

    #[test]
    fn a_bundle_costs_its_operations() {
        let bucket = TokenBucket::default();
        bucket.set_limit(RateLimit::new(10, 20));
        let t0 = Instant::now();
        assert_eq!(bucket.take_at(15, t0), RateAdmit::Allowed);
        assert!(matches!(bucket.take_at(15, t0), RateAdmit::Refused { .. }));
        // Larger than the burst: passes on a full bucket, then waits it out.
        let full = t0 + Duration::from_secs(5);
        assert_eq!(bucket.take_at(50, full), RateAdmit::Allowed);
        assert!(matches!(
            bucket.take_at(1, full + Duration::from_secs(2)),
            RateAdmit::Refused { .. }
        ));
    }

    #[test]
    fn off_allows_everything() {
        let bucket = TokenBucket::default();
        for _ in 0..10_000 {
            assert_eq!(bucket.take(100), RateAdmit::Allowed);
        }
    }
}
