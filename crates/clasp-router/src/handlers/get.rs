//! GET message handler -- returns current state values.
//!
//! Looks up a single address in the router state and returns a SNAPSHOT
//! containing the current value, revision, and writer. Respects scope checks
//! and snapshot filtering.
//!
//! An address with no value (or one the snapshot filter hides) gets no reply,
//! as in 4.5, unless the client's HELLO listed the `notfound` feature: then
//! it gets ERROR 201 with the address, so its GET can fail at once instead
//! of waiting out a timeout. A client that never asked keeps the old
//! behavior, so no existing client sees an ERROR it does not expect.

use clasp_core::error::ErrorCode;
use clasp_core::{codec, Action, ErrorMessage, Message, SecurityMode};
use tracing::warn;

use super::{HandlerContext, MessageResult};

pub(crate) async fn handle(
    get: &clasp_core::GetMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;

    if ctx.security_mode == SecurityMode::Authenticated
        && !session.has_scope(Action::Read, &get.address)
    {
        warn!(
            "Session {} denied GET to {} - insufficient scope",
            session.id, get.address
        );
        let error = Message::Error(ErrorMessage {
            code: 301,
            message: "Insufficient scope for read operation".to_string(),
            address: Some(get.address.clone()),
            correlation_id: None,
        });
        let bytes = codec::encode(&error).ok()?;
        return Some(MessageResult::Send(bytes));
    }

    if let Some(param_state) = ctx.state.get_state(&get.address) {
        let mut params = vec![clasp_core::ParamValue {
            address: get.address.clone(),
            value: param_state.value,
            revision: param_state.revision,
            writer: Some(param_state.writer),
            timestamp: Some(param_state.timestamp),
        }];

        if let Some(ref filter) = ctx.snapshot_filter {
            params = filter.filter_snapshot(params, session, ctx.state);
        }

        if !params.is_empty() {
            let snapshot = Message::Snapshot(clasp_core::SnapshotMessage { params });
            let bytes = codec::encode(&snapshot).ok()?;
            return Some(MessageResult::Send(bytes));
        }
    }

    if session.features.iter().any(|f| f == NOT_FOUND_FEATURE) {
        let error = Message::Error(ErrorMessage {
            code: ErrorCode::AddressNotFound as u16,
            message: "No value at this address".to_string(),
            address: Some(get.address.clone()),
            correlation_id: None,
        });
        let bytes = codec::encode(&error).ok()?;
        return Some(MessageResult::Send(bytes));
    }

    Some(MessageResult::None)
}

/// The HELLO feature by which a client asks for ERROR 201 on a GET miss.
pub(crate) const NOT_FOUND_FEATURE: &str = "notfound";
