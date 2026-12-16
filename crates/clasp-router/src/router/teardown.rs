//! Releasing a session, shared by every path that ends one.

use super::*;

/// Release everything the router holds for a session: its entry in the
/// session map, its subscriptions, the cross-pod bus interest those
/// registered, its P2P capability, and its presence entry. Returns the
/// session if it was still in the map.
///
/// This is the single teardown used by the connection close path, the idle
/// sweep and the presence heartbeat, so they cannot drift apart. It is
/// idempotent: a connection whose session was already evicted runs it again
/// on exit and finds nothing left to release.
pub(super) async fn teardown_session(
    session_id: &SessionId,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    presence: &SessionPresence,
) -> Option<Arc<Session>> {
    let session = sessions.remove(session_id).map(|(_, session)| session);
    subscriptions.remove_session(session_id);
    bus_interest.remove_session(session_id).await;
    p2p_capabilities.unregister(session_id);
    if let Some(ref session) = session {
        release_presence(session, presence).await;
    }
    session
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
pub(super) async fn release_presence(session: &Session, presence: &SessionPresence) {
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
