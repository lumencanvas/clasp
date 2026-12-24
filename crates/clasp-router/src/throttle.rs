//! Thinning a subscriber's updates: the `max_rate` and `epsilon`
//! subscription options.
//!
//! Both apply to params and streams; events, gestures and timelines are
//! never thinned. `epsilon` skips a numeric value (a param's, or a stream
//! sample's `value`) closer than `epsilon` to the last value sent for that
//! address; after a value that is not a number, the next one is sent.
//! `max_rate` sends at most that many updates per second for each address:
//! an update that comes too soon is held, a newer one replaces it, and the
//! held one goes out when the interval ends, so the subscriber always ends
//! on the latest value.
//!
//! When several of a session's subscriptions match an address, the least
//! restrictive wins: one without a limit means every update is sent. A held
//! update is dropped when its address loses its limit (an update sent
//! straight away is newer, and a new subscription gets a snapshot) or its
//! last subscription.
//!
//! The state lives on the session and is only consulted when one of its
//! subscriptions has a limit, so other sessions pay one atomic load.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use clasp_core::address::Pattern;
use clasp_core::{SignalType, SubscribeOptions};
use parking_lot::Mutex;

use crate::subscription::Subscription;

/// Addresses tracked per session past which idle ones are forgotten. When
/// a sweep frees too few, the next waits until the map has doubled, so
/// sweeps cost a constant amount per address.
const MAX_SLOTS: usize = 4096;

/// The limits of one subscription.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Limit {
    interval: Option<Duration>,
    epsilon: Option<f64>,
}

impl Limit {
    /// The limits `options` ask for, or `None` for none. A rate of 0 and an
    /// epsilon that is not a positive number ask for nothing.
    pub(crate) fn of(options: &SubscribeOptions) -> Option<Self> {
        let interval = options
            .max_rate
            .filter(|rate| *rate > 0)
            .map(|rate| Duration::from_secs_f64(1.0 / f64::from(rate)));
        let epsilon = options.epsilon.filter(|e| e.is_finite() && *e > 0.0);
        (interval.is_some() || epsilon.is_some()).then_some(Self { interval, epsilon })
    }

    /// Both limits at once: the shorter interval and the smaller epsilon,
    /// either one gone if one side has none.
    fn loosest(self, other: Self) -> Self {
        Self {
            interval: match (self.interval, other.interval) {
                (Some(a), Some(b)) => Some(a.min(b)),
                _ => None,
            },
            epsilon: match (self.epsilon, other.epsilon) {
                (Some(a), Some(b)) => Some(a.min(b)),
                _ => None,
            },
        }
    }
}

struct Filter {
    id: u32,
    pattern: Pattern,
    types: HashSet<SignalType>,
    limit: Option<Limit>,
}

impl Filter {
    fn matches(&self, address: &str, signal: SignalType) -> bool {
        (self.types.is_empty() || self.types.contains(&signal)) && self.pattern.matches(address)
    }
}

/// What was last sent for one address, and what is held.
struct Slot {
    last_sent: Option<Instant>,
    last_value: Option<f64>,
    held: Option<Held>,
    /// A timer will send the held update.
    armed: bool,
}

struct Held {
    frame: Bytes,
    value: Option<f64>,
    signal: SignalType,
}

/// What to do with one update for one subscriber.
#[derive(Debug, PartialEq)]
pub(crate) enum Verdict {
    Send,
    /// Within `epsilon` of the last value sent.
    Skip,
    /// Held until the interval ends. `Some(at)`: no timer is set yet; the
    /// caller sets one for `at` and calls [`SessionThrottle::due`] then.
    Hold(Option<Instant>),
}

#[derive(Default)]
struct Inner {
    filters: Vec<Filter>,
    slots: HashMap<Arc<str>, Slot>,
    /// The number of slots at which the next sweep runs; at least
    /// [`MAX_SLOTS`].
    sweep_at: usize,
}

/// One session's limits and per-address state.
#[derive(Default)]
pub(crate) struct SessionThrottle {
    /// Whether any subscription of the session has a limit.
    active: AtomicBool,
    inner: Mutex<Inner>,
}

impl SessionThrottle {
    /// Whether any subscription of the session has a limit. When not,
    /// every update is sent without looking further.
    pub(crate) fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Take the session's subscriptions as they are now. Call it when a
    /// subscription with a limit is added, or any is added while one is
    /// active: every subscription counts, since one without a limit lifts
    /// the limits of the others on the addresses it matches.
    pub(crate) fn sync<'a>(&self, subscriptions: impl IntoIterator<Item = &'a Subscription>) {
        let mut inner = self.inner.lock();
        inner.filters = subscriptions
            .into_iter()
            .map(|sub| Filter {
                id: sub.id,
                pattern: sub.pattern.clone(),
                types: sub.types.clone(),
                limit: Limit::of(&sub.options),
            })
            .collect();
        self.refresh(&mut inner);
    }

    /// Forget a subscription.
    pub(crate) fn untrack(&self, id: u32) {
        let mut inner = self.inner.lock();
        inner.filters.retain(|f| f.id != id);
        self.refresh(&mut inner);
    }

    fn refresh(&self, inner: &mut Inner) {
        let active = inner.filters.iter().any(|f| f.limit.is_some());
        if !active {
            inner.filters.clear();
            inner.slots.clear();
        }
        self.active.store(active, Ordering::Release);
    }

    /// Decide on an update of `address`. `value` is its number, if it is
    /// one, for `epsilon`; `frame` is what is held when it comes too soon.
    pub(crate) fn admit(
        &self,
        address: &str,
        signal: SignalType,
        value: Option<f64>,
        frame: &Bytes,
        now: Instant,
    ) -> Verdict {
        if !matches!(signal, SignalType::Param | SignalType::Stream) {
            return Verdict::Send;
        }
        let mut inner = self.inner.lock();
        let Some(limit) = effective(&inner.filters, address, signal) else {
            // Not limited (any more): an update held from before is older
            // than this one, so it must not follow it.
            inner.slots.remove(address);
            return Verdict::Send;
        };
        if !inner.slots.contains_key(address) && inner.slots.len() >= inner.sweep_at.max(MAX_SLOTS)
        {
            forget_idle(&mut inner.slots, now);
            inner.sweep_at = (inner.slots.len() * 2).max(MAX_SLOTS);
        }
        let slot = inner
            .slots
            .entry(Arc::from(address))
            .or_insert_with(|| Slot {
                last_sent: None,
                last_value: None,
                held: None,
                armed: false,
            });

        if let (Some(epsilon), Some(value), Some(last)) = (limit.epsilon, value, slot.last_value) {
            if (value - last).abs() < epsilon {
                // The subscriber's value is close enough to this one, so a
                // held, older update is not worth sending either.
                slot.held = None;
                return Verdict::Skip;
            }
        }
        if let (Some(interval), Some(last_sent)) = (limit.interval, slot.last_sent) {
            let at = last_sent + interval;
            if now < at {
                slot.held = Some(Held {
                    frame: frame.clone(),
                    value,
                    signal,
                });
                if slot.armed {
                    return Verdict::Hold(None);
                }
                slot.armed = true;
                return Verdict::Hold(Some(at));
            }
        }
        slot.last_sent = Some(now);
        slot.last_value = value;
        slot.held = None;
        Verdict::Send
    }

    /// The timer for `address` fired: the held update to send, if any is
    /// still held.
    pub(crate) fn due(&self, address: &str, now: Instant) -> Option<Bytes> {
        let mut inner = self.inner.lock();
        let Inner { filters, slots, .. } = &mut *inner;
        let slot = slots.get_mut(address)?;
        slot.armed = false;
        let held = slot.held.take()?;
        // The address lost its limit or its subscription since.
        effective(filters, address, held.signal)?;
        slot.last_sent = Some(now);
        slot.last_value = held.value;
        Some(held.frame)
    }
}

/// The limit for `address`, or `None` if any matching subscription has none
/// (or none matches).
fn effective(filters: &[Filter], address: &str, signal: SignalType) -> Option<Limit> {
    let mut limit: Option<Limit> = None;
    for filter in filters.iter().filter(|f| f.matches(address, signal)) {
        let own = filter.limit?;
        limit = Some(match limit {
            Some(so_far) => so_far.loosest(own),
            None => own,
        });
    }
    limit
}

/// Drop slots with nothing held whose interval has long passed. Their
/// next update is sent as a first one would be.
fn forget_idle(slots: &mut HashMap<Arc<str>, Slot>, now: Instant) {
    slots.retain(|_, slot| {
        slot.held.is_some()
            || slot
                .last_sent
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(1))
    });
}

/// The number a SET or a stream sample carries, for `epsilon`.
pub(crate) fn numeric(message: &clasp_core::Message) -> Option<f64> {
    match message {
        clasp_core::Message::Set(set) => set.value.as_f64(),
        clasp_core::Message::Publish(publish) if publish.signal == Some(SignalType::Stream) => {
            publish.value.as_ref().and_then(|value| value.as_f64())
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "throttle_tests.rs"]
mod tests;
