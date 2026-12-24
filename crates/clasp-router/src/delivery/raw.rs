//! Writing frames to one session: drop policies, drop accounting and the
//! disconnects they lead to.
//!
//! Nothing here looks at what a frame contains. Every function that takes a
//! frame expects one the caller already admitted (see
//! [`policy`](super::policy)), or one that carries no signal data (ERROR,
//! PING). That is why they are private to the delivery module.

use bytes::Bytes;
use clasp_core::{codec, ErrorMessage, Message, SignalType};
use clasp_transport::{DropPolicy, PushOutcome, TransportError};
use std::sync::Arc;
use tracing::{debug, warn};

use super::Outbox;
use crate::session::{DropOutcome, Session};
use crate::telemetry::SentTally;

/// Write `data` to the session, waiting for room, and count it as activity.
pub(super) async fn send(session: &Session, data: Bytes) -> Result<(), TransportError> {
    session.outbox.send(data).await?;
    session.touch();
    Ok(())
}

/// Write `data` to the session if there is room now, and count it as
/// activity.
pub(super) fn try_send(session: &Session, data: Bytes) -> Result<(), TransportError> {
    session.outbox.try_send(data)?;
    session.touch();
    Ok(())
}

/// Write without waiting, applying `policy` when the outbound queue is full.
/// `key` is the coalesce key (a parameter address), used only by
/// `DropPolicy::Coalesce`.
pub(super) fn try_send_classified(
    session: &Session,
    data: Bytes,
    policy: DropPolicy,
    key: Option<Arc<str>>,
    tally: &mut SentTally,
) -> Result<PushOutcome, TransportError> {
    let outcome = session
        .outbox
        .try_send_classified(data, policy, key, tally)?;
    session.touch();
    Ok(outcome)
}

/// Send a client a liveness PING. Unlike every other send it does not count
/// as activity, or the probe would itself make the session look alive.
pub(crate) fn probe(outbox: &Outbox) {
    if let Ok(ping) = codec::encode(&Message::Ping) {
        // A failed send leaves the probe unanswered, which is the right
        // outcome for a connection that cannot be written to.
        let _ = outbox.try_send(ping);
    }
}

/// The outbound queue drop policy that suits a signal type.
///
/// Params coalesce to their latest value per address, the real-time signal
/// types keep their tail by dropping the oldest queued message, and events
/// are rejected when full so a persistently slow consumer is surfaced (and
/// disconnected) by the drop accounting rather than silently losing events.
pub(super) fn policy_for(signal: SignalType) -> DropPolicy {
    match signal {
        SignalType::Param => DropPolicy::Coalesce,
        SignalType::Stream | SignalType::Gesture | SignalType::Timeline => DropPolicy::DropOldest,
        SignalType::Event => DropPolicy::DropNewest,
    }
}

/// Queue an admitted frame for a session, applying the signal type's drop
/// policy and tracking anything that is not delivered.
///
/// A coalesced message is not counted as a drop: superseding an older
/// queued parameter value with a newer one is the intended behavior, not a
/// loss. An eviction (drop-oldest: the frame was queued, an older one went),
/// a rejection, or an undeliverable message is counted, and for events that
/// drives the slow-consumer disconnect. Whether the frame was queued.
pub(super) fn queue_tracked(
    session: &Arc<Session>,
    data: Bytes,
    signal: SignalType,
    key: Option<Arc<str>>,
) -> bool {
    queue_tallied(session, data, signal, key, &mut SentTally::default())
}

/// [`queue_tracked`], adding a queued frame to `tally` for the caller to
/// record with others (see [`SentTally`]).
pub(super) fn queue_tallied(
    session: &Arc<Session>,
    data: Bytes,
    signal: SignalType,
    key: Option<Arc<str>>,
    tally: &mut SentTally,
) -> bool {
    match try_send_classified(session, data, policy_for(signal), key, tally) {
        Ok(PushOutcome::Queued) => true,
        Ok(PushOutcome::Coalesced) => {
            crate::telemetry::coalesced(signal);
            true
        }
        Ok(PushOutcome::DroppedOldest) => {
            record_drop(session, signal);
            true
        }
        _ => {
            record_drop(session, signal);
            false
        }
    }
}

fn record_drop(session: &Arc<Session>, signal: SignalType) {
    // One line per drop only at debug: a slow client drops thousands. The
    // warning below comes at most once per notification window.
    debug!(
        "Dropping {:?} message to {} (outbound queue full)",
        signal, session.id
    );

    #[cfg(feature = "metrics")]
    metrics::counter!(
        "clasp_signal_drops_total",
        "type" => crate::session::signal_label(signal)
    )
    .increment(1);

    match session.record_drop_of(signal) {
        DropOutcome::Notify => {
            let session = Arc::clone(session);
            let drops = session.drops_in_window();
            tokio::spawn(async move {
                let error = Message::Error(ErrorMessage {
                    code: 503,
                    message: format!(
                        "Buffer overflow: messages being dropped ({} drops in last 10 seconds)",
                        drops
                    ),
                    address: None,
                    correlation_id: None,
                });
                if let Ok(error_bytes) = codec::encode(&error) {
                    if let Err(e) = send(&session, error_bytes).await {
                        warn!("Failed to send drop notification to {}: {}", session.id, e);
                    } else {
                        warn!(
                            "Session {} is not keeping up: {} messages dropped in the last 10 seconds",
                            session.id, drops
                        );
                    }
                }
            });
        }
        DropOutcome::Disconnect => {
            // Persistently slow Event consumer: tell it why, then close the
            // connection so it can reconnect and resync instead of leaking
            // events indefinitely.
            let session = Arc::clone(session);
            let dropped = session.drops_by_type(SignalType::Event);
            warn!(
                "Disconnecting session {}: persistently slow Event consumer ({} events dropped)",
                session.id, dropped
            );
            #[cfg(feature = "metrics")]
            metrics::counter!("clasp_slow_consumer_disconnects_total").increment(1);
            tokio::spawn(async move {
                let error = Message::Error(ErrorMessage {
                    code: 503,
                    message: "Disconnected: too many events dropped. Reconnect to resync."
                        .to_string(),
                    address: None,
                    correlation_id: None,
                });
                if let Ok(error_bytes) = codec::encode(&error) {
                    let _ = send(&session, error_bytes).await;
                }
                let _ = session.close().await;
            });
        }
        DropOutcome::Silent => {}
    }
}

/// Queue an admitted LOGGED frame without waiting. False if the queue is
/// full.
pub(super) fn queue_logged(session: &Session, frame: Bytes) -> bool {
    matches!(
        try_send_classified(
            session,
            frame,
            policy_for(SignalType::Event),
            None,
            &mut SentTally::default()
        ),
        Ok(PushOutcome::Queued) | Ok(PushOutcome::Coalesced)
    )
}

/// Close a session whose resumable subscription cannot keep up, telling it
/// to reconnect and resume.
pub(crate) fn disconnect_lagging(session: &Arc<Session>) {
    disconnect_to_resume(session, "a resumable subscription fell behind");
}

/// Close a session so that its client reconnects and resumes from its
/// cursors, with `reason` in the ERROR it is sent first.
pub(crate) fn disconnect_to_resume(session: &Arc<Session>, reason: &'static str) {
    if !session.begin_disconnect() {
        return;
    }
    warn!("Disconnecting session {}: {}", session.id, reason);
    let session = Arc::clone(session);
    tokio::spawn(async move {
        let error = Message::Error(ErrorMessage {
            code: 503,
            message: format!("Disconnected: {reason}. Reconnect to resume."),
            address: None,
            correlation_id: None,
        });
        if let Ok(bytes) = codec::encode(&error) {
            let _ = send(&session, bytes).await;
        }
        let _ = session.close().await;
    });
}
