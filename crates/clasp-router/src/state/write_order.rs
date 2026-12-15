//! One order per address for applying and delivering param writes.
//!
//! Two writes to one address can arrive on different tasks at the same
//! time (two clients, a client and another pod, a rule). Each is applied,
//! which gives it its revision, and then fanned out. If the second write's
//! fan-out overtook the first's, a subscriber would get the newer value
//! first and end on the older one, and a full queue coalescing the two
//! would keep the older. Applying and fanning out under the address's
//! stripe keeps every subscriber in revision order.
//!
//! The addresses are spread over a fixed set of locks: a write holds one,
//! briefly and without waiting on anything, and never two.

use std::hash::BuildHasher;

use parking_lot::{Mutex, MutexGuard};

const STRIPES: usize = 1024;

pub(crate) struct WriteOrder {
    stripes: Box<[Mutex<()>]>,
    hasher: std::collections::hash_map::RandomState,
}

impl WriteOrder {
    pub(crate) fn new() -> Self {
        Self {
            stripes: (0..STRIPES).map(|_| Mutex::new(())).collect(),
            hasher: std::collections::hash_map::RandomState::new(),
        }
    }

    fn stripe(&self, address: &str) -> &Mutex<()> {
        &self.stripes[self.hasher.hash_one(address) as usize % STRIPES]
    }

    /// Hold `address`'s place in the write order until the guard drops.
    pub(crate) fn hold(&self, address: &str) -> MutexGuard<'_, ()> {
        self.stripe(address).lock()
    }

    #[cfg(test)]
    fn try_hold(&self, address: &str) -> Option<MutexGuard<'_, ()>> {
        self.stripe(address).try_lock()
    }
}

impl Default for WriteOrder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_waits_only_for_its_own_address() {
        let order = WriteOrder::new();
        let held = order.hold("/a/b");
        assert!(order.try_hold("/a/b").is_none());
        // Writes to other addresses go ahead, but for the few that share
        // the stripe.
        let free = (0..100)
            .filter(|i| order.try_hold(&format!("/other/{i}")).is_some())
            .count();
        assert!(free >= 90, "{free}");
        drop(held);
        assert!(order.try_hold("/a/b").is_some());
    }
}
