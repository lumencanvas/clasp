//! Control message handlers -- PING, QUERY, REPLAY, ANNOUNCE, SYNC.
//!
//! Lightweight handlers for protocol housekeeping: heartbeat, signal discovery,
//! journal replay, signal announcement, and clock synchronization.

use clasp_core::{codec, AckMessage, ErrorMessage, Message, SecurityMode};
#[cfg(feature = "journal")]
use clasp_core::{PublishMessage, SetMessage};
use tracing::{debug, warn};

use super::{HandlerContext, MessageResult};

pub(crate) async fn handle_ping(_ctx: &HandlerContext<'_>) -> Option<MessageResult> {
    let pong = Message::Pong;
    let bytes = codec::encode(&pong).ok()?;
    Some(MessageResult::Send(bytes))
}

/// Answer with the announced signals matching the pattern. With tokens, only
/// those at addresses a read or admin scope covers.
pub(crate) async fn handle_query(
    query: &clasp_core::QueryMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    let mut signals = ctx.state.query_signals(&query.pattern);
    if ctx.security_mode == SecurityMode::Authenticated {
        let session = ctx.session.as_ref()?;
        signals.retain(|signal| session.has_strict_read_scope(&signal.address));
    }
    let result = Message::Result(clasp_core::ResultMessage { signals });
    let bytes = codec::encode(&result).ok()?;
    Some(MessageResult::Send(bytes))
}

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
        let bytes = codec::encode(&error).ok()?;
        return Some(MessageResult::Send(bytes));
    }

    if let Some(journal) = ctx.state.journal() {
        match journal
            .query(
                &replay.pattern,
                replay.from,
                replay.to,
                replay.limit,
                &replay.types,
            )
            .await
        {
            Ok(entries) => {
                // Whatever the backend returned, send only what the pattern
                // matches and the session may read: a journal that matched
                // too much (SQLite LIKE did) must not widen a REPLAY.
                let authenticated = ctx.security_mode == SecurityMode::Authenticated;
                let entries = entries.into_iter().filter(|entry| {
                    clasp_core::address::glob_match(&replay.pattern, &entry.address)
                        && (!authenticated || session.has_strict_read_scope(&entry.address))
                });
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
                    if let Ok(bytes) = codec::encode(&msg) {
                        let _ = ctx.sender.send(bytes).await;
                    }
                }
            }
            Err(e) => {
                let error = Message::Error(ErrorMessage {
                    code: 500,
                    message: format!("Journal query failed: {}", e),
                    address: Some(replay.pattern.clone()),
                    correlation_id: None,
                });
                let bytes = codec::encode(&error).ok()?;
                return Some(MessageResult::Send(bytes));
            }
        }
    } else {
        let error = Message::Error(ErrorMessage {
            code: 501,
            message: "Journal not configured on this router".to_string(),
            address: Some(replay.pattern.clone()),
            correlation_id: None,
        });
        let bytes = codec::encode(&error).ok()?;
        return Some(MessageResult::Send(bytes));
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
    let bytes = codec::encode(&ack).ok()?;
    Some(MessageResult::Send(bytes))
}

fn error(code: u16, message: &str, address: &str) -> Option<MessageResult> {
    let error = Message::Error(ErrorMessage {
        code,
        message: message.to_string(),
        address: Some(address.to_string()),
        correlation_id: None,
    });
    let bytes = codec::encode(&error).ok()?;
    Some(MessageResult::Send(bytes))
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
    let bytes = codec::encode(&response).ok()?;
    Some(MessageResult::Send(bytes))
}
