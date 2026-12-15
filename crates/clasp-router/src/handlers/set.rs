//! SET message handler -- applies state changes and broadcasts to subscribers.

use clasp_core::{AckMessage, ErrorMessage, Message, SecurityMode, SignalType};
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
    let transformed = crate::write_path::transformed(ctx.transforms.as_ref(), set);
    let set: &clasp_core::SetMessage = &transformed;

    // The writer gets its own update through its subscription, if any.
    match ctx.deliverer.write_param(set, &session.id, None) {
        Ok((revision, frame)) => {
            applied(set, frame, session, ctx).await;
            if !session.wants_acks() {
                return None;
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
        Err(e) => Some(MessageResult::Send(refused(&set.address, e))),
    }
}

/// What follows an applied SET, on its own or in a BUNDLE: other pods hear
/// of it, and rules run.
pub(super) async fn applied(
    set: &clasp_core::SetMessage,
    frame: Option<bytes::Bytes>,
    session: &crate::session::Session,
    ctx: &HandlerContext<'_>,
) {
    // Cross-pod propagation: forward the Param change (with its assigned
    // revision) to other pods with interest. Skipped on the in-process
    // default bus (is_active is false), so a single node is unaffected. The
    // receiving pod applies it revision-aware and re-matches against its own
    // local trie.
    if let Some(bytes) = frame.filter(|_| ctx.bus_interest.is_active()) {
        ctx.bus_interest.publish(&set.address, bytes).await;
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
    #[cfg(not(feature = "rules"))]
    let _ = session;
}

/// The ERROR for a SET to `address` the store refused.
pub(super) fn refused(address: &str, e: clasp_core::state::UpdateError) -> Message {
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
    Message::Error(ErrorMessage {
        code,
        message,
        address: Some(address.to_string()),
        correlation_id: None,
    })
}
