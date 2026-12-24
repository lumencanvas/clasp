//! SUBSCRIBE / UNSUBSCRIBE message handlers.
//!
//! Manages per-session subscriptions with glob-pattern matching, enforces
//! per-session subscription limits, and sends filtered snapshots on subscribe.

use clasp_core::{AckMessage, ErrorMessage, Message, SecurityMode};
use std::sync::Arc;
use tracing::{debug, warn};

use super::{HandlerContext, MessageResult};
use crate::event_log::EventLog;
use crate::session::Session;
use crate::subscription::Subscription;

pub(crate) async fn handle_subscribe(
    sub: &clasp_core::SubscribeMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;

    let held = session.subscriptions();
    let current_subs = held.len();
    let max_subs = ctx.deliverer.max_subscriptions();
    // Resubscribing with an id the session already holds replaces it, so it
    // does not count against the limit.
    let replaces = held.contains(&sub.id);
    if max_subs > 0 && current_subs >= max_subs && !replaces {
        warn!(
            "Session {} subscription limit reached ({}/{})",
            session.id, current_subs, max_subs
        );
        #[cfg(feature = "metrics")]
        metrics::counter!("clasp_errors_total", "code" => "429").increment(1);
        let error = Message::Error(ErrorMessage {
            code: 429,
            message: format!("Subscription limit reached (max {})", max_subs),
            address: Some(sub.pattern.clone()),
            correlation_id: None,
        });
        return Some(MessageResult::Send(error));
    }

    if ctx.security_mode == SecurityMode::Authenticated && !session.may_read_pattern(&sub.pattern) {
        warn!(
            "Session {} denied SUBSCRIBE to {} - insufficient scope",
            session.id, sub.pattern
        );
        let error = Message::Error(ErrorMessage {
            code: 301,
            message: "Insufficient scope for subscription".to_string(),
            address: Some(sub.pattern.clone()),
            correlation_id: None,
        });
        return Some(MessageResult::Send(error));
    }

    match Subscription::new(
        sub.id,
        session.id.clone(),
        &sub.pattern,
        sub.types.clone(),
        sub.options.clone().unwrap_or_default(),
    ) {
        Ok(subscription) => {
            // Register cross-pod interest first, so signals matching this
            // pattern from other pods reach us (no-op on the in-process
            // default bus), and so a pod at its bus subject limit can refuse
            // before anything else changes. If this id displaced a prior
            // subscription with a different pattern, the registration it held
            // is released by the same call.
            if !ctx
                .bus_interest
                .add(&session.id, sub.id, &sub.pattern)
                .await
            {
                let error = Message::Error(ErrorMessage {
                    code: 429,
                    message: "This server has reached its limit of distinct subscription \
                              patterns"
                        .to_string(),
                    address: Some(sub.pattern.clone()),
                    correlation_id: None,
                });
                return Some(MessageResult::Send(error));
            }

            // A resumable subscription starts holding logged events before it
            // can match any, so none can overtake its replay.
            let resume = match (ctx.event_log, subscription.options.resume) {
                (Some(log), Some(cursor)) => {
                    let mut state = session.resume_state();
                    state.subscriptions.retain(|s| s.id != sub.id);
                    state.subscriptions.push(subscription.clone());
                    if state.pending.is_none() {
                        state.pending = Some(Vec::new());
                    }
                    Some((Arc::clone(log), cursor, subscription.clone()))
                }
                _ => {
                    session
                        .resume_state()
                        .subscriptions
                        .retain(|s| s.id != sub.id);
                    None
                }
            };

            let limited = crate::throttle::Limit::of(&subscription.options).is_some();
            #[cfg(feature = "nats")]
            let pattern = subscription.pattern.clone();
            ctx.subscriptions.add(subscription);
            session.add_subscription(sub.id);
            if limited || session.throttle.is_active() {
                session
                    .throttle
                    .sync(&ctx.subscriptions.of_session(&session.id));
            }
            #[cfg(feature = "metrics")]
            metrics::gauge!("clasp_subscriptions_active").increment(1.0);
            debug!("Session {} subscribed to {}", session.id, sub.pattern);

            #[cfg(feature = "nats")]
            if !log_reads(&pattern, ctx).await && resume.is_some() {
                // Its replay would end where this pod's consumer does not
                // read yet, so events in between would be missed silently.
                session.resume_state().pending = None;
                crate::delivery::disconnect_to_resume(
                    session,
                    "the event log is not read for this subscription yet",
                );
                return Some(MessageResult::None);
            }

            let snapshot = ctx.state.snapshot(&sub.pattern);
            ctx.deliverer
                .send_live_snapshot(session, snapshot.params, false)
                .await;

            if let Some((log, cursor, subscription)) = resume {
                // u64::MAX asks to start from the present, which is known
                // only now that the consumer reads the subscription.
                let cursor = if cursor == u64::MAX {
                    log.last_seq()
                } else {
                    cursor
                };
                catch_up(&log, cursor, &subscription, session, ctx).await;
            }
        }
        Err(e) => {
            warn!("Invalid subscription pattern: {}", e);
            let error = Message::Error(ErrorMessage {
                code: 202,
                message: e.to_string(),
                address: Some(sub.pattern.clone()),
                correlation_id: None,
            });
            return Some(MessageResult::Send(error));
        }
    }

    Some(MessageResult::None)
}

/// Whether this pod's consumer of a shared event log reads what `pattern`
/// can match, waiting for a restart that makes it read it. Does not wait
/// while the bus is down. True without a shared log.
#[cfg(feature = "nats")]
async fn log_reads(pattern: &clasp_core::address::Pattern, ctx: &HandlerContext<'_>) -> bool {
    let Some(shared) = ctx.event_log.as_ref().and_then(|log| log.as_shared()) else {
        return true;
    };
    let bus = ctx.bus_interest;
    let wait = if !bus.is_active() || bus.connected() {
        crate::event_log::COVER_WAIT
    } else {
        std::time::Duration::ZERO
    };
    shared.covered(pattern, wait).await
}

/// Send a resumable subscription what it missed, then let it go live.
///
/// The logged events after `cursor` that it matches are merged with the
/// events held for the session since the subscription was registered, and
/// sent in sequence order, waiting for the connection as needed. Events that
/// arrive meanwhile are held and sent in further rounds until none are
/// left; then the hold is lifted under the same lock, so no event slips past
/// in between. Finally an ACK tells the client the log position it has
/// caught up to, so it has a cursor even if nothing matched.
async fn catch_up(
    log: &EventLog,
    cursor: u64,
    subscription: &Subscription,
    session: &Arc<Session>,
    ctx: &HandlerContext<'_>,
) {
    let pattern = subscription.pattern.address().as_str().to_string();
    let replay = match log.read_after(cursor, subscription, &session.id).await {
        Ok(replay) => replay,
        Err(e) => {
            // Without the replay the client would miss events silently.
            // Closing the session makes it come back and try again.
            warn!(
                "Could not read the event log for {} on session {}: {}",
                pattern, session.id, e
            );
            session.resume_state().pending = None;
            crate::delivery::disconnect_to_resume(session, "the event log could not be read");
            return;
        }
    };
    if replay.expired {
        let error = Message::Error(ErrorMessage {
            code: 410,
            message: "Replay cursor expired: some events after it are no longer held".to_string(),
            address: Some(pattern.clone()),
            correlation_id: Some(subscription.id),
        });
        let _ = ctx.deliverer.reply(session, &error).await;
    }

    let mut batch = replay.events;
    let mut sent_through = 0u64;
    loop {
        {
            let mut state = session.resume_state();
            if state.overflowed {
                state.pending = None;
                state.overflowed = false;
                drop(state);
                crate::delivery::disconnect_lagging(session);
                return;
            }
            let pending = state.pending.get_or_insert_with(Vec::new);
            if batch.is_empty() && pending.is_empty() {
                state.pending = None;
                break;
            }
            batch.append(pending);
        }
        batch.sort_by_key(|e| e.seq);
        batch.dedup_by_key(|e| e.seq);
        for event in batch.drain(..) {
            if event.seq <= sent_through {
                continue;
            }
            if ctx.deliverer.send_logged(session, &event).await.is_err() {
                session.resume_state().pending = None;
                return;
            }
            sent_through = event.seq;
        }
    }

    let ack = Message::Ack(AckMessage {
        address: Some(pattern),
        revision: Some(replay.through.max(sent_through)),
        locked: None,
        holder: None,
        correlation_id: Some(subscription.id),
    });
    let _ = ctx.deliverer.reply(session, &ack).await;
}

pub(crate) async fn handle_unsubscribe(
    unsub: &clasp_core::UnsubscribeMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;
    ctx.subscriptions.remove(&session.id, unsub.id);
    session
        .resume_state()
        .subscriptions
        .retain(|s| s.id != unsub.id);
    // Release the cross-pod interest this subscription registered, if any
    // (no-op on the default bus).
    ctx.bus_interest.remove(&session.id, unsub.id).await;
    session.remove_subscription(unsub.id);
    #[cfg(feature = "metrics")]
    metrics::gauge!("clasp_subscriptions_active").decrement(1.0);
    Some(MessageResult::None)
}
