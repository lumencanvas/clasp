//! Session presence and the per-pod direct-delivery mailbox.
//!
//! In a cluster a frame addressed to one session has to reach the pod that
//! holds that session's connection. Each pod records the sessions it accepts
//! in a shared [`PresenceStore`] under its own pod id, refreshes them with one
//! heartbeat task, and removes them on teardown. A pod that wants to reach a
//! session it does not hold looks the owner up and publishes the frame to the
//! owner's mailbox subject on the signal bus.
//!
//! [`SessionPresence`] is the router's handle on all of that: the store, this
//! pod's id, the mailbox subscription state, and the counter of direct frames
//! that arrived for a session this pod does not hold.
//!
//! With the default [`NoopPresence`] none of this runs: every entry point
//! checks [`SessionPresence::is_enabled`] first, so a single node pays one
//! bool test and nothing else.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use clasp_presence::{NoopPresence, PresenceResult, PresenceStore};
use tracing::{debug, error, info, warn};

use crate::bus_interest::BusInterest;

/// The router's presence state, shared with every internal clone, connection
/// task and background task.
pub(crate) struct SessionPresence {
    store: Arc<dyn PresenceStore>,
    pod_id: String,
    /// False for the no-op store. Read on every path that would otherwise
    /// touch the store.
    enabled: bool,
    /// This pod's mailbox subject, `clasp_bus::delivery_subject(pod_id)`.
    mailbox_subject: String,
    /// Whether the mailbox subject is subscribed on the bus. The lock is held
    /// across the bus call so concurrent serves subscribe once.
    mailbox_subscribed: tokio::sync::Mutex<bool>,
    /// Direct frames that arrived for a session this pod does not hold.
    direct_misses: AtomicU64,
}

impl SessionPresence {
    pub(crate) fn new(store: Arc<dyn PresenceStore>, pod_id: &str) -> Self {
        let enabled = !store.is_noop();
        Self {
            store,
            pod_id: pod_id.to_string(),
            enabled,
            mailbox_subject: clasp_bus::delivery_subject(pod_id),
            mailbox_subscribed: tokio::sync::Mutex::new(false),
            direct_misses: AtomicU64::new(0),
        }
    }

    /// The single-node default: nothing is recorded and nothing is looked up.
    pub(crate) fn noop(pod_id: &str) -> Self {
        Self::new(Arc::new(NoopPresence), pod_id)
    }

    /// The same store under a different pod id (the pod id builder ran after
    /// the presence builder).
    pub(crate) fn with_pod_id(&self, pod_id: &str) -> Self {
        Self::new(Arc::clone(&self.store), pod_id)
    }

    /// Whether a real presence store is configured.
    pub(crate) fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn pod_id(&self) -> &str {
        &self.pod_id
    }

    pub(crate) fn mailbox_subject(&self) -> &str {
        &self.mailbox_subject
    }

    /// Record that this pod owns `session_id`. A failure is logged and
    /// otherwise ignored: the session works pod-locally and the next heartbeat
    /// creates the entry.
    pub(crate) async fn register(&self, session_id: &str) {
        if !self.enabled {
            return;
        }
        match self.store.register(session_id, &self.pod_id).await {
            Ok(None) => {}
            Ok(Some(previous)) => {
                // Session ids are fresh per connection, so this means two
                // pods believed they held the same id. Newest wins: the
                // previous owner evicts its copy on its next heartbeat.
                warn!(
                    "Session {} was registered to pod {}; pod {} now owns it",
                    session_id, previous, self.pod_id
                );
            }
            Err(e) => {
                warn!(
                    "Presence register for session {} failed, the heartbeat will retry: {}",
                    session_id, e
                );
            }
        }
    }

    /// Remove the entry for `session_id` if this pod still owns it. An entry
    /// another pod has taken over is left alone.
    pub(crate) async fn unregister(&self, session_id: &str) {
        if !self.enabled {
            return;
        }
        if let Err(e) = self.store.unregister(session_id, &self.pod_id).await {
            // The entry expires on its own after the store TTL.
            warn!(
                "Presence unregister for session {} failed: {}",
                session_id, e
            );
        }
    }

    /// Refresh the listed sessions in one store call. Returns the sessions
    /// another pod now owns.
    pub(crate) async fn heartbeat(&self, session_ids: &[String]) -> PresenceResult<Vec<String>> {
        self.store.heartbeat(session_ids, &self.pod_id).await
    }

    /// Which pod owns `session_id`, if any.
    pub(crate) async fn find_pod(&self, session_id: &str) -> PresenceResult<Option<String>> {
        self.store.find_pod(session_id).await
    }

    /// Subscribe this pod's mailbox subject on the bus, unless it already is.
    /// Returns whether the mailbox is subscribed afterwards.
    ///
    /// The subscription sits outside the [`BusInterest`] reference counts: it
    /// belongs to the pod, not to any client subscription, and is never
    /// released. It is taken once and kept for the life of the router, across
    /// `stop()` and a later serve, so a restart cannot race an unsubscribe
    /// against the new subscribe.
    pub(crate) async fn ensure_mailbox(&self, bus: &BusInterest) -> bool {
        if !self.enabled || !bus.is_active() {
            return false;
        }
        let mut subscribed = self.mailbox_subscribed.lock().await;
        if *subscribed {
            return true;
        }
        match bus.subscribe_subject(&self.mailbox_subject).await {
            Ok(()) => {
                info!(
                    "Pod {} subscribed its direct-delivery mailbox {}",
                    self.pod_id, self.mailbox_subject
                );
                *subscribed = true;
                true
            }
            Err(e) => {
                error!(
                    "Pod {} could not subscribe its direct-delivery mailbox {}: {}. Sessions \
                     on this pod are unreachable from other pods until a retry succeeds",
                    self.pod_id, self.mailbox_subject, e
                );
                false
            }
        }
    }

    /// Count a direct frame that arrived for a session this pod does not hold.
    pub(crate) fn record_direct_miss(&self, session_id: &str) {
        self.direct_misses.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("clasp_direct_delivery_misses_total").increment(1);
        debug!(
            "Direct frame for session {} dropped: not connected to pod {}",
            session_id, self.pod_id
        );
    }

    pub(crate) fn direct_misses(&self) -> u64 {
        self.direct_misses.load(Ordering::Relaxed)
    }
}
