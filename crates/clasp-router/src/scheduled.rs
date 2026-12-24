//! A session's scheduled bundles: how many it holds, and the signal that
//! ends their waits when the session goes away.
//!
//! A BUNDLE with a timestamp in the future waits in a task of its own until
//! then (see `handlers::bundle`). The task holds no strong reference to its
//! session, and the session holds the sending half of a channel the task
//! watches: when the session is dropped, the channel closes and every task
//! still waiting for it ends without applying its bundle.

use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Bundles a session may have waiting at once.
pub const MAX_PENDING: usize = 256;

/// Rough bytes of the bundles a session may have waiting at once.
pub const MAX_PENDING_BYTES: usize = 1024 * 1024;

/// How far ahead of the router's clock a bundle may be scheduled.
pub const MAX_AHEAD: Duration = Duration::from_secs(3600);

/// Below this a timestamp counts as now.
const NOW: Duration = Duration::from_millis(1);

/// How long until `timestamp` (microseconds since the Unix epoch, the
/// router's clock): `None` if it is now or past.
pub(crate) fn wait_until(timestamp: u64) -> Option<Duration> {
    let wait = Duration::from_micros(timestamp.saturating_sub(clasp_core::time::now()));
    (wait >= NOW).then_some(wait)
}

/// Bundles waiting, and their rough bytes.
#[derive(Default)]
struct Counts {
    bundles: usize,
    bytes: usize,
}

/// A session's scheduled bundles. Both parts are made on first use: most
/// sessions never schedule a bundle, and every idle connection paid for
/// them (about 400 bytes).
#[derive(Default)]
pub(crate) struct ScheduledBundles {
    counts: OnceLock<Arc<Mutex<Counts>>>,
    /// Never sent on: dropped with the session, which closes the channel.
    ended: OnceLock<tokio::sync::watch::Sender<()>>,
}

impl ScheduledBundles {
    /// Count a bundle of about `bytes` as waiting, if the session has room
    /// for it. The count is released when the returned hold is dropped.
    pub(crate) fn hold(&self, bytes: usize) -> Option<Hold> {
        let shared = self.counts.get_or_init(Arc::default);
        let mut counts = shared.lock();
        if counts.bundles >= MAX_PENDING || counts.bytes + bytes > MAX_PENDING_BYTES {
            return None;
        }
        counts.bundles += 1;
        counts.bytes += bytes;
        Some(Hold {
            counts: Arc::clone(shared),
            bytes,
        })
    }

    /// Resolves (with an error) once the session is gone.
    pub(crate) fn ended(&self) -> tokio::sync::watch::Receiver<()> {
        self.ended
            .get_or_init(|| tokio::sync::watch::Sender::new(()))
            .subscribe()
    }
}

/// One waiting bundle, counted against its session until dropped.
pub(crate) struct Hold {
    counts: Arc<Mutex<Counts>>,
    bytes: usize,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut counts = self.counts.lock();
        counts.bundles -= 1;
        counts.bytes -= self.bytes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_are_limited_by_count_and_bytes() {
        let scheduled = ScheduledBundles::default();
        let held: Vec<Hold> = (0..MAX_PENDING)
            .filter_map(|_| scheduled.hold(10))
            .collect();
        assert_eq!(held.len(), MAX_PENDING);
        assert!(scheduled.hold(10).is_none());
        drop(held);
        assert_eq!(scheduled.counts.get().unwrap().lock().bundles, 0);
        assert_eq!(scheduled.counts.get().unwrap().lock().bytes, 0);

        let big = scheduled.hold(MAX_PENDING_BYTES).unwrap();
        assert!(scheduled.hold(1).is_none());
        drop(big);
        assert!(scheduled.hold(1).is_some());
        assert_eq!(scheduled.counts.get().unwrap().lock().bundles, 0);
        assert_eq!(scheduled.counts.get().unwrap().lock().bytes, 0);
    }

    #[tokio::test]
    async fn waits_end_when_the_session_is_dropped() {
        let scheduled = ScheduledBundles::default();
        let mut ended = scheduled.ended();
        drop(scheduled);
        let woke = tokio::time::timeout(Duration::from_secs(1), ended.changed()).await;
        assert!(matches!(woke, Ok(Err(_))));
    }

    #[test]
    fn a_past_or_present_timestamp_needs_no_wait() {
        let now = clasp_core::time::now();
        assert_eq!(wait_until(now - 5_000_000), None);
        assert_eq!(wait_until(0), None);
        let wait = wait_until(now + 2_000_000).unwrap();
        assert!(wait > Duration::from_millis(1900) && wait <= Duration::from_secs(2));
    }
}
