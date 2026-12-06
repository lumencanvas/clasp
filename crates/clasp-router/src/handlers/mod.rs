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

use bytes::Bytes;
use clasp_core::{
    codec, ErrorMessage, Frame, Message, SecurityMode, SnapshotMessage, TokenValidator,
};
#[cfg(feature = "rules")]
use clasp_rules::RulesEngine;
use dashmap::DashMap;
use std::sync::Arc;
use tracing::{debug, info, warn, Instrument};

use crate::{
    event_log::{EventLog, LoggedEvent, MAX_PENDING_DURING_CATCH_UP},
    gesture::GestureRegistry,
    p2p::P2PCapabilities,
    router::{RouterConfig, SignalTransform, SnapshotFilter, WriteValidator},
    session::{DropOutcome, Session, SessionId},
    state::RouterState,
    subscription::SubscriptionManager,
};

/// Result of handling a message
pub(crate) enum MessageResult {
    NewSession(Arc<Session>),
    Send(Bytes),
    #[allow(dead_code)]
    Broadcast(Bytes, SessionId),
    Disconnect,
    None,
}

/// Maximum params per snapshot chunk to stay under frame size limit.
const MAX_SNAPSHOT_CHUNK_SIZE: usize = 800;

/// Shared context passed to all message handlers.
pub(crate) struct HandlerContext<'a> {
    pub session: &'a Option<Arc<Session>>,
    pub sender: &'a Arc<dyn clasp_transport::TransportSender>,
    pub sessions: &'a Arc<DashMap<SessionId, Arc<Session>>>,
    pub subscriptions: &'a Arc<SubscriptionManager>,
    pub state: &'a Arc<RouterState>,
    pub config: &'a RouterConfig,
    pub security_mode: SecurityMode,
    pub token_validator: &'a Option<Arc<dyn TokenValidator>>,
    pub p2p_capabilities: &'a Arc<P2PCapabilities>,
    pub gesture_registry: &'a Option<Arc<GestureRegistry>>,
    pub write_validator: &'a Option<Arc<dyn WriteValidator>>,
    pub snapshot_filter: &'a Option<Arc<dyn SnapshotFilter>>,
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
    _frame: &Frame,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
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

/// Send a snapshot, chunking if too large for a single frame.
pub(crate) async fn send_chunked_snapshot(
    sender: &Arc<dyn clasp_transport::TransportSender>,
    snapshot: SnapshotMessage,
) {
    let param_count = snapshot.params.len();

    if param_count <= MAX_SNAPSHOT_CHUNK_SIZE {
        let msg = Message::Snapshot(snapshot);
        if let Ok(bytes) = codec::encode(&msg) {
            let _ = sender.send(bytes).await;
        } else {
            warn!("Failed to encode snapshot ({} params)", param_count);
        }
        return;
    }

    let chunks = snapshot.params.chunks(MAX_SNAPSHOT_CHUNK_SIZE);
    let chunk_count = param_count.div_ceil(MAX_SNAPSHOT_CHUNK_SIZE);

    debug!(
        "Chunking snapshot of {} params into {} chunks",
        param_count, chunk_count
    );

    for (i, chunk) in chunks.enumerate() {
        let chunk_snapshot = SnapshotMessage {
            params: chunk.to_vec(),
        };
        let msg = Message::Snapshot(chunk_snapshot);
        match codec::encode(&msg) {
            Ok(bytes) => {
                if let Err(e) = sender.send(bytes).await {
                    warn!(
                        "Failed to send snapshot chunk {}/{}: {}",
                        i + 1,
                        chunk_count,
                        e
                    );
                    break;
                }
            }
            Err(e) => {
                warn!(
                    "Failed to encode snapshot chunk {}/{}: {}",
                    i + 1,
                    chunk_count,
                    e
                );
            }
        }
    }
}

/// Subscriber count threshold above which broadcasts use concurrent fan-out
/// via `tokio::spawn` to reduce DashMap lock contention on the sending path.
const CONCURRENT_BROADCAST_THRESHOLD: usize = 10;

/// Map a signal type to the outbound queue drop policy that suits it.
///
/// Params coalesce to their latest value per address, the real-time signal types
/// keep their tail by dropping the oldest queued message, and events are rejected
/// when full so a persistently slow consumer is surfaced (and disconnected) by
/// the drop accounting rather than silently losing events.
fn policy_for(signal: clasp_core::SignalType) -> clasp_transport::DropPolicy {
    use clasp_core::SignalType;
    use clasp_transport::DropPolicy;
    match signal {
        SignalType::Param => DropPolicy::Coalesce,
        SignalType::Stream | SignalType::Gesture | SignalType::Timeline => DropPolicy::DropOldest,
        SignalType::Event => DropPolicy::DropNewest,
    }
}

/// Try to send a message to a session, applying the signal type's drop policy and
/// tracking anything that is not delivered.
///
/// `signal` selects the drop policy (see [`policy_for`]) and attributes drops per
/// type. `key` is the coalesce key (the parameter address) used only for the
/// `Coalesce` policy; pass `None` for non-parameter signals.
///
/// A coalesced message is not counted as a drop: superseding an older queued
/// parameter value with a newer one is the intended behavior, not a loss. An
/// evicted (drop-oldest), rejected (drop-newest), or undeliverable message is
/// counted, and for events that drives the slow-consumer disconnect.
pub(crate) fn try_send_with_drop_tracking_sync(
    session: &Arc<Session>,
    data: Bytes,
    session_id: &SessionId,
    signal: clasp_core::SignalType,
    key: Option<std::sync::Arc<str>>,
) {
    use clasp_transport::PushOutcome;

    let delivered = matches!(
        session.try_send_classified(data, policy_for(signal), key),
        Ok(PushOutcome::Queued) | Ok(PushOutcome::Coalesced)
    );

    if !delivered {
        warn!(
            "Dropping {:?} message to {} (outbound queue full)",
            signal, session_id
        );

        #[cfg(feature = "metrics")]
        metrics::counter!(
            "clasp_signal_drops_total",
            "type" => crate::session::signal_label(signal)
        )
        .increment(1);

        match session.record_drop_of(signal) {
            DropOutcome::Notify => {
                let session = Arc::clone(session);
                let session_id = session_id.clone();
                let drops = session.drops_in_window();
                tokio::spawn(async move {
                    let error = Message::Error(ErrorMessage {
                        code: 503,
                        message: format!(
                            "Buffer overflow: messages being dropped ({} drops in last 10 seconds)",
                            drops
                        ),
                        address: None,
                        correlation_id: None,
                    });
                    if let Ok(error_bytes) = codec::encode(&error) {
                        if let Err(e) = session.send(error_bytes).await {
                            warn!("Failed to send drop notification to {}: {}", session_id, e);
                        } else {
                            info!(
                                "Sent buffer overflow notification to session {} ({} drops)",
                                session_id, drops
                            );
                        }
                    }
                });
            }
            DropOutcome::Disconnect => {
                // Persistently slow Event consumer: tell it why, then close the
                // connection so it can reconnect and resync instead of leaking
                // events indefinitely.
                let session = Arc::clone(session);
                let session_id = session_id.clone();
                let dropped = session.drops_by_type(clasp_core::SignalType::Event);
                warn!(
                    "Disconnecting session {}: persistently slow Event consumer ({} events dropped)",
                    session_id, dropped
                );
                #[cfg(feature = "metrics")]
                metrics::counter!("clasp_slow_consumer_disconnects_total").increment(1);
                tokio::spawn(async move {
                    let error = Message::Error(ErrorMessage {
                        code: 503,
                        message: "Disconnected: too many events dropped. Reconnect to resync."
                            .to_string(),
                        address: None,
                        correlation_id: None,
                    });
                    if let Ok(error_bytes) = codec::encode(&error) {
                        let _ = session.send(error_bytes).await;
                    }
                    let _ = session.close().await;
                });
            }
            DropOutcome::Silent => {}
        }
    }
}

/// Deliver a PUBLISH from `author` to this pod's subscribers.
///
/// An Event on an address the event log covers is appended to the log
/// first. Sessions with a resumable subscription for it get the LOGGED
/// frame; the others get `frame`, the plain PUBLISH. Everything else goes
/// out exactly as a broadcast always has.
///
/// With a shared (cluster) log the event is only appended here: every pod,
/// this one included, delivers it when its consumer reads it back (see
/// [`deliver_shared`]). Returns true in that case, and the caller must not
/// also forward the event over the signal bus.
pub(crate) async fn fanout_publish(
    pub_msg: &clasp_core::PublishMessage,
    frame: &Bytes,
    author: &SessionId,
    ctx: &HandlerContext<'_>,
) -> bool {
    let signal = pub_msg.signal;
    let log = ctx
        .event_log
        .as_ref()
        .filter(|log| log.logs(&pub_msg.address, signal))
        .filter(|_| crate::event_log::fits_in_log(pub_msg, frame));

    #[cfg(feature = "nats")]
    if let Some(shared) = log.and_then(|log| log.as_shared()) {
        if let Err(e) = shared.append(pub_msg, frame.clone(), author).await {
            warn!(
                "Could not append the event on {} to the event log: {}",
                pub_msg.address, e
            );
            let error = Message::Error(ErrorMessage {
                code: 503,
                message: "The event log is unavailable; the event was not delivered".to_string(),
                address: Some(pub_msg.address.clone()),
                correlation_id: None,
            });
            if let Ok(bytes) = codec::encode(&error) {
                let _ = ctx.sender.send(bytes).await;
            }
        }
        return true;
    }

    let subscribers = ctx.subscriptions.find_subscribers(&pub_msg.address, signal);

    #[cfg(feature = "metrics")]
    metrics::histogram!("clasp_broadcast_fanout").record(subscribers.len() as f64);

    if let Some(memory) = log.and_then(|log| log.memory()) {
        let appended = memory.append(pub_msg, author, |event| {
            for id in subscribers.iter().filter(|id| *id != author) {
                let session = ctx.sessions.get(id).map(|e| Arc::clone(e.value()));
                if let Some(session) = session {
                    deliver_logged(&session, event, frame);
                }
            }
        });
        match appended {
            Ok(()) => return false,
            Err(e) => warn!(
                "Could not log the event on {}, delivering it unlogged: {}",
                pub_msg.address, e
            ),
        }
    }

    broadcast_to_subscriber_list(
        frame,
        &subscribers,
        ctx.sessions,
        Some(author),
        signal.unwrap_or(clasp_core::SignalType::Event),
        None,
    );
    false
}

/// Deliver an event this pod's consumer read from the shared event log to
/// the pod's subscribers, except the session that published it.
#[cfg(feature = "nats")]
pub(crate) fn deliver_shared(
    shared: &crate::event_log::SharedLog,
    entry: &clasp_bus::LogEntry,
    subscriptions: &SubscriptionManager,
    sessions: &DashMap<SessionId, Arc<Session>>,
) {
    shared.deliver(entry, |event, publish| {
        let plain = entry.payload.clone();
        for id in subscriptions.find_subscribers(&publish.address, publish.signal) {
            if id == event.author {
                continue;
            }
            let session = sessions.get(&id).map(|e| Arc::clone(e.value()));
            if let Some(session) = session {
                deliver_logged(&session, event, &plain);
            }
        }
    });
}

/// Hand one logged event to a session that subscribes to its address.
///
/// A session without a resumable subscription for it gets the plain PUBLISH
/// through the usual drop-tracking path. A session that is catching up holds
/// the event until its replay is sent. Otherwise the LOGGED frame is queued;
/// if the queue is full the session is disconnected rather than missing a
/// logged event, and it resumes from its cursor when it reconnects.
pub(crate) fn deliver_logged(session: &Arc<Session>, event: &LoggedEvent, plain: &Bytes) {
    let mut state = session.resume_state();
    if !state.wants(event) {
        drop(state);
        try_send_with_drop_tracking_sync(session, plain.clone(), &session.id, event.signal, None);
        return;
    }
    if let Some(pending) = state.pending.as_mut() {
        if pending.len() >= MAX_PENDING_DURING_CATCH_UP {
            state.overflowed = true;
        } else {
            pending.push(event.clone());
        }
        return;
    }
    drop(state);
    if !queue_logged(session, event.frame.clone()) {
        disconnect_lagging(session);
    }
}

/// Queue a LOGGED frame without waiting. False if the queue is full.
pub(crate) fn queue_logged(session: &Session, frame: Bytes) -> bool {
    use clasp_transport::PushOutcome;
    matches!(
        session.try_send_classified(frame, policy_for(clasp_core::SignalType::Event), None),
        Ok(PushOutcome::Queued) | Ok(PushOutcome::Coalesced)
    )
}

/// Close a session whose resumable subscription cannot keep up, telling it
/// to reconnect and resume.
pub(crate) fn disconnect_lagging(session: &Arc<Session>) {
    disconnect_to_resume(session, "a resumable subscription fell behind");
}

/// Close a session so that its client reconnects and resumes from its
/// cursors, with `reason` in the ERROR it is sent first.
pub(crate) fn disconnect_to_resume(session: &Arc<Session>, reason: &'static str) {
    if !session.begin_disconnect() {
        return;
    }
    warn!("Disconnecting session {}: {}", session.id, reason);
    let session = Arc::clone(session);
    tokio::spawn(async move {
        let error = Message::Error(ErrorMessage {
            code: 503,
            message: format!("Disconnected: {reason}. Reconnect to resume."),
            address: None,
            correlation_id: None,
        });
        if let Ok(bytes) = codec::encode(&error) {
            let _ = session.send(bytes).await;
        }
        let _ = session.close().await;
    });
}

/// Broadcast to all sessions except one (non-blocking).
///
/// Collects session handles first to minimize DashMap lock duration.
/// When the session count exceeds [`CONCURRENT_BROADCAST_THRESHOLD`],
/// fan-out is performed via `tokio::spawn` to avoid blocking the caller
/// on a large sequential send loop.
pub(crate) fn broadcast_to_subscribers(
    data: &Bytes,
    sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
    exclude: &SessionId,
    signal: clasp_core::SignalType,
    key: Option<std::sync::Arc<str>>,
) {
    // Collect handles in one DashMap pass, then release all shard locks. The
    // session carries its own id, so there is no need to clone the key per
    // target; the id is read from the session only when a drop is reported.
    let targets: Vec<Arc<Session>> = sessions
        .iter()
        .filter(|entry| entry.key() != exclude)
        .map(|entry| Arc::clone(entry.value()))
        .collect();

    if targets.len() > CONCURRENT_BROADCAST_THRESHOLD {
        // Spawn a task to perform the fan-out off the caller's hot path.
        let data = data.clone();
        tokio::spawn(async move {
            for session in targets {
                try_send_with_drop_tracking_sync(
                    &session,
                    data.clone(),
                    &session.id,
                    signal,
                    key.clone(),
                );
            }
        });
    } else {
        for session in &targets {
            try_send_with_drop_tracking_sync(
                session,
                data.clone(),
                &session.id,
                signal,
                key.clone(),
            );
        }
    }
}

/// Send pre-encoded bytes to a list of subscriber sessions, optionally excluding
/// one session (typically the sender).
///
/// Resolves subscriber session IDs against the sessions DashMap in a single pass
/// to collect `Arc<Session>` handles, then sends to all without holding DashMap
/// references. When the subscriber count exceeds [`CONCURRENT_BROADCAST_THRESHOLD`],
/// the sends are offloaded to a spawned task for concurrent fan-out.
///
/// Pass `Some(&session_id)` to skip the sender (e.g. for PUBLISH), or `None` to
/// broadcast to every subscriber (e.g. for SET where the sender also receives the
/// update via its subscription).
pub(crate) fn broadcast_to_subscriber_list(
    data: &Bytes,
    subscriber_ids: &[SessionId],
    sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
    exclude: Option<&SessionId>,
    signal: clasp_core::SignalType,
    key: Option<std::sync::Arc<str>>,
) {
    // Collect Arc<Session> handles in one pass over the DashMap, then release
    // locks. The session carries its own id, so the subscriber id is not cloned
    // per target; the id is read from the session only when a drop is reported.
    let targets: Vec<Arc<Session>> = subscriber_ids
        .iter()
        .filter(|id| match exclude {
            Some(ex) => *id != ex,
            None => true,
        })
        .filter_map(|id| sessions.get(id).map(|entry| Arc::clone(entry.value())))
        .collect();

    if targets.len() > CONCURRENT_BROADCAST_THRESHOLD {
        let data = data.clone();
        tokio::spawn(async move {
            for session in targets {
                try_send_with_drop_tracking_sync(
                    &session,
                    data.clone(),
                    &session.id,
                    signal,
                    key.clone(),
                );
            }
        });
    } else {
        for session in &targets {
            try_send_with_drop_tracking_sync(
                session,
                data.clone(),
                &session.id,
                signal,
                key.clone(),
            );
        }
    }
}

/// Hand a frame that arrived in this pod's direct-delivery mailbox to the one
/// session it is addressed to.
///
/// The sending pod looked the target up in the presence store and published
/// a [`clasp_bus::DeliveryEnvelope`] to this pod's mailbox subject. The frame
/// inside is written to the session as is, through the same drop-tracking
/// send path a broadcast uses.
///
/// This is the end of the line for the frame. If the session is not here (the
/// sender's presence answer was out of date, or the session disconnected on
/// the way) the frame is dropped and counted. It is never forwarded again and
/// never reaches the address fan-out, so no subscription can observe it. A
/// payload that is not a valid envelope, or a frame on some other pod's
/// mailbox subject, is dropped the same way.
pub(crate) fn deliver_direct(
    signal: &clasp_bus::InboundSignal,
    sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
    presence: &crate::presence::SessionPresence,
) {
    if !presence.is_enabled() || signal.subject != presence.mailbox_subject() {
        debug!(
            subject = %signal.subject,
            origin = %signal.origin,
            "Dropping a direct frame that is not for this pod's mailbox"
        );
        return;
    }
    let envelope = match clasp_bus::DeliveryEnvelope::decode(&signal.payload) {
        Ok(envelope) => envelope,
        Err(e) => {
            debug!(
                origin = %signal.origin,
                "Dropping a malformed direct-delivery envelope: {}", e
            );
            return;
        }
    };
    if envelope.frame.is_empty() {
        debug!(
            origin = %signal.origin,
            "Dropping a direct-delivery envelope with an empty frame"
        );
        return;
    }
    // Clone the handle out so the map shard is not held across the send.
    let target = sessions
        .get(&envelope.target_session)
        .map(|entry| Arc::clone(entry.value()));
    let Some(target) = target else {
        presence.record_direct_miss(&envelope.target_session);
        return;
    };
    // The envelope does not carry a signal type. Every direct frame today is
    // a signalling Event, and Event has the right overflow policy for one:
    // reject the new frame and count it, never evict or coalesce.
    try_send_with_drop_tracking_sync(
        &target,
        envelope.frame,
        &envelope.target_session,
        clasp_core::SignalType::Event,
        None,
    );
}

/// Writer recorded for a Param applied from another pod. The bus SET broadcast
/// carries no origin session id, so a sentinel marks the value as cross-pod.
/// The `@` prefix keeps it from colliding with a real session id.
pub(crate) const REMOTE_WRITER: &str = "@remote";

/// Fan a signal received from the cross-pod bus out to local subscribers via
/// the normal path. Decodes the encoded message, matches it against local
/// subscriptions, and delivers to matching sessions.
///
/// The whole [`clasp_bus::InboundSignal`] is taken, not only its payload. Only
/// address-derived subjects reach this function: the inbound task sends
/// per-pod mailbox subjects to [`deliver_direct`] instead. The publishing pod's
/// id is the tiebreak for a SET: when two writes carry the same revision, the
/// one from the higher origin wins on every pod, so pods converge.
///
/// This does NOT publish back to the bus: the bus already dropped this pod's
/// own echoed signals (origin filtering), and inbound delivery must not echo or
/// it would loop. A PUBLISH (Event/Stream/Gesture/Timeline) is fanned out as
/// is. A SET is first applied to local Param state revision-aware (so this
/// pod's cache converges and reads are correct) and only delivered if it was
/// not stale. Inbound writes are never re-journaled here: the origin pod
/// journaled the authoritative write.
pub(crate) fn deliver_inbound(
    signal: &clasp_bus::InboundSignal,
    state: &Arc<RouterState>,
    subscriptions: &Arc<SubscriptionManager>,
    sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
) {
    let payload: &[u8] = &signal.payload;
    let Ok((msg, _frame)) = codec::decode(payload) else {
        return;
    };
    match &msg {
        Message::Publish(pub_msg) => {
            let subscribers = subscriptions.find_subscribers(&pub_msg.address, pub_msg.signal);
            if subscribers.is_empty() {
                return;
            }
            let data = Bytes::copy_from_slice(payload);
            broadcast_to_subscriber_list(
                &data,
                &subscribers,
                sessions,
                None,
                pub_msg.signal.unwrap_or(clasp_core::SignalType::Event),
                None,
            );
        }
        Message::Set(set_msg) => {
            deliver_remote_set(
                set_msg,
                payload,
                &signal.origin,
                state,
                subscriptions,
                sessions,
            );
        }
        _ => {}
    }
}

/// Apply a SET minted on pod `origin` to local Param state and, if it changed
/// anything, deliver `payload` (the encoded SET) to local subscribers.
///
/// Shared by live cross-pod writes and late-joiner state replies, so both
/// follow one ordering rule.
pub(crate) fn deliver_remote_set(
    set_msg: &clasp_core::SetMessage,
    payload: &[u8],
    origin: &str,
    state: &Arc<RouterState>,
    subscriptions: &Arc<SubscriptionManager>,
    sessions: &Arc<DashMap<SessionId, Arc<Session>>>,
) {
    // The broadcast SET always carries its assigned revision; without one
    // the write cannot be ordered, so drop it.
    let Some(revision) = set_msg.revision else {
        return;
    };
    // Adopt the remote value into local Param state. It applies only when
    // (revision, minting pod id) is greater than what this pod holds, so two
    // pods that wrote at the same revision settle on the same one. A stale or
    // duplicate write applies nothing and is not delivered, so a subscriber
    // never sees an older value than its cache already has.
    if !state.apply_remote(
        &set_msg.address,
        set_msg.value.clone(),
        revision,
        Some(origin),
        REMOTE_WRITER,
        set_msg.ttl,
    ) {
        return;
    }
    let subscribers =
        subscriptions.find_subscribers(&set_msg.address, Some(clasp_core::SignalType::Param));
    if subscribers.is_empty() {
        return;
    }
    let data = Bytes::copy_from_slice(payload);
    broadcast_to_subscriber_list(
        &data,
        &subscribers,
        sessions,
        None,
        clasp_core::SignalType::Param,
        Some(std::sync::Arc::from(set_msg.address.as_str())),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::SignalType;
    use clasp_transport::{DropPolicy, PushOutcome, TransportSender};

    /// A sender whose classified-send always reports a fixed outcome, so the
    /// drop-accounting branch can be tested deterministically.
    struct MockSender {
        outcome: PushOutcome,
    }

    #[async_trait::async_trait]
    impl TransportSender for MockSender {
        async fn send(&self, _data: Bytes) -> clasp_transport::Result<()> {
            Ok(())
        }
        fn try_send(&self, _data: Bytes) -> clasp_transport::Result<()> {
            Ok(())
        }
        fn try_send_classified(
            &self,
            _data: Bytes,
            _policy: DropPolicy,
            _key: Option<std::sync::Arc<str>>,
        ) -> clasp_transport::Result<PushOutcome> {
            Ok(self.outcome)
        }
        fn is_connected(&self) -> bool {
            true
        }
        async fn close(&self) -> clasp_transport::Result<()> {
            Ok(())
        }
    }

    fn session_with(outcome: PushOutcome) -> Arc<Session> {
        Arc::new(Session::new(
            Arc::new(MockSender { outcome }),
            "mock".to_string(),
            vec![],
        ))
    }

    /// A sender that records every send, so a fan-out test can assert which
    /// sessions were reached.
    struct RecordingSender {
        recorded: std::sync::Arc<std::sync::Mutex<Vec<Bytes>>>,
    }

    #[async_trait::async_trait]
    impl TransportSender for RecordingSender {
        async fn send(&self, data: Bytes) -> clasp_transport::Result<()> {
            self.recorded.lock().unwrap().push(data);
            Ok(())
        }
        fn try_send(&self, data: Bytes) -> clasp_transport::Result<()> {
            self.recorded.lock().unwrap().push(data);
            Ok(())
        }
        fn try_send_classified(
            &self,
            data: Bytes,
            _policy: DropPolicy,
            _key: Option<std::sync::Arc<str>>,
        ) -> clasp_transport::Result<PushOutcome> {
            self.recorded.lock().unwrap().push(data);
            Ok(PushOutcome::Queued)
        }
        fn is_connected(&self) -> bool {
            true
        }
        async fn close(&self) -> clasp_transport::Result<()> {
            Ok(())
        }
    }

    /// Wrap an encoded message as the bus would hand it to the router.
    fn inbound(payload: &[u8]) -> clasp_bus::InboundSignal {
        clasp_bus::InboundSignal {
            subject: "clasp.test".to_string(),
            origin: "pod-remote".to_string(),
            payload: payload.to_vec(),
        }
    }

    fn recording_session(recorded: std::sync::Arc<std::sync::Mutex<Vec<Bytes>>>) -> Arc<Session> {
        Arc::new(Session::new(
            Arc::new(RecordingSender { recorded }),
            "rec".to_string(),
            vec![],
        ))
    }

    /// A cross-pod signal whose address starts with a multibyte character must
    /// not panic the bus inbound task (it would stop all cross-pod delivery).
    #[test]
    fn deliver_inbound_survives_multibyte_leading_address() {
        use crate::subscription::{Subscription, SubscriptionManager};
        use clasp_core::{PublishMessage, SetMessage, SubscribeOptions, Value};

        let subscriptions = Arc::new(SubscriptionManager::new());
        subscriptions.add(
            Subscription::new(
                1,
                "s1".to_string(),
                "/**",
                vec![],
                SubscribeOptions::default(),
            )
            .unwrap(),
        );
        let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
        let rec = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        sessions.insert("s1".to_string(), recording_session(rec.clone()));
        let state = Arc::new(RouterState::new());

        let publish = Message::Publish(PublishMessage {
            address: "\u{e9}/x".to_string(),
            signal: Some(SignalType::Event),
            value: Some(Value::Int(1)),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        });
        deliver_inbound(
            &inbound(&codec::encode(&publish).unwrap()),
            &state,
            &subscriptions,
            &sessions,
        );

        let set = Message::Set(SetMessage {
            address: "\u{1F600}".to_string(),
            value: Value::Int(2),
            revision: Some(1),
            lock: false,
            unlock: false,
            ttl: None,
        });
        deliver_inbound(
            &inbound(&codec::encode(&set).unwrap()),
            &state,
            &subscriptions,
            &sessions,
        );

        assert_eq!(rec.lock().unwrap().len(), 2);
    }

    #[test]
    fn deliver_inbound_fans_out_to_matching_local_subscribers() {
        use crate::subscription::{Subscription, SubscriptionManager};
        use clasp_core::{PublishMessage, SubscribeOptions, Value};

        let subscriptions = Arc::new(SubscriptionManager::new());
        subscriptions.add(
            Subscription::new(
                1,
                "s1".to_string(),
                "/room/**",
                vec![],
                SubscribeOptions::default(),
            )
            .unwrap(),
        );
        subscriptions.add(
            Subscription::new(
                1,
                "s2".to_string(),
                "/other/**",
                vec![],
                SubscribeOptions::default(),
            )
            .unwrap(),
        );

        let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
        let rec1 = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let rec2 = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        sessions.insert("s1".to_string(), recording_session(rec1.clone()));
        sessions.insert("s2".to_string(), recording_session(rec2.clone()));

        let pub_msg = PublishMessage {
            address: "/room/42".to_string(),
            signal: Some(SignalType::Event),
            value: Some(Value::Int(7)),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        };
        let payload = codec::encode(&Message::Publish(pub_msg)).unwrap();

        let state = Arc::new(RouterState::new());
        deliver_inbound(&inbound(&payload), &state, &subscriptions, &sessions);

        assert_eq!(
            rec1.lock().unwrap().len(),
            1,
            "the matching subscriber receives the inbound signal"
        );
        assert!(
            rec2.lock().unwrap().is_empty(),
            "a non-matching subscriber is not delivered to"
        );
    }

    #[test]
    fn deliver_inbound_ignores_non_publish_and_garbage() {
        use crate::subscription::SubscriptionManager;

        let subscriptions = Arc::new(SubscriptionManager::new());
        let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
        let state = Arc::new(RouterState::new());

        // Garbage bytes: decode fails, no panic, no-op.
        deliver_inbound(
            &inbound(b"\xff\xff not a frame"),
            &state,
            &subscriptions,
            &sessions,
        );
        // A message that is neither PUBLISH nor SET is ignored.
        let ping = codec::encode(&Message::Ping).unwrap();
        deliver_inbound(&inbound(&ping), &state, &subscriptions, &sessions);
    }

    #[test]
    fn deliver_inbound_set_breaks_an_equal_revision_tie_by_publishing_pod() {
        use crate::subscription::SubscriptionManager;
        use clasp_core::state::ClusterRevisions;
        use clasp_core::{SetMessage, Value};

        let subscriptions = Arc::new(SubscriptionManager::new());
        let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
        let remote_set = |value: i64, origin: &str| {
            let payload = codec::encode(&Message::Set(SetMessage {
                address: "/tie/x".to_string(),
                value: Value::Int(value),
                revision: Some(500),
                lock: false,
                unlock: false,
                ttl: None,
            }))
            .unwrap();
            clasp_bus::InboundSignal {
                subject: "clasp.tie.x".to_string(),
                origin: origin.to_string(),
                payload: payload.to_vec(),
            }
        };
        // This pod is "pod-m" and wrote the address at revision 500.
        let state = Arc::new(RouterState::new());
        state.set_cluster_revisions(ClusterRevisions::with_clock("pod-m", Arc::new(|| 500)));
        state
            .set(
                "/tie/x",
                Value::Int(1),
                &"s1".to_string(),
                None,
                false,
                false,
                None,
            )
            .unwrap();
        assert_eq!(state.get_state("/tie/x").unwrap().revision, 500);

        // The same revision from a lower pod id loses.
        deliver_inbound(&remote_set(2, "pod-a"), &state, &subscriptions, &sessions);
        assert_eq!(state.get("/tie/x"), Some(Value::Int(1)));

        // The same revision from a higher pod id wins and records that pod.
        deliver_inbound(&remote_set(3, "pod-z"), &state, &subscriptions, &sessions);
        assert_eq!(state.get("/tie/x"), Some(Value::Int(3)));
        let held = state.get_state("/tie/x").unwrap();
        assert_eq!(held.revision, 500);
        assert_eq!(held.origin.as_deref(), Some("pod-z"));

        // A redelivery of that write is a duplicate.
        deliver_inbound(&remote_set(4, "pod-z"), &state, &subscriptions, &sessions);
        assert_eq!(state.get("/tie/x"), Some(Value::Int(3)));
    }

    #[test]
    fn deliver_inbound_applies_remote_set_and_fans_out_when_fresh() {
        use crate::subscription::{Subscription, SubscriptionManager};
        use clasp_core::{SetMessage, SubscribeOptions, Value};

        let subscriptions = Arc::new(SubscriptionManager::new());
        subscriptions.add(
            Subscription::new(
                1,
                "s1".to_string(),
                "/state/**",
                vec![],
                SubscribeOptions::default(),
            )
            .unwrap(),
        );
        let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
        let rec1 = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        sessions.insert("s1".to_string(), recording_session(rec1.clone()));
        let state = Arc::new(RouterState::new());

        // A remote SET carrying its assigned revision applies to local state and
        // fans out to the matching Param subscriber.
        let set_msg = SetMessage {
            address: "/state/x".to_string(),
            value: Value::Int(42),
            revision: Some(5),
            lock: false,
            unlock: false,
            ttl: None,
        };
        let payload = codec::encode(&Message::Set(set_msg)).unwrap();
        deliver_inbound(&inbound(&payload), &state, &subscriptions, &sessions);

        assert_eq!(
            state.get("/state/x"),
            Some(Value::Int(42)),
            "cache converged"
        );
        assert_eq!(rec1.lock().unwrap().len(), 1, "fresh remote SET delivered");

        // A stale SET (lower revision) neither overwrites state nor delivers.
        let stale = SetMessage {
            address: "/state/x".to_string(),
            value: Value::Int(99),
            revision: Some(3),
            lock: false,
            unlock: false,
            ttl: None,
        };
        let stale_payload = codec::encode(&Message::Set(stale)).unwrap();
        deliver_inbound(&inbound(&stale_payload), &state, &subscriptions, &sessions);

        assert_eq!(
            state.get("/state/x"),
            Some(Value::Int(42)),
            "stale remote SET does not overwrite newer local value"
        );
        assert_eq!(
            rec1.lock().unwrap().len(),
            1,
            "a stale remote SET is not delivered"
        );

        // A SET with no revision cannot be ordered and is dropped.
        let no_rev = SetMessage {
            address: "/state/x".to_string(),
            value: Value::Int(7),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        };
        let no_rev_payload = codec::encode(&Message::Set(no_rev)).unwrap();
        deliver_inbound(&inbound(&no_rev_payload), &state, &subscriptions, &sessions);
        assert_eq!(state.get("/state/x"), Some(Value::Int(42)));
        assert_eq!(rec1.lock().unwrap().len(), 1);
    }

    #[test]
    fn policy_for_maps_each_signal_type() {
        assert_eq!(policy_for(SignalType::Param), DropPolicy::Coalesce);
        assert_eq!(policy_for(SignalType::Stream), DropPolicy::DropOldest);
        assert_eq!(policy_for(SignalType::Gesture), DropPolicy::DropOldest);
        assert_eq!(policy_for(SignalType::Timeline), DropPolicy::DropOldest);
        assert_eq!(policy_for(SignalType::Event), DropPolicy::DropNewest);
    }

    #[test]
    fn delivered_and_coalesced_are_not_drops() {
        for outcome in [PushOutcome::Queued, PushOutcome::Coalesced] {
            let session = session_with(outcome);
            let id = session.id.clone();
            try_send_with_drop_tracking_sync(&session, Bytes::new(), &id, SignalType::Param, None);
            assert_eq!(
                session.total_drops(),
                0,
                "{outcome:?} must not count as a drop"
            );
        }
    }

    #[test]
    fn evicted_and_rejected_are_drops() {
        // Drop-oldest eviction of a stream sample is counted (never disconnects).
        let session = session_with(PushOutcome::DroppedOldest);
        let id = session.id.clone();
        try_send_with_drop_tracking_sync(&session, Bytes::new(), &id, SignalType::Stream, None);
        assert_eq!(session.drops_by_type(SignalType::Stream), 1);

        // A rejected event is counted and feeds the slow-consumer disconnect.
        let session = session_with(PushOutcome::Rejected);
        let id = session.id.clone();
        try_send_with_drop_tracking_sync(&session, Bytes::new(), &id, SignalType::Event, None);
        assert_eq!(session.drops_by_type(SignalType::Event), 1);
    }
}
