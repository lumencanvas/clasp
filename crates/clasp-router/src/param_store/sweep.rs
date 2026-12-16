//! The interest-scoped cache. With the buckets holding every param, a pod
//! needs in memory only what its subscribers may ask for: the params under
//! the bus subjects it holds. Without a sweep it would keep every param its
//! clients ever wrote, or read with a GET, up to the state limits.
//!
//! A param is dropped when all of these hold:
//!
//! - no bus subject this pod holds covers it. A subscriber that comes later
//!   and needs it takes a new subject, and the fetch for that subject reads
//!   it back from the buckets. Everything under a subject already held is
//!   kept, since a new subscription there fetches nothing;
//! - it is not locked: a lock lives only in this pod's memory;
//! - nothing set it or read it in from the buckets for the keep time
//!   ([`DEFAULT_CACHE_KEEP`] unless the router sets another). A GET of a
//!   param the pod holds does not count: it reads the buckets in any case;
//! - the bus is connected and the param is not waiting for its write-back,
//!   so the buckets hold what is dropped.
//!
//! A subject this pod comes to hold during a sweep stops it. The fetch for
//! the subject reads back what the buckets hold under it, and a param the
//! sweep dropped after that read would stay missing under a held subject,
//! where nothing fetches again. A removal checks this under the shard's
//! write lock, and the fetch's values take the same lock, so they land
//! after any removal that missed the new subject.
//!
//! A GET reads the buckets first in any case, and a conditional SET on a
//! param no subject here covers reads it in first (see
//! [`crate::write_path::read_for_condition`]). What changes is what the
//! rest of the pod sees in memory: a rule condition on an address no
//! subscriber here watches, a full WELCOME snapshot, and the snapshot a new
//! subscription gets at once (the rest follows from its subject's fetch, as
//! values written on other pods already did). Each of these only ever held
//! this pod's share of the cluster's params; once a param is dropped it is
//! not in that share.

use std::collections::HashSet;
use std::time::Duration;

use clasp_core::state::ParamState;
use clasp_core::Address;

use super::{ParamStore, FLUSH_INTERVAL};
use crate::state_backend::Eviction;

/// How long a param no subscriber here needs stays in memory after it was
/// last set or read in.
pub(crate) const DEFAULT_CACHE_KEEP: Duration = Duration::from_secs(30);

/// The longest time between sweeps.
const MAX_SWEEP_INTERVAL: Duration = Duration::from_secs(10);

/// Writer ticks between sweeps for a keep time: a third of it, at most
/// [`MAX_SWEEP_INTERVAL`], so a param goes at most a third past its keep
/// time on a short one.
pub(super) fn ticks_between(keep: Duration) -> u32 {
    let interval = (keep / 3).min(MAX_SWEEP_INTERVAL);
    (interval.as_millis() / FLUSH_INTERVAL.as_millis()).max(1) as u32
}

impl ParamStore {
    /// Drop the params no subscriber here needs (see the module docs).
    /// Returns how many were dropped.
    pub(super) fn sweep(&self) -> usize {
        let (Some(keep), Some(interest)) = (self.keep, self.interest.upgrade()) else {
            return 0;
        };
        if !interest.connected() {
            return 0;
        }
        let (held, taken) = interest.held_subjects();
        let pending: HashSet<String> = self.pending.lock().keys().cloned().collect();
        let cutoff = clasp_core::time::now().saturating_sub(keep.as_micros() as u64);
        let stale = |param: &ParamState| {
            param.lock_holder.is_none() && param.timestamp < cutoff && param.last_accessed < cutoff
        };
        let wanted = |address: &str| {
            if pending.contains(address) {
                return true;
            }
            match Address::parse(address) {
                Ok(parsed) => held.covers(&clasp_bus::publish_subject(&self.root, &parsed)),
                Err(_) => true,
            }
        };
        // A subject taken meanwhile stops the sweep: its fetch may already
        // have read back a param the sweep has yet to drop.
        let current = || interest.subjects_taken() == taken;
        let dropped = self.state.evict_params(&Eviction {
            stale: &stale,
            wanted: &wanted,
            current: &current,
        });
        if dropped > 0 {
            crate::telemetry::param_cache_evictions(dropped);
            tracing::debug!("Dropped {} params no subscriber here needs", dropped);
        }
        dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweeps_a_third_of_the_keep_time_apart_at_most_ten_seconds() {
        let ticks = |ms| ticks_between(Duration::from_millis(ms));
        assert_eq!(ticks(30_000), 200);
        assert_eq!(ticks(600_000), 200);
        assert_eq!(ticks(300), 2);
        assert_eq!(ticks(0), 1);
    }
}
