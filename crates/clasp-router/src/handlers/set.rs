//! SET message handler -- applies state changes and broadcasts to subscribers.

use clasp_core::{AckMessage, ErrorMessage, Message, SignalType};

use super::write_check::{check, Kind};
use super::{HandlerContext, MessageResult};

pub(crate) async fn handle(
    set: &clasp_core::SetMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;

    if let Err(refusal) = check(ctx, session, &set.address, SignalType::Param, &set.value) {
        let error = refusal.error(Kind::Set, &set.address, session);
        return Some(MessageResult::Send(error));
    }

    // Apply signal transforms if configured (LensVM WASM transforms)
    let transformed = crate::write_path::transformed(ctx.transforms.as_ref(), set);
    let set: &clasp_core::SetMessage = &transformed;
    crate::write_path::read_for_condition(set, ctx.state, ctx.bus_interest).await;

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
/// of it, and rules run (see [`after_param_write`]).
///
/// [`after_param_write`]: crate::write_path::after_param_write
pub(super) async fn applied(
    set: &clasp_core::SetMessage,
    frame: Option<bytes::Bytes>,
    session: &crate::session::Session,
    ctx: &HandlerContext<'_>,
) {
    session.locks.note(set);
    crate::write_path::after_param_write(
        set,
        frame,
        &session.id,
        Some(ctx.bus_interest),
        ctx.deliverer,
    )
    .await;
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
