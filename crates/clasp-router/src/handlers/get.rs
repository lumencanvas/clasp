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
//!
//! A GET that carries a correlation id gets it back on its reply (the
//! SNAPSHOT, or ERROR 201 or 301), so the client can tell that reply from
//! the SNAPSHOTs sent after WELCOME and after a SUBSCRIBE. WELCOME lists
//! `getid` to say so; a GET without an id is answered as before.

use clasp_core::error::ErrorCode;
use clasp_core::{ErrorMessage, Message, SecurityMode};
use tracing::warn;

use super::{HandlerContext, MessageResult};

pub(crate) async fn handle(
    get: &clasp_core::GetMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;

    // A read or admin scope, as for SUBSCRIBE: a write scope does not let
    // a client read what it may only write.
    if ctx.security_mode == SecurityMode::Authenticated
        && !session.has_strict_read_scope(&get.address)
    {
        warn!(
            "Session {} denied GET to {} - insufficient scope",
            session.id, get.address
        );
        let error = Message::Error(ErrorMessage {
            code: 301,
            message: "Insufficient scope for read operation".to_string(),
            address: Some(get.address.clone()),
            correlation_id: get.correlation_id,
        });
        return Some(MessageResult::Send(error));
    }

    // With the cluster's param buckets, take their value first: this pod
    // may hold an older one, or none, for an address it has no interest in.
    #[cfg(feature = "nats")]
    if let Some(store) = ctx.bus_interest.param_store() {
        store.read_through(&get.address).await;
    }

    if let Some(param_state) = ctx.state.get_state(&get.address) {
        let params = vec![clasp_core::ParamValue {
            address: get.address.clone(),
            value: param_state.value,
            revision: param_state.revision,
            writer: Some(param_state.writer),
            timestamp: Some(param_state.timestamp),
        }];

        // What the policy shows this session; a hidden value reads as a
        // miss.
        let params = ctx.deliverer.admit_params(session, params);

        if !params.is_empty() {
            let snapshot = Message::Snapshot(clasp_core::SnapshotMessage {
                params,
                correlation_id: get.correlation_id,
            });
            return Some(MessageResult::Send(snapshot));
        }
    }

    if session.features.iter().any(|f| f == NOT_FOUND_FEATURE) {
        let error = Message::Error(ErrorMessage {
            code: ErrorCode::AddressNotFound as u16,
            message: "No value at this address".to_string(),
            address: Some(get.address.clone()),
            correlation_id: get.correlation_id,
        });
        return Some(MessageResult::Send(error));
    }

    Some(MessageResult::None)
}

/// The HELLO feature by which a client asks for ERROR 201 on a GET miss.
pub(crate) const NOT_FOUND_FEATURE: &str = "notfound";

/// The WELCOME feature that says a GET's reply carries the GET's
/// correlation id.
pub(crate) const GET_ID_FEATURE: &str = "getid";
