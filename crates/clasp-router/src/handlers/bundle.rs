//! BUNDLE message handler -- atomic multi-message operations.
//!
//! Validates all inner SET/PUBLISH messages before applying any (two-phase
//! commit). If any message fails scope or write validation, the entire
//! bundle is rejected.

use clasp_core::{codec, AckMessage, ErrorMessage, Message, SecurityMode, SetMessage, SignalType};
use tracing::{debug, error, warn};

use super::{broadcast_to_subscriber_list, HandlerContext, MessageResult};

pub(crate) async fn handle(
    bundle: &clasp_core::BundleMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;

    // PHASE 1: Validate ALL messages first (atomic validation)
    let mut validated_sets: Vec<&SetMessage> = Vec::new();
    let mut validated_pubs: Vec<&clasp_core::PublishMessage> = Vec::new();

    for inner_msg in &bundle.messages {
        match inner_msg {
            Message::Set(set) => {
                if ctx.security_mode == SecurityMode::Authenticated
                    && !session.has_write_scope(&set.address, SignalType::Param)
                {
                    warn!(
                        "Session {} denied bundled SET to {} - rejecting entire bundle",
                        session.id, set.address
                    );
                    let err = Message::Error(ErrorMessage {
                        code: 403,
                        message: format!(
                            "Bundle rejected: insufficient scope for SET to {}",
                            set.address
                        ),
                        address: Some(set.address.clone()),
                        correlation_id: None,
                    });
                    let err_bytes = codec::encode(&err).ok()?;
                    return Some(MessageResult::Send(err_bytes));
                }

                if let Some(ref validator) = ctx.write_validator {
                    if let Err(reason) =
                        validator.validate_write(&set.address, &set.value, session, ctx.state)
                    {
                        warn!(
                            "Session {} denied bundled SET to {} by write validator - rejecting entire bundle: {}",
                            session.id, set.address, reason
                        );
                        let err = Message::Error(ErrorMessage {
                            code: 403,
                            message: format!("Bundle rejected: {}", reason),
                            address: Some(set.address.clone()),
                            correlation_id: None,
                        });
                        let err_bytes = codec::encode(&err).ok()?;
                        return Some(MessageResult::Send(err_bytes));
                    }
                }

                validated_sets.push(set);
            }
            Message::Publish(pub_msg) => {
                if ctx.security_mode == SecurityMode::Authenticated
                    && !session.has_write_scope(
                        &pub_msg.address,
                        pub_msg.signal.unwrap_or(SignalType::Event),
                    )
                {
                    warn!(
                        "Session {} denied bundled PUBLISH to {} - rejecting entire bundle",
                        session.id, pub_msg.address
                    );
                    let err = Message::Error(ErrorMessage {
                        code: 403,
                        message: format!(
                            "Bundle rejected: insufficient scope for PUBLISH to {}",
                            pub_msg.address
                        ),
                        address: Some(pub_msg.address.clone()),
                        correlation_id: None,
                    });
                    let err_bytes = codec::encode(&err).ok()?;
                    return Some(MessageResult::Send(err_bytes));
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
                            "Session {} denied bundled PUBLISH to {} by write validator - rejecting entire bundle: {}",
                            session.id, pub_msg.address, reason
                        );
                        let err = Message::Error(ErrorMessage {
                            code: 403,
                            message: format!("Bundle rejected: {}", reason),
                            address: Some(pub_msg.address.clone()),
                            correlation_id: None,
                        });
                        let err_bytes = codec::encode(&err).ok()?;
                        return Some(MessageResult::Send(err_bytes));
                    }
                }

                validated_pubs.push(pub_msg);
            }
            _ => {
                debug!("Ignoring {:?} message type in bundle", inner_msg);
            }
        }
    }

    // PHASE 2: Apply all validated changes atomically
    let mut applied_revisions: Vec<(String, u64)> = Vec::new();

    for set in &validated_sets {
        match ctx.state.apply_set(set, &session.id) {
            Ok(revision) => {
                applied_revisions.push((set.address.clone(), revision));

                let subscribers = ctx
                    .subscriptions
                    .find_subscribers(&set.address, Some(SignalType::Param));

                let mut updated_set: SetMessage = (*set).clone();
                updated_set.revision = Some(revision);
                let broadcast_msg = Message::Set(updated_set);

                if let Ok(bytes) = codec::encode(&broadcast_msg) {
                    broadcast_to_subscriber_list(
                        &bytes,
                        &subscribers,
                        ctx.sessions,
                        None,
                        SignalType::Param,
                        Some(std::sync::Arc::from(set.address.as_str())),
                    );

                    // Cross-pod: forward the bundled Param change (with its
                    // assigned revision) to interested pods, as set.rs does for a
                    // standalone SET. Skipped on the default in-process bus.
                    if ctx.bus_interest.is_active() {
                        ctx.bus_interest.publish(&set.address, bytes).await;
                    }
                }
            }
            Err(e) => {
                error!("Bundle SET apply failed after validation: {}", e);
            }
        }
    }

    for pub_msg in &validated_pubs {
        let inner_msg = Message::Publish((*pub_msg).clone());

        // A P2P signal or announce takes the same route as when it is sent on
        // its own. Fanning a signal out by address would show it to every
        // `/clasp/p2p/signal/**` or `/**` subscriber, on this pod and, through
        // the bus, on every other pod. An error for the signal goes to the
        // sender as it would for a standalone PUBLISH; the bundle is still
        // acknowledged.
        if let Some(result) = super::publish::handle_p2p(pub_msg, &inner_msg, ctx, session).await {
            if let Some(MessageResult::Send(error)) = result {
                let _ = ctx.sender.send(error).await;
            }
            continue;
        }

        let subscribers = ctx
            .subscriptions
            .find_subscribers(&pub_msg.address, pub_msg.signal);

        if let Ok(bytes) = codec::encode(&inner_msg) {
            broadcast_to_subscriber_list(
                &bytes,
                &subscribers,
                ctx.sessions,
                Some(&session.id),
                pub_msg.signal.unwrap_or(SignalType::Event),
                None,
            );

            // Cross-pod: forward the bundled event to interested pods, as
            // publish.rs does for a standalone PUBLISH. Skipped on the default
            // in-process bus.
            if ctx.bus_interest.is_active() {
                ctx.bus_interest.publish(&pub_msg.address, bytes).await;
            }
        }
    }

    let ack = Message::Ack(AckMessage {
        address: None,
        revision: applied_revisions.last().map(|(_, r)| *r),
        locked: None,
        holder: None,
        correlation_id: None,
    });
    let ack_bytes = codec::encode(&ack).ok()?;
    Some(MessageResult::Send(ack_bytes))
}
