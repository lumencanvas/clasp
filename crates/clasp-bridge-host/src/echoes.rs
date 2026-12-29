//! Keeping a bridge's own input from coming back out of it.
//!
//! The router delivers a SET to every subscriber, the writer included (a
//! PUBLISH skips its sender). A bridge subscribes to its namespace and
//! writes there, so each value it writes comes back; each delivery that
//! matches one it sent is dropped once, so it is not sent back out through
//! the protocol. A later write of the same value by someone else still goes
//! out.
//!
//! The router does not echo every SET: it refuses some (a lock, a scope, a
//! rule) and may coalesce Params under backpressure. It keeps one
//! address's SETs in order, so an echo that comes back takes the ones sent
//! before it with it: those were coalesced away and will not come. One
//! that never comes back lasts [`ECHO_WINDOW`], long enough for a slow link
//! (an echo seen after it would be written to the device, undoing what was
//! set since), and cannot hide a real value later.

use clasp_core::Value;
use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// At most this many unanswered values are kept per address.
const MAX_PENDING_ECHOES: usize = 64;

/// How long the bridge waits for the router to echo a SET.
pub(crate) const ECHO_WINDOW: Duration = Duration::from_secs(30);

/// Values the bridge SET on the router and has not seen come back yet, per
/// address.
#[derive(Default)]
pub(crate) struct Echoes(Mutex<HashMap<String, VecDeque<(Value, Instant)>>>);

impl Echoes {
    pub(crate) fn sent(&self, address: &str, value: &Value) {
        self.sent_at(address, value, Instant::now());
    }

    fn sent_at(&self, address: &str, value: &Value, now: Instant) {
        let mut map = self.0.lock();
        if map.len() > 1024 {
            map.retain(|_, pending| {
                pending.retain(|(_, at)| now.duration_since(*at) < ECHO_WINDOW);
                !pending.is_empty()
            });
        }
        let pending = map.entry(address.to_string()).or_default();
        if pending.len() == MAX_PENDING_ECHOES {
            pending.pop_front();
        }
        pending.push_back((value.clone(), now));
    }

    /// True when `value` at `address` is the echo of a value the bridge sent.
    pub(crate) fn is_echo(&self, address: &str, value: &Value) -> bool {
        self.is_echo_at(address, value, Instant::now())
    }

    fn is_echo_at(&self, address: &str, value: &Value, now: Instant) -> bool {
        let mut map = self.0.lock();
        let Some(pending) = map.get_mut(address) else {
            return false;
        };
        pending.retain(|(_, at)| now.duration_since(*at) < ECHO_WINDOW);
        let found = pending.iter().position(|(v, _)| v == value);
        if let Some(i) = found {
            pending.drain(..=i);
        }
        if pending.is_empty() {
            map.remove(address);
        }
        found.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An echo that never comes back (a refused or coalesced SET) expires,
    /// so it cannot swallow the same value written later by someone else.
    #[test]
    fn an_unanswered_echo_expires() {
        let echoes = Echoes::default();
        let t0 = Instant::now();
        echoes.sent_at("/fake/x", &Value::Int(5), t0);
        assert!(
            !echoes.is_echo_at("/fake/x", &Value::Int(5), t0 + ECHO_WINDOW),
            "an expired entry must not drop a real value"
        );
        echoes.sent_at("/fake/x", &Value::Int(5), t0);
        assert!(echoes.is_echo_at("/fake/x", &Value::Int(5), t0 + Duration::from_millis(5)));
        assert!(!echoes.is_echo_at("/fake/x", &Value::Int(5), t0 + Duration::from_millis(6)));
    }

    /// The router coalesced the first two: the third's echo takes them
    /// with it, so a later real write of the first is not dropped.
    #[test]
    fn an_echo_takes_the_coalesced_ones_before_it() {
        let echoes = Echoes::default();
        let t0 = Instant::now();
        for n in 1..=3 {
            echoes.sent_at("/fake/x", &Value::Int(n), t0);
        }
        let soon = t0 + Duration::from_millis(5);
        assert!(echoes.is_echo_at("/fake/x", &Value::Int(3), soon));
        assert!(!echoes.is_echo_at("/fake/x", &Value::Int(1), soon));
    }

    /// An echo late by more than the old 3 s still counts as one.
    #[test]
    fn a_late_echo_is_still_one() {
        let echoes = Echoes::default();
        let t0 = Instant::now();
        echoes.sent_at("/fake/x", &Value::Int(50), t0);
        assert!(echoes.is_echo_at("/fake/x", &Value::Int(50), t0 + Duration::from_secs(10)));
    }
}
