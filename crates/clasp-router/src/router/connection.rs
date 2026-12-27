//! One client connection: the handshake, the message loop and the
//! teardown.
//!
//! The connection's task lives as long as the client, so its future is what
//! an idle connection costs. The handshake and the work for each message run
//! in boxed futures of their own: the task itself holds only what the loop
//! waits on.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use clasp_core::{codec, ErrorMessage, Frame, Message, SecurityMode, TokenValidator};
use clasp_transport::{TransportEvent, TransportReceiver};
use dashmap::DashMap;
use parking_lot::RwLock;
use tracing::{debug, error, info, warn};

use super::{connection_slots, send_close_error, SessionHoldings};
use crate::delivery::{Deliverer, Outbox};
use crate::event_log::EventLog;
use crate::gesture::GestureRegistry;
use crate::handlers;
use crate::p2p::P2PCapabilities;
use crate::subscription::SubscriptionManager;
use crate::{RouterConfig, RouterState, Session, SessionId, SignalTransform, WriteValidator};

/// Timeout for clients to complete the handshake (send Hello message)
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// What the router hands a connection's task.
pub(super) struct Connection {
    pub(super) sessions: Arc<DashMap<SessionId, Arc<Session>>>,
    pub(super) subscriptions: Arc<SubscriptionManager>,
    pub(super) state: Arc<RouterState>,
    pub(super) config: Arc<RouterConfig>,
    pub(super) running: Arc<RwLock<bool>>,
    pub(super) shutdown_rx: tokio::sync::watch::Receiver<bool>,
    pub(super) token_validator: Option<Arc<dyn TokenValidator>>,
    pub(super) security_mode: SecurityMode,
    pub(super) p2p_capabilities: Arc<P2PCapabilities>,
    pub(super) gesture_registry: Option<Arc<GestureRegistry>>,
    pub(super) write_validator: Option<Arc<dyn WriteValidator>>,
    pub(super) deliverer: Deliverer,
    pub(super) outbox: Outbox,
    pub(super) transforms: Option<Arc<dyn SignalTransform>>,
    pub(super) bus_interest: Arc<crate::bus_interest::BusInterest>,
    pub(super) presence: Arc<crate::presence::SessionPresence>,
    pub(super) event_log: Option<Arc<EventLog>>,
}

/// Whether the loop goes on after a message.
enum Flow {
    Continue,
    Close,
}

impl Connection {
    fn ctx<'a>(&'a self, session: &'a Option<Arc<Session>>) -> handlers::HandlerContext<'a> {
        handlers::HandlerContext {
            session,
            outbox: &self.outbox,
            deliverer: &self.deliverer,
            sessions: &self.sessions,
            subscriptions: &self.subscriptions,
            state: &self.state,
            config: &self.config,
            security_mode: self.security_mode,
            token_validator: &self.token_validator,
            p2p_capabilities: &self.p2p_capabilities,
            gesture_registry: &self.gesture_registry,
            write_validator: &self.write_validator,
            transforms: &self.transforms,
            bus_interest: &self.bus_interest,
            presence: &self.presence,
            event_log: &self.event_log,
        }
    }

    /// Serve the connection until the client leaves, the router shuts down
    /// or the session is evicted.
    pub(super) async fn run(
        mut self,
        mut receiver: impl TransportReceiver,
        addr: SocketAddr,
        slot: connection_slots::ConnectionSlot,
    ) {
        let _slot = slot;
        let Some(conn_session) = Box::pin(self.handshake(&mut receiver, addr)).await else {
            return;
        };
        let session = Some(Arc::clone(&conn_session));

        // A token with an expiry ends the session at that moment.
        let token_expiry =
            crate::session::sleep_until_token_expiry(conn_session.token_expires_at());
        tokio::pin!(token_expiry);

        // Phase 2: Main message loop (after successful handshake)
        let mut close_transport = false;
        while *self.running.read() {
            let event = tokio::select! {
                _ = self.shutdown_rx.changed() => {
                    debug!("Closing connection {} due to router shutdown", addr);
                    close_transport = true;
                    break;
                }
                _ = &mut token_expiry => {
                    info!("Closing connection {}: token expired", addr);
                    send_close_error(&conn_session, 302, "Token has expired".to_string());
                    close_transport = true;
                    break;
                }
                _ = conn_session.evicted() => {
                    // The idle sweep already tore the session down.
                    // Stop here rather than keep serving a session the
                    // router no longer routes to.
                    info!("Closing connection {}: session evicted", addr);
                    close_transport = true;
                    break;
                }
                event = receiver.recv() => event,
            };
            match event {
                Some(TransportEvent::Data(data)) => {
                    let flow = Box::pin(self.on_data(&conn_session, &session, addr, data)).await;
                    if let Flow::Close = flow {
                        break;
                    }
                }
                Some(TransportEvent::Disconnected { reason }) => {
                    debug!("Client {} disconnected: {:?}", addr, reason);
                    break;
                }
                Some(TransportEvent::Error(e)) => {
                    debug!("Transport error from {}: {}", addr, e);
                    break;
                }
                None => {
                    break;
                }
                _ => {}
            }
        }

        // On a router-initiated close (shutdown or eviction), close the
        // transport cleanly so the client observes a close rather than
        // a dropped socket. The write-drain loop flushes any queued
        // frames as the sender drops.
        if close_transport {
            let _ = self.outbox.close().await;
        }

        // Cleanup session. A no-op if the idle sweep got here first.
        debug!("Removing session {}", conn_session.id);
        let holdings = SessionHoldings {
            sessions: &self.sessions,
            subscriptions: &self.subscriptions,
            bus_interest: &self.bus_interest,
            p2p_capabilities: &self.p2p_capabilities,
            presence: &self.presence,
            state: &self.state,
        };
        Box::pin(holdings.teardown(&conn_session.id)).await;
        #[cfg(feature = "metrics")]
        metrics::gauge!("clasp_sessions_active").decrement(1.0);
    }

    /// Phase 1: wait for HELLO and process it. The session, or `None` when
    /// the connection should end.
    async fn handshake(
        &self,
        receiver: &mut impl TransportReceiver,
        addr: SocketAddr,
    ) -> Option<Arc<Session>> {
        let outbox = &self.outbox;
        let mut session: Option<Arc<Session>> = None;
        let mut handshake_complete = false;

        let handshake_result = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
            loop {
                match receiver.recv().await {
                    Some(TransportEvent::Data(data)) => {
                        // Decode and check if it's a Hello message
                        match codec::decode(&data) {
                            Ok((msg, _)) => {
                                if matches!(msg, Message::Hello(_)) {
                                    return Some(data);
                                } else {
                                    // Non-Hello message before handshake
                                    warn!(
                                        "Received non-Hello message before handshake from {}",
                                        addr
                                    );
                                    return None;
                                }
                            }
                            Err(e) => {
                                warn!("Decode error during handshake from {}: {}", addr, e);
                                return None;
                            }
                        }
                    }
                    Some(TransportEvent::Disconnected { .. }) | None => {
                        return None;
                    }
                    Some(TransportEvent::Error(e)) => {
                        error!("Transport error during handshake from {}: {}", addr, e);
                        return None;
                    }
                    _ => {}
                }
            }
        })
        .await;

        // Check handshake result
        let hello_data = match handshake_result {
            Ok(Some(data)) => data,
            Ok(None) => {
                info!("Handshake failed for {}", addr);
                return None;
            }
            Err(_) => {
                warn!(
                    "Handshake timeout for {} after {:?}",
                    addr, HANDSHAKE_TIMEOUT
                );
                return None;
            }
        };

        // Process the Hello message
        if let Ok((msg, frame)) = codec::decode(&hello_data) {
            let ctx = self.ctx(&session);
            if let Some(response) = handlers::handle_message(&msg, &frame, &ctx).await {
                match response {
                    handlers::MessageResult::NewSession(s) => {
                        tracing::Span::current()
                            .record("session_id", tracing::field::display(&s.id));
                        session = Some(s);
                        handshake_complete = true;
                    }
                    handlers::MessageResult::Send(Message::Error(error)) => {
                        let name = match &msg {
                            Message::Hello(hello) => hello.name.as_str(),
                            _ => "",
                        };
                        self.deliverer.refuse_hello(outbox, name, error).await;
                    }
                    handlers::MessageResult::Send(other) => {
                        warn!(
                            "Not sending {:?} to {}: no session yet",
                            other.type_code(),
                            addr
                        );
                    }
                    handlers::MessageResult::Disconnect => {
                        info!(
                            "Disconnecting client {} due to auth failure during handshake",
                            addr
                        );
                        return None;
                    }
                    _ => {}
                }
            }
        }

        if !handshake_complete {
            debug!("Handshake incomplete for {}", addr);
            return None;
        }

        session
    }

    /// Decode a frame from the client of an established session, adding
    /// the leading `/` to any address it was sent without (as a 4.x router
    /// took them) before the address limits apply. The session's outbox
    /// records such a client's spelling to give it back.
    fn decode(&self, conn_session: &Session, data: &[u8]) -> clasp_core::Result<(Message, Frame)> {
        let (mut message, frame) = codec::decode_without_limits(data)?;
        let lacks_slash = clasp_core::limits::needs_leading_slashes(&message);
        conn_session.outbox.note_inbound(&message, lacks_slash, || {
            self.subscriptions.of_session(&conn_session.id)
        });
        if lacks_slash {
            clasp_core::limits::add_leading_slashes(&mut message);
        }
        clasp_core::limits::check_inbound(&message)?;
        Ok((message, frame))
    }

    /// One frame from the client of an established session.
    async fn on_data(
        &self,
        conn_session: &Arc<Session>,
        session: &Option<Arc<Session>>,
        addr: SocketAddr,
        data: Bytes,
    ) -> Flow {
        let Connection {
            config,
            deliverer,
            sessions,
            ..
        } = self;
        // Any message from the client is activity. Without
        // this only outbound sends counted, so a client
        // that publishes but is sent nothing looked idle.
        conn_session.touch();

        // Decode message
        match self.decode(conn_session, &data) {
            Ok((msg, frame)) => {
                // Rate limit, a BUNDLE by the messages it
                // carries. A flood gets one ERROR 429.
                if let crate::RateAdmit::Refused { first } =
                    conn_session.take_rate(crate::rate_limit::cost_of(&msg))
                {
                    if first {
                        debug!("Rate limit exceeded for session {}", conn_session.id);
                        let error = Message::Error(ErrorMessage {
                            code: 429,
                            message: format!(
                                "Rate limit exceeded: {} operations per second",
                                config.max_messages_per_second
                            ),
                            address: None,
                            correlation_id: None,
                        });
                        let _ = deliverer.reply(conn_session, &error).await;
                    }
                    return Flow::Continue;
                }
                let ctx = self.ctx(session);
                if let Some(response) = handlers::handle_message(&msg, &frame, &ctx).await {
                    match response {
                        handlers::MessageResult::NewSession(s) => {
                            // Only the handshake creates a
                            // session; the HELLO handler
                            // rejects a repeat. If one is
                            // ever produced here, discard
                            // it instead of replacing the
                            // live session, which would
                            // orphan that session's state.
                            warn!(
                                "Discarding unexpected new session {} on established connection {}",
                                s.id, addr
                            );
                            sessions.remove(&s.id);
                        }
                        handlers::MessageResult::Send(reply) => {
                            if let Err(e) = deliverer.reply(conn_session, &reply).await {
                                error!("Send error: {}", e);
                                return Flow::Close;
                            }
                        }
                        handlers::MessageResult::Disconnect => {
                            info!("Disconnecting client {} due to auth failure", addr);
                            return Flow::Close;
                        }
                        handlers::MessageResult::None => {}
                    }
                }
            }
            // Over the address limits (clasp_core::limits):
            // tell the client why, and keep the session.
            Err(clasp_core::Error::InvalidAddress(reason)) => {
                debug!("Refused a message from {}: {}", addr, reason);
                let error = Message::Error(ErrorMessage {
                    code: clasp_core::error::ErrorCode::InvalidAddress as u16,
                    message: reason,
                    address: None,
                    correlation_id: None,
                });
                let _ = deliverer.reply(conn_session, &error).await;
            }
            Err(e) => {
                warn!("Decode error from {}: {}", addr, e);
            }
        }
        Flow::Continue
    }
}
