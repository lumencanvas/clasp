//! The `max_sessions` cap, counted per connection from accept to close.
//!
//! A connection becomes a session only after its HELLO, which it waits for
//! in a task of its own. Counting sessions at accept therefore let every
//! connection that arrived before the earlier ones finished their HELLO
//! through (19 of 20 concurrent connects past a cap of 3). A slot is taken
//! when the connection is accepted and given back when its task ends.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Connections holding a slot, shared by every clone of a router.
#[derive(Debug, Default)]
pub(crate) struct ConnectionSlots {
    open: AtomicUsize,
}

/// One connection's place under the cap, given back on drop.
#[derive(Debug)]
pub(crate) struct ConnectionSlot(Arc<ConnectionSlots>);

impl ConnectionSlots {
    /// Take a slot, unless `max` (non-zero) are taken. Zero is no cap.
    pub(crate) fn try_take(self: &Arc<Self>, max: usize) -> Option<ConnectionSlot> {
        // A compare-exchange loop: `fetch_update` is deprecated on newer
        // Rust and its replacement is newer than the MSRV.
        let mut open = self.open.load(Ordering::Acquire);
        loop {
            if max != 0 && open >= max {
                return None;
            }
            match self.open.compare_exchange_weak(
                open,
                open + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(ConnectionSlot(Arc::clone(self))),
                Err(actual) => open = actual,
            }
        }
    }

    /// Connections holding a slot now.
    pub(crate) fn open(&self) -> usize {
        self.open.load(Ordering::Acquire)
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::AcqRel);
    }
}

impl super::Router {
    /// A slot for a connection from `addr`, or `None` (logged) when the
    /// router is at `max_sessions`. Sessions the MQTT and OSC adapters hold
    /// count too, as they did before slots existed.
    pub(super) fn connection_slot(&self, addr: std::net::SocketAddr) -> Option<ConnectionSlot> {
        let max = self.config.max_sessions;
        let sessions = self.sessions.len();
        let slot = if max > 0 && sessions >= max {
            None
        } else {
            self.connection_slots.try_take(max)
        };
        if slot.is_none() {
            tracing::warn!(
                "Rejecting connection from {}: max sessions reached ({} connections, {} sessions, max {})",
                addr,
                self.connection_slots.open(),
                sessions,
                max
            );
        }
        slot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_stop_at_the_cap_and_come_back_on_drop() {
        let slots = Arc::new(ConnectionSlots::default());
        let a = slots.try_take(2).unwrap();
        let _b = slots.try_take(2).unwrap();
        assert!(slots.try_take(2).is_none());
        drop(a);
        assert_eq!(slots.open(), 1);
        assert!(slots.try_take(2).is_some());
    }

    #[test]
    fn zero_is_no_cap() {
        let slots = Arc::new(ConnectionSlots::default());
        let held: Vec<_> = (0..1000).map(|_| slots.try_take(0).unwrap()).collect();
        assert_eq!(slots.open(), held.len());
    }
}
