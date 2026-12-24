//! The idle sweep: probe sessions that have gone quiet, and evict those
//! that stay silent.

use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use tracing::{debug, info};

use super::{close_evicted, SessionHoldings};
use crate::session::{Session, SessionId};

/// One pass of the idle sweep over every session that has been idle for
/// longer than `timeout`. Returns how many sessions were evicted.
///
/// Idle is not the same as gone. A client that is quiet in both directions
/// for longer than the timeout, such as a sensor that publishes every ten
/// minutes, is still a working client. So the sweep asks before it evicts:
/// the first pass that finds a session idle sends it a PING, and only a
/// session that is still silent on a later pass is evicted. A client that
/// answers (PONG, or anything else) keeps its session and its subscriptions.
/// A session is therefore evicted one sweep interval after it passes the
/// timeout, not at the timeout itself.
///
/// An evicted session is torn down exactly as a disconnect would, and then
/// its connection is closed. Closing matters. Without it the connection task
/// keeps running with a session the router no longer routes to: the client
/// stays connected but silently receives nothing, with no cue to reconnect.
pub(super) async fn evict_idle_sessions(timeout: Duration, holdings: SessionHoldings<'_>) -> usize {
    let mut evicted = 0;
    for session_id in idle_sessions(timeout, holdings.sessions) {
        if evict_if_still_idle(&session_id, timeout, holdings).await {
            evicted += 1;
        }
    }
    evicted
}

/// The sessions that have been idle for longer than `timeout` right now.
pub(super) fn idle_sessions(
    timeout: Duration,
    sessions: &DashMap<SessionId, Arc<Session>>,
) -> Vec<SessionId> {
    sessions
        .iter()
        .filter(|entry| entry.value().idle_duration() > timeout)
        .map(|entry| entry.key().clone())
        .collect()
}

/// Handle one session the scan listed as idle. Evicts it and returns `true`
/// if it is still idle and left an earlier probe unanswered. Otherwise the
/// session stays, and if it is idle it is sent a probe for the next pass to
/// judge.
pub(super) async fn evict_if_still_idle(
    session_id: &SessionId,
    timeout: Duration,
    holdings: SessionHoldings<'_>,
) -> bool {
    // Re-check under the map lock: the session may have become active since
    // the scan, in which case it stays.
    let removed = holdings.sessions.remove_if(session_id, |_, session| {
        session.idle_duration() > timeout && session.idle_probe_unanswered()
    });
    let Some((_, session)) = removed else {
        let idle = holdings
            .sessions
            .get(session_id)
            .map(|entry| Arc::clone(entry.value()))
            .filter(|session| session.idle_duration() > timeout);
        if let Some(session) = idle {
            debug!("Session {} is idle, probing before eviction", session_id);
            session.send_idle_probe();
        }
        return false;
    };
    info!(
        "Session {} timed out after {:?} idle",
        session_id,
        session.idle_duration()
    );
    holdings.teardown_removed(&session).await;

    // An idle session is often one whose peer is no longer there, so the
    // close does not wait for the peer.
    close_evicted(
        &session,
        502,
        format!(
            "Session timed out after {} seconds idle. Reconnect to resume.",
            timeout.as_secs()
        ),
    )
    .await;
    true
}
