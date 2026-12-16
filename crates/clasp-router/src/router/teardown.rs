//! Releasing a session, shared by every path that ends one.

use super::*;

/// What a session's teardown releases it from: the session map, its
/// subscriptions, the cross-pod bus interest those registered, its P2P
/// capability, its param locks and its presence entry. Borrowed from the
/// router, or from the clones a background task holds.
#[derive(Clone, Copy)]
pub(super) struct SessionHoldings<'a> {
    pub(super) sessions: &'a DashMap<SessionId, Arc<Session>>,
    pub(super) subscriptions: &'a SubscriptionManager,
    pub(super) bus_interest: &'a crate::bus_interest::BusInterest,
    pub(super) p2p_capabilities: &'a P2PCapabilities,
    pub(super) presence: &'a SessionPresence,
    pub(super) state: &'a RouterState,
}

/// [`SessionHoldings`] owned, for a background task.
#[derive(Clone)]
pub(super) struct SharedHoldings {
    sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    subscriptions: Arc<SubscriptionManager>,
    bus_interest: Arc<crate::bus_interest::BusInterest>,
    p2p_capabilities: Arc<P2PCapabilities>,
    presence: Arc<SessionPresence>,
    state: Arc<RouterState>,
}

impl SharedHoldings {
    pub(super) fn get(&self) -> SessionHoldings<'_> {
        SessionHoldings {
            sessions: &self.sessions,
            subscriptions: &self.subscriptions,
            bus_interest: &self.bus_interest,
            p2p_capabilities: &self.p2p_capabilities,
            presence: &self.presence,
            state: &self.state,
        }
    }
}

impl Router {
    /// What a session's teardown releases, borrowed from this router.
    #[cfg(test)]
    pub(super) fn holdings(&self) -> SessionHoldings<'_> {
        SessionHoldings {
            sessions: &self.sessions,
            subscriptions: &self.subscriptions,
            bus_interest: &self.bus_interest,
            p2p_capabilities: &self.p2p_capabilities,
            presence: &self.presence,
            state: &self.state,
        }
    }

    /// [`holdings`](Self::holdings) for a background task to keep.
    pub(super) fn shared_holdings(&self) -> SharedHoldings {
        SharedHoldings {
            sessions: Arc::clone(&self.sessions),
            subscriptions: Arc::clone(&self.subscriptions),
            bus_interest: Arc::clone(&self.bus_interest),
            p2p_capabilities: Arc::clone(&self.p2p_capabilities),
            presence: Arc::clone(&self.presence),
            state: Arc::clone(&self.state),
        }
    }
}

impl SessionHoldings<'_> {
    /// Release everything the router holds for a session. Returns the
    /// session if it was still in the map.
    ///
    /// This is the single teardown used by the connection close path, the
    /// idle sweep, the token recheck and the presence heartbeat, so they
    /// cannot drift apart. It is idempotent: a connection whose session was
    /// already evicted runs it again on exit and finds nothing left to
    /// release.
    pub(super) async fn teardown(&self, session_id: &SessionId) -> Option<Arc<Session>> {
        let session = self.sessions.remove(session_id).map(|(_, session)| session);
        match &session {
            Some(session) => self.teardown_removed(session).await,
            None => self.release_routes(session_id).await,
        }
        session
    }

    /// [`teardown`](Self::teardown) for a session the caller has already
    /// taken out of the map, on a condition of its own.
    pub(super) async fn teardown_removed(&self, session: &Session) {
        self.release_routes(&session.id).await;
        let locks = session.locks.take();
        for address in &locks {
            self.state.release_lock(address, &session.id);
        }
        // Strict locks live in the param buckets.
        #[cfg(feature = "nats")]
        if let Some(store) = self.bus_interest.param_store() {
            store.release_leases(&session.id, locks);
        }
        release_presence(session, self.presence).await;
    }

    /// What is keyed by the session id, released even once the session is
    /// gone from the map.
    async fn release_routes(&self, session_id: &SessionId) {
        self.subscriptions.remove_session(session_id);
        self.bus_interest.remove_session(session_id).await;
        self.p2p_capabilities.unregister(session_id);
    }
}

/// Send a session one error frame without waiting on a full queue.
pub(super) fn send_close_error(session: &Session, code: u16, message: String) {
    crate::delivery::error_now(
        session,
        ErrorMessage {
            code,
            message,
            address: None,
            correlation_id: None,
        },
    );
}

/// Remove a session's presence entry, once. The removal is fenced on this
/// pod's id, so an entry another pod has taken over is left in place. A
/// session that was never recorded (an adapter session, or any session when
/// no store is configured) costs one flag test.
async fn release_presence(session: &Session, presence: &SessionPresence) {
    if session.take_presence_tracked() {
        presence.unregister(&session.id).await;
    }
}

/// Finish evicting a session whose teardown has already run: tell the client
/// why without waiting on a peer that may be gone, stop its connection task,
/// and close the transport. `evict` stops the task directly; the transport
/// close alone would depend on the peer answering it.
pub(super) async fn close_evicted(session: &Session, code: u16, message: String) {
    send_close_error(session, code, message);
    session.evict();
    let _ = session.close().await;
}
