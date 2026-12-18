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

    match store(set, session, ctx).await {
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
        Err(error) => Some(MessageResult::Send(error)),
    }
}

/// Apply `set` for `session` and deliver it (see
/// [`crate::write_path::write_param`]); the writer gets its own update
/// through its subscription, if any. The revision and the encoded SET for
/// the bus, or the ERROR for the client.
// The ERROR is sent as is; boxing it would only move the allocation.
#[allow(clippy::result_large_err)]
pub(super) async fn store(
    set: &clasp_core::SetMessage,
    session: &crate::session::Session,
    ctx: &HandlerContext<'_>,
) -> Result<(u64, Option<bytes::Bytes>), Message> {
    crate::write_path::write_param(
        set,
        &session.id,
        None,
        Some(ctx.bus_interest),
        ctx.deliverer,
    )
    .await
    .map_err(|e| refused(&set.address, e))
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
    // A write still in flight when its session was torn down (the idle
    // sweep, a token recheck or an eviction can end a session at any time)
    // lands after the teardown released the session's locks. Teardown takes
    // the session out of the map before it releases, and the lock was noted
    // above, so either the teardown released it or this sees the session
    // gone and does.
    if set.lock && !ctx.sessions.contains_key(&session.id) {
        session
            .locks
            .release(&session.id, ctx.state, ctx.bus_interest);
    }
    crate::write_path::after_param_write(
        set,
        frame,
        &session.id,
        Some(ctx.bus_interest),
        ctx.deliverer,
    )
    .await;
}

/// The ERROR for a SET to `address` that was not stored.
pub(super) fn refused(address: &str, refusal: crate::write_path::WriteRefused) -> Message {
    use crate::write_path::WriteRefused;
    use clasp_core::error::ErrorCode;
    use clasp_core::state::UpdateError;
    let (code, message) = match refusal {
        // The holder is a session id: do not tell other clients.
        WriteRefused::Update(UpdateError::LockHeld { .. }) => (
            ErrorCode::LockHeld as u16,
            "Parameter is locked by another session".to_string(),
        ),
        WriteRefused::Update(other) => (400, other.to_string()),
        WriteRefused::Unavailable(reason) => (
            ErrorCode::ServiceUnavailable as u16,
            format!("Strict parameter not written: {reason}"),
        ),
    };
    #[cfg(feature = "metrics")]
    metrics::counter!("clasp_errors_total", "code" => code.to_string()).increment(1);
    Message::Error(ErrorMessage {
        code,
        message,
        address: Some(address.to_string()),
        correlation_id: None,
    })
}
