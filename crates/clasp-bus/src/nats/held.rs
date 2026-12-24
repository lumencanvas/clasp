//! Publishes held back while the NATS connection is down, by kind.
//!
//! What a pod sends once it is back must still be worth receiving. A param
//! needs only its latest value (another pod applies a SET only if newer, so
//! older ones would just replay old values to subscribers), an event is
//! worth sending only while it is recent, and a stream or gesture sample is
//! stale at once. So while the connection is down a SET replaces the held
//! SET on its subject, an event or any other publish waits in order until
//! it is older than the max age, and stream samples and a gesture's start
//! and moves are dropped (its end or cancel is kept like an event).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use bytes::Bytes;
use clasp_core::codec::{msg, peek_message_type, peek_publish_signal};
use clasp_core::{GesturePhase, SignalType};

/// How the outage buffer treats a publish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// A SET: only the latest per subject is kept.
    Param,
    /// A stream sample, or a gesture's start or move: not kept.
    Sample,
    /// An event, timeline or anything else: kept in order up to the max age.
    Ordered,
}

impl Kind {
    /// The kind of an encoded CLASP frame (or any other bus payload).
    pub(super) fn of(frame: &[u8]) -> Self {
        match peek_message_type(frame) {
            Some(msg::SET) => Kind::Param,
            Some(msg::PUBLISH) => match peek_publish_signal(frame) {
                Some((SignalType::Stream, _)) => Kind::Sample,
                // A gesture's end or cancel changes what subscribers hold:
                // keep it like an event.
                Some((SignalType::Gesture, GesturePhase::Start | GesturePhase::Move)) => {
                    Kind::Sample
                }
                _ => Kind::Ordered,
            },
            _ => Kind::Ordered,
        }
    }
}

/// One publish on its way to the NATS client.
#[derive(Debug)]
pub(super) struct Item {
    pub subject: async_nats::Subject,
    pub payload: Bytes,
    pub kind: Kind,
    /// When it was handed to the bus.
    pub at: Instant,
}

impl Item {
    pub(super) fn size(&self) -> usize {
        self.subject.len() + self.payload.len()
    }
}

/// The held publishes. Every method returns the bytes it let go of (sent
/// items are counted by the caller), for the publisher's byte budget.
#[derive(Default)]
pub(super) struct Held {
    params: HashMap<String, Item>,
    /// The subjects of `params` in the order they were first held.
    param_order: VecDeque<String>,
    ordered: VecDeque<Item>,
    /// Items let go of without being sent, since the bus was made.
    dropped: u64,
}

impl Held {
    pub(super) fn is_empty(&self) -> bool {
        self.params.is_empty() && self.ordered.is_empty()
    }

    /// Items dropped as stale or replaced, since the bus was made.
    pub(super) fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Hold `item`. Returns the bytes let go of: a sample's own, or those
    /// of the SET it replaces.
    pub(super) fn hold(&mut self, item: Item) -> usize {
        match item.kind {
            Kind::Sample => {
                self.dropped += 1;
                item.size()
            }
            Kind::Ordered => {
                self.ordered.push_back(item);
                0
            }
            Kind::Param => match self.params.get_mut(&*item.subject) {
                Some(held) => {
                    self.dropped += 1;
                    std::mem::replace(held, item).size()
                }
                None => {
                    self.param_order.push_back(item.subject.to_string());
                    self.params.insert(item.subject.to_string(), item);
                    0
                }
            },
        }
    }

    /// Drop ordered items older than `max_age` at `now`.
    pub(super) fn prune(&mut self, now: Instant, max_age: Duration) -> usize {
        let mut freed = 0;
        while let Some(front) = self.ordered.front() {
            if now.saturating_duration_since(front.at) <= max_age {
                break;
            }
            freed += self.ordered.pop_front().map_or(0, |item| item.size());
            self.dropped += 1;
        }
        freed
    }

    /// The next item to send: held SETs first, in the order first held,
    /// then the ordered items. Prune first so none is past the max age.
    pub(super) fn next(&mut self) -> Option<Item> {
        while let Some(subject) = self.param_order.pop_front() {
            if let Some(item) = self.params.remove(&subject) {
                return Some(item);
            }
        }
        self.ordered.pop_front()
    }

    /// Put back an item [`next`](Self::next) gave out and that could not be
    /// sent, at the front of its kind.
    pub(super) fn put_back(&mut self, item: Item) -> usize {
        match item.kind {
            Kind::Param => {
                if self.params.contains_key(&*item.subject) {
                    // A newer SET to the subject came in meanwhile.
                    self.dropped += 1;
                    return item.size();
                }
                self.param_order.push_front(item.subject.to_string());
                self.params.insert(item.subject.to_string(), item);
                0
            }
            Kind::Ordered => {
                self.ordered.push_front(item);
                0
            }
            Kind::Sample => {
                self.dropped += 1;
                item.size()
            }
        }
    }
}

#[cfg(test)]
#[path = "held_tests.rs"]
mod tests;
