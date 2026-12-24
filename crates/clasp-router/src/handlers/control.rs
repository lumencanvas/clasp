//! Control message handlers -- PING, QUERY, REPLAY, ANNOUNCE, SYNC.
//!
//! Lightweight handlers for protocol housekeeping: heartbeat, signal discovery,
//! journal replay, signal announcement, and clock synchronization.

use clasp_core::{AckMessage, ErrorMessage, Message, SecurityMode};
#[cfg(feature = "journal")]
use clasp_core::{PublishMessage, SetMessage};
use tracing::{debug, warn};

use super::{HandlerContext, MessageResult};

pub(crate) async fn handle_ping(_ctx: &HandlerContext<'_>) -> Option<MessageResult> {
    let pong = Message::Pong;
    Some(MessageResult::Send(pong))
}

/// Answer with the announced signals matching the pattern that the session
/// may see: with tokens, only those at addresses a read or admin scope
/// covers, and none the visibility policy hides.
pub(crate) async fn handle_query(
    query: &clasp_core::QueryMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    // The delivery path keeps only the signals the session may read and
    // the policy does not hide.
    let signals = ctx.state.query_signals(&query.pattern);
    let result = Message::Result(clasp_core::ResultMessage { signals });
    Some(MessageResult::Send(result))
}

/// Most journal entries one REPLAY sends. A REPLAY with no limit, or a
/// larger one, gets this many; a client pages on with `from`.
#[cfg(feature = "journal")]
pub const MAX_REPLAY_ENTRIES: u32 = 1000;

#[cfg(feature = "journal")]
pub(crate) async fn handle_replay(
    replay: &clasp_core::ReplayMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let session = ctx.session.as_ref()?;

    if ctx.security_mode == SecurityMode::Authenticated
        && !session.may_read_pattern(&replay.pattern)
    {
        warn!(
            "Session {} denied REPLAY to {} - insufficient scope",
            session.id, replay.pattern
        );
        let error = Message::Error(ErrorMessage {
            code: 301,
            message: "Insufficient scope for replay".to_string(),
            address: Some(replay.pattern.clone()),
            correlation_id: None,
        });
        return Some(MessageResult::Send(error));
    }

    if let Some(journal) = ctx.state.journal() {
        let limit = replay
            .limit
            .map_or(MAX_REPLAY_ENTRIES, |limit| limit.min(MAX_REPLAY_ENTRIES));
        match journal
            .query(
                &replay.pattern,
                replay.from,
                replay.to,
                Some(limit),
                &replay.types,
            )
            .await
        {
            Ok(entries) => {
                // Whatever the backend returned, send only what the pattern
                // matches: a journal that matched too much (SQLite LIKE did)
                // must not widen a REPLAY. The delivery path then keeps only
                // what the session may read and the policy shows.
                let entries = entries
                    .into_iter()
                    .filter(|entry| {
                        clasp_core::address::glob_match(&replay.pattern, &entry.address)
                    })
                    .take(limit as usize);
                for entry in entries {
                    let msg = if entry.msg_type == 0x21 {
                        Message::Set(SetMessage {
                            address: entry.address,
                            value: entry.value,
                            revision: entry.revision,
                            lock: false,
                            unlock: false,
                            ttl: None,
                        })
                    } else {
                        Message::Publish(PublishMessage {
                            address: entry.address,
                            signal: Some(entry.signal_type),
                            value: Some(entry.value),
                            payload: None,
                            samples: None,
                            rate: None,
                            id: None,
                            phase: None,
                            timestamp: None,
                            timeline: None,
                        })
                    };
                    let _ = ctx.deliverer.reply(session, &msg).await;
                }
            }
            Err(e) => {
                let error = Message::Error(ErrorMessage {
                    code: 500,
                    message: format!("Journal query failed: {}", e),
                    address: Some(replay.pattern.clone()),
                    correlation_id: None,
                });
                return Some(MessageResult::Send(error));
            }
        }
    } else {
        let error = Message::Error(ErrorMessage {
            code: 501,
            message: "Journal not configured on this router".to_string(),
            address: Some(replay.pattern.clone()),
            correlation_id: None,
        });
        return Some(MessageResult::Send(error));
    }

    Some(MessageResult::None)
}

/// Keep the announced signal definitions for QUERY, all or none. With
/// tokens, each signal needs a scope that may write it, as a SET or PUBLISH
/// of that signal would.
pub(crate) async fn handle_announce(
    announce: &clasp_core::AnnounceMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    if ctx.security_mode == SecurityMode::Authenticated {
        let session = ctx.session.as_ref()?;
        if let Some(signal) = announce
            .signals
            .iter()
            .find(|signal| !session.has_write_scope(&signal.address, signal.signal_type))
        {
            warn!(
                "Session {} denied ANNOUNCE of {} - insufficient scope",
                session.id, signal.address
            );
            return error(301, "Insufficient scope for announce", &signal.address);
        }
    }
    if !ctx.state.register_signals(announce.signals.clone()) {
        warn!(
            "Signal registry full, ANNOUNCE of {} refused",
            announce.namespace
        );
        return error(429, "Signal registry full", &announce.namespace);
    }
    debug!(
        "Registered {} signals in namespace {}",
        announce.signals.len(),
        announce.namespace
    );
    let ack = Message::Ack(AckMessage {
        address: Some(announce.namespace.clone()),
        revision: None,
        locked: None,
        holder: None,
        correlation_id: None,
    });
    Some(MessageResult::Send(ack))
}

fn error(code: u16, message: &str, address: &str) -> Option<MessageResult> {
    let error = Message::Error(ErrorMessage {
        code,
        message: message.to_string(),
        address: Some(address.to_string()),
        correlation_id: None,
    });
    Some(MessageResult::Send(error))
}

pub(crate) async fn handle_sync(
    sync_msg: &clasp_core::SyncMessage,
    _ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let now = clasp_core::time::now();
    let response = Message::Sync(clasp_core::SyncMessage {
        t1: sync_msg.t1,
        t2: Some(now),
        t3: Some(now),
    });
    Some(MessageResult::Send(response))
}
