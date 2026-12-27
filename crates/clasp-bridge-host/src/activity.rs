//! What a running bridge has done: messages each way, when it last moved,
//! and what went wrong. The forward loop counts; a host reads the counts.

use parking_lot::Mutex;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Unix time in milliseconds.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Counters a forward loop updates. Cheap to update from the hot path.
#[derive(Default)]
pub struct Activity {
    to_router: AtomicU64,
    from_router: AtomicU64,
    last_to_router: AtomicU64,
    last_from_router: AtomicU64,
    /// Router messages dropped because the bridge's output queue was full.
    dropped: AtomicU64,
    /// Sends to the protocol that failed.
    output_errors: AtomicU64,
    /// Writes to the router that failed.
    router_errors: AtomicU64,
    /// When forwarding began, once the bridge started and subscribed.
    forwarding_since: AtomicU64,
    link: Mutex<Option<Link>>,
    last_error: Mutex<Option<Noted>>,
}

/// Whether the bridge's own side is connected (a broker, a socket server),
/// as the bridge last said.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Link {
    Up { since: u64 },
    Down { since: u64, reason: Option<String> },
}

/// An error and when it happened.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Noted {
    pub at: u64,
    pub text: String,
}

/// A copy of the counters.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Counts {
    /// Messages from the protocol written to the router.
    pub to_router: u64,
    /// Messages from the router sent out to the protocol.
    pub from_router: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_to_router: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_from_router: Option<u64>,
    pub dropped: u64,
    pub output_errors: u64,
    pub router_errors: u64,
}

fn when(at: &AtomicU64) -> Option<u64> {
    Some(at.load(Ordering::Relaxed)).filter(|&t| t > 0)
}

impl Activity {
    pub fn counts(&self) -> Counts {
        Counts {
            to_router: self.to_router.load(Ordering::Relaxed),
            from_router: self.from_router.load(Ordering::Relaxed),
            last_to_router: when(&self.last_to_router),
            last_from_router: when(&self.last_from_router),
            dropped: self.dropped.load(Ordering::Relaxed),
            output_errors: self.output_errors.load(Ordering::Relaxed),
            router_errors: self.router_errors.load(Ordering::Relaxed),
        }
    }

    /// When forwarding began, or `None` while the bridge is not forwarding.
    pub fn forwarding_since(&self) -> Option<u64> {
        when(&self.forwarding_since)
    }

    pub fn link(&self) -> Option<Link> {
        self.link.lock().clone()
    }

    pub fn last_error(&self) -> Option<Noted> {
        self.last_error.lock().clone()
    }

    /// `messages` went from the bridge to the router.
    pub(crate) fn forwarded(&self, messages: u64) {
        self.to_router.fetch_add(messages, Ordering::Relaxed);
        self.last_to_router.store(now_ms(), Ordering::Relaxed);
    }

    /// One message from the router went out through the bridge.
    pub(crate) fn delivered(&self) {
        self.from_router.fetch_add(1, Ordering::Relaxed);
        self.last_from_router.store(now_ms(), Ordering::Relaxed);
    }

    pub(crate) fn dropped(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn output_error(&self, text: String) {
        self.output_errors.fetch_add(1, Ordering::Relaxed);
        self.error(text);
    }

    pub(crate) fn router_error(&self, text: String) {
        self.router_errors.fetch_add(1, Ordering::Relaxed);
        self.error(text);
    }

    pub(crate) fn error(&self, text: String) {
        *self.last_error.lock() = Some(Noted { at: now_ms(), text });
    }

    pub(crate) fn link_up(&self) {
        *self.link.lock() = Some(Link::Up { since: now_ms() });
    }

    pub(crate) fn link_down(&self, reason: Option<String>) {
        *self.link.lock() = Some(Link::Down {
            since: now_ms(),
            reason,
        });
    }

    pub(crate) fn forwarding(&self, on: bool) {
        let at = if on { now_ms() } else { 0 };
        self.forwarding_since.store(at, Ordering::Relaxed);
        if !on {
            *self.link.lock() = None;
        }
    }
}
