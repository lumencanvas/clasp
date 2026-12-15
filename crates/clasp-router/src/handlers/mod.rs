//! Message handler dispatch and shared context.
//!
//! Each CLASP message type has a dedicated handler module. The `handle_message()`
//! function dispatches to the appropriate handler based on message type.

pub mod bundle;
pub mod control;
#[cfg(feature = "federation")]
pub mod federation;
pub mod get;
pub mod hello;
pub mod publish;
pub mod set;
pub mod subscribe;

use clasp_core::{Frame, Message, SecurityMode, TokenValidator};
#[cfg(feature = "rules")]
use clasp_rules::RulesEngine;
use dashmap::DashMap;
use std::sync::Arc;
use tracing::Instrument;

use crate::{
    delivery::{Deliverer, Outbox},
    event_log::EventLog,
    gesture::GestureRegistry,
    p2p::P2PCapabilities,
    router::{RouterConfig, SignalTransform, WriteValidator},
    session::{Session, SessionId},
    state::RouterState,
    subscription::SubscriptionManager,
};

/// Result of handling a message.
///
/// Built once per handled message and moved straight to the connection
/// loop, so the size of an inline `Message` costs a copy, where boxing it
/// would cost an allocation per reply.
#[allow(clippy::large_enum_variant)]
pub(crate) enum MessageResult {
    NewSession(Arc<Session>),
    /// A reply to the client, admitted for it on the way out.
    Send(Message),
    Disconnect,
    None,
}

/// Shared context passed to all message handlers.
pub(crate) struct HandlerContext<'a> {
    pub session: &'a Option<Arc<Session>>,
    /// The connection's outbox, for replies before a session exists.
    pub outbox: &'a Outbox,
    /// Every frame for a session goes through it.
    pub deliverer: &'a Deliverer,
    pub sessions: &'a Arc<DashMap<SessionId, Arc<Session>>>,
    pub subscriptions: &'a Arc<SubscriptionManager>,
    pub state: &'a Arc<RouterState>,
    pub config: &'a RouterConfig,
    pub security_mode: SecurityMode,
    pub token_validator: &'a Option<Arc<dyn TokenValidator>>,
    pub p2p_capabilities: &'a Arc<P2PCapabilities>,
    pub gesture_registry: &'a Option<Arc<GestureRegistry>>,
    pub write_validator: &'a Option<Arc<dyn WriteValidator>>,
    pub transforms: &'a Option<Arc<dyn SignalTransform>>,
    pub bus_interest: &'a Arc<crate::bus_interest::BusInterest>,
    pub presence: &'a Arc<crate::presence::SessionPresence>,
    pub event_log: &'a Option<Arc<EventLog>>,
    #[cfg(feature = "rules")]
    pub rules_engine: &'a Option<Arc<parking_lot::Mutex<RulesEngine>>>,
}

/// Return a short uppercase label for a [`Message`] variant.
fn message_type_str(msg: &Message) -> &'static str {
    match msg {
        Message::Hello(_) => "HELLO",
        Message::Welcome(_) => "WELCOME",
        Message::Announce(_) => "ANNOUNCE",
        Message::Subscribe(_) => "SUBSCRIBE",
        Message::Unsubscribe(_) => "UNSUBSCRIBE",
        Message::Publish(_) => "PUBLISH",
        Message::Set(_) => "SET",
        Message::Get(_) => "GET",
        Message::Snapshot(_) => "SNAPSHOT",
        Message::Replay(_) => "REPLAY",
        Message::Logged(_) => "LOGGED",
        Message::FederationSync(_) => "FEDERATION_SYNC",
        Message::Bundle(_) => "BUNDLE",
        Message::Sync(_) => "SYNC",
        Message::Ping => "PING",
        Message::Pong => "PONG",
        Message::Ack(_) => "ACK",
        Message::Error(_) => "ERROR",
        Message::Query(_) => "QUERY",
        Message::Result(_) => "RESULT",
    }
}

/// Return a short lowercase label for metrics recording.
#[cfg(feature = "metrics")]
fn metrics_type_str(msg: &Message) -> &'static str {
    match msg {
        Message::Hello(_) => "hello",
        Message::Welcome(_) => "welcome",
        Message::Announce(_) => "announce",
        Message::Subscribe(_) => "subscribe",
        Message::Unsubscribe(_) => "unsubscribe",
        Message::Publish(_) => "publish",
        Message::Set(_) => "set",
        Message::Get(_) => "get",
        Message::Snapshot(_) => "snapshot",
        Message::Replay(_) => "replay",
        Message::Logged(_) => "logged",
        Message::FederationSync(_) => "federation_sync",
        Message::Bundle(_) => "bundle",
        Message::Sync(_) => "sync",
        Message::Ping => "ping",
        Message::Pong => "pong",
        Message::Ack(_) => "ack",
        Message::Error(_) => "error",
        Message::Query(_) => "query",
        Message::Result(_) => "result",
    }
}

/// Dispatch an incoming message to the appropriate handler.
pub(crate) async fn handle_message(
    msg: &Message,
    frame: &Frame,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    crate::telemetry::received(frame.size());
    let msg_type = message_type_str(msg);
    let span = tracing::debug_span!("handle_message", msg_type);

    #[cfg(feature = "metrics")]
    let start = std::time::Instant::now();
    #[cfg(feature = "metrics")]
    let metrics_label = metrics_type_str(msg);
    #[cfg(feature = "metrics")]
    metrics::counter!("clasp_messages_total", "type" => metrics_label).increment(1);

    let result = async {
        match msg {
            Message::Hello(hello) => hello::handle(hello, ctx).await,
            Message::Subscribe(sub) => subscribe::handle_subscribe(sub, ctx).await,
            Message::Unsubscribe(unsub) => subscribe::handle_unsubscribe(unsub, ctx).await,
            Message::Set(set) => set::handle(set, ctx).await,
            Message::Get(get) => get::handle(get, ctx).await,
            Message::Publish(pub_msg) => publish::handle(pub_msg, msg, ctx).await,
            Message::Bundle(bundle) => bundle::handle(bundle, ctx).await,
            Message::Ping => control::handle_ping(ctx).await,
            Message::Query(query) => control::handle_query(query, ctx).await,
            #[cfg(feature = "journal")]
            Message::Replay(replay) => control::handle_replay(replay, ctx).await,
            Message::Announce(announce) => control::handle_announce(announce, ctx).await,
            Message::Sync(sync_msg) => control::handle_sync(sync_msg, ctx).await,
            #[cfg(feature = "federation")]
            Message::FederationSync(fed_msg) => federation::handle(fed_msg, ctx).await,
            _ => Some(MessageResult::None),
        }
    }
    .instrument(span)
    .await;

    #[cfg(feature = "metrics")]
    {
        let elapsed = start.elapsed().as_secs_f64();
        metrics::histogram!("clasp_message_latency_seconds", "type" => metrics_label)
            .record(elapsed);
    }

    result
}

/// Deliver a PUBLISH from `session` on this pod, through the event log
/// where it covers the address. True if the caller should also forward it
/// to other pods; false when the shared log carries it, or refused it, in
/// which case the author has been told.
pub(crate) async fn publish_event(
    pub_msg: &clasp_core::PublishMessage,
    message: &Message,
    frame: &bytes::Bytes,
    session: &Session,
    ctx: &HandlerContext<'_>,
) -> bool {
    use crate::delivery::Published;
    match ctx
        .deliverer
        .publish(ctx.event_log.as_ref(), pub_msg, message, frame, &session.id)
        .await
    {
        Published::Local => true,
        Published::Shared => false,
        Published::LogUnavailable => {
            let error = Message::Error(clasp_core::ErrorMessage {
                code: 503,
                message: "The event log is unavailable; the event was not delivered".to_string(),
                address: Some(pub_msg.address.clone()),
                correlation_id: None,
            });
            let _ = ctx.deliverer.reply(session, &error).await;
            false
        }
    }
}
