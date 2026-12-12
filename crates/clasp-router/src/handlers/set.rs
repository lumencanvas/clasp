//! SET message handler -- applies state changes and broadcasts to subscribers.

use clasp_core::{codec, AckMessage, ErrorMessage, Message, SecurityMode, SignalType};
use tracing::warn;

use super::{HandlerContext, MessageResult};

pub(crate) async fn handle(
    set: &clasp_core::SetMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;

    // See pentest PAT-05: Subscription Scope Escape
    if ctx.security_mode == SecurityMode::Authenticated
        && !session.has_write_scope(&set.address, SignalType::Param)
    {
        warn!(
            "Session {} denied SET to {} - insufficient scope",
            session.id, set.address
        );
        let error = Message::Error(ErrorMessage {
            code: 301,
            message: "Insufficient scope for write operation".to_string(),
            address: Some(set.address.clone()),
            correlation_id: None,
        });
        return Some(MessageResult::Send(error));
    }

    // SECURITY: Federation namespace enforcement -- prevents a compromised or
    // misconfigured peer from writing to addresses outside its declared namespaces.
    // Without this check, a peer could overwrite arbitrary state on the hub router.
    // See pentest FED-01: Namespace Escape, FED-10: Cross-Namespace Write
    #[cfg(feature = "federation")]
    if session.is_federation_peer() {
        let namespaces = session.federation_namespaces();
        if !namespaces.is_empty() {
            let in_scope = namespaces
                .iter()
                .any(|ns| clasp_core::address::glob_match(ns, &set.address));
            if !in_scope {
                warn!(
                    "Federation peer {} denied SET to {} - outside declared namespaces",
                    session.id, set.address
                );
                let error = Message::Error(ErrorMessage {
                    code: 403,
                    message: "SET outside declared federation namespace".to_string(),
                    address: Some(set.address.clone()),
                    correlation_id: None,
                });
                return Some(MessageResult::Send(error));
            }
        }
    }

    if let Some(ref validator) = ctx.write_validator {
        if let Err(reason) = validator.validate_write(&set.address, &set.value, session, ctx.state)
        {
            warn!(
                "Session {} denied SET to {} by write validator: {}",
                session.id, set.address, reason
            );
            let error = Message::Error(ErrorMessage {
                code: 403,
                message: reason,
                address: Some(set.address.clone()),
                correlation_id: None,
            });
            return Some(MessageResult::Send(error));
        }
    }

    // Apply signal transforms if configured (LensVM WASM transforms)
    let transformed;
    let set = if let Some(ref transforms) = ctx.transforms {
        if let Some(new_value) = transforms.transform(&set.address, &set.value) {
            transformed = clasp_core::SetMessage {
                value: new_value,
                ..set.clone()
            };
            &transformed
        } else {
            set
        }
    } else {
        set
    };

    match ctx.state.apply_set(set, &session.id) {
        Ok(revision) => {
            let subscribers = ctx
                .subscriptions
                .find_subscribers(&set.address, Some(SignalType::Param));

            #[cfg(feature = "metrics")]
            metrics::histogram!("clasp_broadcast_fanout").record(subscribers.len() as f64);

            let mut updated_set = set.clone();
            updated_set.revision = Some(revision);
            let broadcast_msg = Message::Set(updated_set);

            if let Ok(bytes) = codec::encode(&broadcast_msg) {
                ctx.deliverer
                    .fanout(&broadcast_msg, &bytes, &subscribers, None);

                // Cross-pod propagation: forward the Param change (with its
                // assigned revision) to other pods with interest. Skipped on the
                // in-process default bus (is_active is false), so a single node
                // is unaffected. The receiving pod applies it revision-aware and
                // re-matches against its own local trie.
                if ctx.bus_interest.is_active() {
                    ctx.bus_interest.publish(&set.address, bytes).await;
                }
            }

            #[cfg(feature = "rules")]
            if let Some(ref engine) = ctx.rules_engine {
                let actions = engine.lock().evaluate(
                    &set.address,
                    &set.value,
                    SignalType::Param,
                    Some(session.id.as_str()),
                    |addr| ctx.state.get(addr),
                );
                if !actions.is_empty() {
                    crate::router::execute_rule_actions_across_pods(
                        actions,
                        ctx.deliverer,
                        ctx.bus_interest,
                    )
                    .await;
                }
            }

            let ack = Message::Ack(AckMessage {
                address: Some(set.address.clone()),
                revision: Some(revision),
                locked: None,
                holder: None,
                correlation_id: None,
            });
            Some(MessageResult::Send(ack))
        }
        Err(e) => {
            #[cfg(feature = "metrics")]
            metrics::counter!("clasp_errors_total", "code" => "400").increment(1);
            let (code, message) = match e {
                // The holder is a session id: do not tell other clients.
                clasp_core::state::UpdateError::LockHeld { .. } => (
                    clasp_core::error::ErrorCode::LockHeld as u16,
                    "Parameter is locked by another session".to_string(),
                ),
                other => (400, other.to_string()),
            };
            let error = Message::Error(ErrorMessage {
                code,
                message,
                address: Some(set.address.clone()),
                correlation_id: None,
            });
            Some(MessageResult::Send(error))
        }
    }
}
