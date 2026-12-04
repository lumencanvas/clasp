//! PUBLISH message handler -- broadcasts events to subscribers.

use bytes::Bytes;
use clasp_core::{codec, ErrorMessage, Message, SecurityMode, SignalType};
use tracing::{debug, warn};

use super::{broadcast_to_subscriber_list, HandlerContext, MessageResult};
use crate::gesture::GestureResult;
use crate::p2p::{analyze_address, P2PAddressType};

pub(crate) async fn handle(
    pub_msg: &clasp_core::PublishMessage,
    original_msg: &Message,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;

    // See pentest PAT-01: Scope Bypass
    if ctx.security_mode == SecurityMode::Authenticated
        && !session.has_write_scope(
            &pub_msg.address,
            pub_msg.signal.unwrap_or(SignalType::Event),
        )
    {
        warn!(
            "Session {} denied PUBLISH to {} - insufficient scope",
            session.id, pub_msg.address
        );
        let error = Message::Error(ErrorMessage {
            code: 301,
            message: "Insufficient scope for publish operation".to_string(),
            address: Some(pub_msg.address.clone()),
            correlation_id: None,
        });
        let bytes = codec::encode(&error).ok()?;
        return Some(MessageResult::Send(bytes));
    }

    // SECURITY: Federation namespace enforcement -- prevents a compromised or
    // misconfigured peer from publishing events outside its declared namespaces.
    // Without this check, a peer could inject arbitrary events on the hub router.
    // See pentest FED-01: Namespace Escape, FED-10: Cross-Namespace Write
    #[cfg(feature = "federation")]
    if session.is_federation_peer() {
        let namespaces = session.federation_namespaces();
        if !namespaces.is_empty() {
            let in_scope = namespaces
                .iter()
                .any(|ns| clasp_core::address::glob_match(ns, &pub_msg.address));
            if !in_scope {
                warn!(
                    "Federation peer {} denied PUBLISH to {} - outside declared namespaces",
                    session.id, pub_msg.address
                );
                let error = Message::Error(ErrorMessage {
                    code: 403,
                    message: "PUBLISH outside declared federation namespace".to_string(),
                    address: Some(pub_msg.address.clone()),
                    correlation_id: None,
                });
                let bytes = codec::encode(&error).ok()?;
                return Some(MessageResult::Send(bytes));
            }
        }
    }

    if let Some(ref validator) = ctx.write_validator {
        let pub_value = pub_msg
            .value
            .as_ref()
            .cloned()
            .unwrap_or(clasp_core::Value::Null);
        if let Err(reason) =
            validator.validate_write(&pub_msg.address, &pub_value, session, ctx.state)
        {
            warn!(
                "Session {} denied PUBLISH to {} by write validator: {}",
                session.id, pub_msg.address, reason
            );
            let error = Message::Error(ErrorMessage {
                code: 403,
                message: reason,
                address: Some(pub_msg.address.clone()),
                correlation_id: None,
            });
            let bytes = codec::encode(&error).ok()?;
            return Some(MessageResult::Send(bytes));
        }
    }

    // P2P signal and announce addresses take their own route.
    if let Some(result) = handle_p2p(pub_msg, original_msg, ctx, session).await {
        return result;
    }

    let signal_type = pub_msg.signal;

    // Check for gesture coalescing
    if let Some(registry) = ctx.gesture_registry {
        if signal_type == Some(SignalType::Gesture) {
            match registry.process(pub_msg) {
                GestureResult::Forward(messages) => {
                    for forward_msg in messages {
                        let msg_to_send = Message::Publish(forward_msg.clone());
                        let subscribers = ctx
                            .subscriptions
                            .find_subscribers(&forward_msg.address, signal_type);
                        if let Ok(bytes) = codec::encode(&msg_to_send) {
                            broadcast_to_subscriber_list(
                                &bytes,
                                &subscribers,
                                ctx.sessions,
                                Some(&session.id),
                                signal_type.unwrap_or(SignalType::Event),
                                None,
                            );

                            // Cross-pod: forward this coalesced gesture frame to
                            // interested pods. The receiving pod fans it out as
                            // is (it does not re-coalesce). Skipped on the
                            // default in-process bus.
                            if ctx.bus_interest.is_active() {
                                ctx.bus_interest.publish(&forward_msg.address, bytes).await;
                            }
                        }
                    }
                    return Some(MessageResult::None);
                }
                GestureResult::Buffered => {
                    return Some(MessageResult::None);
                }
                GestureResult::PassThrough => {}
            }
        }
    }

    let subscribers = ctx
        .subscriptions
        .find_subscribers(&pub_msg.address, signal_type);

    #[cfg(feature = "metrics")]
    metrics::histogram!("clasp_broadcast_fanout").record(subscribers.len() as f64);

    if let Ok(bytes) = codec::encode(original_msg) {
        broadcast_to_subscriber_list(
            &bytes,
            &subscribers,
            ctx.sessions,
            Some(&session.id),
            signal_type.unwrap_or(SignalType::Event),
            None,
        );

        // Cross-pod fan-out: forward to other pods with interest. Skipped
        // entirely for the in-process default bus (is_active is false), so a
        // single node is unaffected. The receiving pod re-matches against its
        // local trie.
        if ctx.bus_interest.is_active() {
            ctx.bus_interest.publish(&pub_msg.address, bytes).await;
        }
    }

    #[cfg(feature = "journal")]
    ctx.state.journal_publish(
        &pub_msg.address,
        signal_type.unwrap_or(SignalType::Event),
        pub_msg.value.as_ref(),
        &session.id,
    );

    #[cfg(feature = "rules")]
    if let Some(ref engine) = ctx.rules_engine {
        let pub_value = pub_msg
            .value
            .as_ref()
            .cloned()
            .unwrap_or(clasp_core::Value::Null);
        let actions = engine.lock().evaluate(
            &pub_msg.address,
            &pub_value,
            signal_type.unwrap_or(SignalType::Event),
            Some(session.id.as_str()),
            |addr| ctx.state.get(addr),
        );
        if !actions.is_empty() {
            crate::router::execute_rule_actions(
                actions,
                ctx.state,
                ctx.sessions,
                ctx.subscriptions,
            );
        }
    }

    Some(MessageResult::None)
}

/// What became of a P2P signal whose target is not on this pod.
enum RemoteSignal {
    /// Handed to the bus for the pod that holds the target.
    Forwarded,
    /// No pod holds the target, as far as this pod can tell.
    NotFound,
    /// The lookup or the hand-over failed, so the target's state is unknown.
    Unavailable,
}

/// Route a P2P signal to the pod that holds `target_session`.
///
/// Runs only after the caller's scope and write-validator checks passed and
/// the local session map had no such session. Does nothing, and answers
/// `NotFound`, unless cluster direct routing is active: a cross-pod bus AND a
/// presence store. A single node therefore behaves exactly as before.
///
/// The frame travels inside a [`clasp_bus::DeliveryEnvelope`] on the owning
/// pod's mailbox subject, and nowhere else. It is never published under the
/// address subject space, so a client subscribed to `/clasp/p2p/signal/**` or
/// `/**` on any pod cannot observe signals meant for another session.
///
/// Delivery is at most once. `Forwarded` means the bus accepted the frame,
/// not that the target received it: if the owning pod crashed, its presence
/// entries keep pointing at it until the store TTL runs out, and signals sent
/// in that window are lost without an error. If the target disconnected on
/// the way, the owning pod drops the frame and counts a miss. There is one
/// hop only; the owning pod never forwards.
async fn forward_signal_to_owner(
    ctx: &HandlerContext<'_>,
    target_session: &str,
    frame: Bytes,
) -> RemoteSignal {
    if !ctx.presence.is_enabled() || !ctx.bus_interest.is_active() {
        return RemoteSignal::NotFound;
    }
    // The envelope length field cannot carry a longer id, and no real
    // session id comes near it.
    if target_session.len() > clasp_bus::MAX_DELIVERY_TARGET_LEN {
        return RemoteSignal::NotFound;
    }
    let owner = match ctx.presence.find_pod(target_session).await {
        Ok(Some(owner)) => owner,
        Ok(None) => return RemoteSignal::NotFound,
        Err(e) => {
            warn!(
                "Presence lookup for P2P signal target {} failed: {}",
                target_session, e
            );
            return RemoteSignal::Unavailable;
        }
    };
    if owner == ctx.presence.pod_id() {
        // The store says the session is here and the session map says it is
        // not: the entry is stale (the session just ended, or its unregister
        // failed). Publishing to our own mailbox would go nowhere.
        debug!(
            "Presence entry for {} points at this pod but the session is gone",
            target_session
        );
        return RemoteSignal::NotFound;
    }
    let envelope = clasp_bus::DeliveryEnvelope {
        target_session: target_session.to_string(),
        frame,
    };
    let subject = clasp_bus::delivery_subject(&owner);
    match ctx
        .bus_interest
        .publish_subject(&subject, envelope.encode())
        .await
    {
        Ok(()) => {
            debug!(
                "P2P signal for {} forwarded to pod {}",
                target_session, owner
            );
            RemoteSignal::Forwarded
        }
        Err(e) => {
            warn!(
                "Forwarding P2P signal for {} to pod {} failed: {}",
                target_session, owner, e
            );
            RemoteSignal::Unavailable
        }
    }
}

/// Route a PUBLISH to a P2P address. Returns `None` for any other address, so
/// the caller carries on with the ordinary route, and otherwise the result to
/// give the sender.
///
/// A signal goes to its one target session, on this pod or through its pod's
/// mailbox, and never through the address space, where any subscriber to
/// `/clasp/p2p/signal/**` or `/**` would see it. A BUNDLE routes its PUBLISHes
/// through here too, for the same reason. The caller has already checked
/// scope and write rules.
pub(super) async fn handle_p2p(
    pub_msg: &clasp_core::PublishMessage,
    original_msg: &Message,
    ctx: &HandlerContext<'_>,
    session: &crate::session::Session,
) -> Option<Option<MessageResult>> {
    match analyze_address(&pub_msg.address) {
        P2PAddressType::Signal { target_session } => {
            debug!("P2P signal from {} to {}", session.id, target_session);
            if let Ok(bytes) = codec::encode(original_msg) {
                if let Some(target) = ctx.sessions.get(&target_session) {
                    let _ = target.send(bytes).await;
                } else {
                    // Not on this pod. In a cluster the target may be held by
                    // another pod, which gets the exact frame a local target
                    // would have been sent.
                    let (code, message) =
                        match forward_signal_to_owner(ctx, &target_session, bytes).await {
                            RemoteSignal::Forwarded => return Some(Some(MessageResult::None)),
                            RemoteSignal::NotFound => {
                                warn!("P2P signal target session not found: {}", target_session);
                                (404, format!("Target session not found: {}", target_session))
                            }
                            RemoteSignal::Unavailable => (
                                501,
                                format!("Target session could not be reached: {}", target_session),
                            ),
                        };
                    let error = Message::Error(ErrorMessage {
                        code,
                        message,
                        address: Some(pub_msg.address.clone()),
                        correlation_id: None,
                    });
                    return Some(codec::encode(&error).ok().map(MessageResult::Send));
                }
            }
            Some(Some(MessageResult::None))
        }
        P2PAddressType::Announce => {
            debug!("P2P announce from session {}", session.id);
            ctx.p2p_capabilities.register(&session.id);

            let subscribers = ctx.subscriptions.find_subscribers(&pub_msg.address, None);
            if let Ok(bytes) = codec::encode(original_msg) {
                broadcast_to_subscriber_list(
                    &bytes,
                    &subscribers,
                    ctx.sessions,
                    Some(&session.id),
                    pub_msg.signal.unwrap_or(SignalType::Event),
                    None,
                );

                // Cross-pod: an announce is how peers learn a session id, so
                // it has to reach announce subscribers on every pod, exactly
                // like an ordinary PUBLISH. The bus does not echo it back to
                // this pod, and a receiving pod fans it out without publishing
                // again, so it is delivered once per subscriber and cannot
                // loop. Only the announce takes this route: a signal for one
                // session never enters the address subject space (see
                // `forward_signal_to_owner`). Skipped on the default
                // in-process bus.
                if ctx.bus_interest.is_active() {
                    ctx.bus_interest.publish(&pub_msg.address, bytes).await;
                }
            }
            Some(Some(MessageResult::None))
        }
        P2PAddressType::NotP2P => None,
    }
}
