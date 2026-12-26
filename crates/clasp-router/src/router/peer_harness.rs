//! A scripted peer on a real connection task, and the helpers the
//! session tests share.

use super::*;
use bytes::Bytes;
use clasp_core::{HelloMessage, PublishMessage};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::mpsc;

/// The server side of a connection whose peer the test scripts by hand.
/// Unlike a real client it never answers a close and never hangs up on
/// its own, like a peer on a dead or half-open link.
pub(super) struct PeerSender {
    sent: Arc<parking_lot::Mutex<Vec<Message>>>,
    closes: Arc<AtomicUsize>,
    keepalives: Arc<AtomicUsize>,
    received: Arc<parking_lot::Mutex<Option<std::time::Instant>>>,
}

#[async_trait::async_trait]
impl TransportSender for PeerSender {
    async fn send(&self, data: Bytes) -> clasp_transport::Result<()> {
        self.try_send(data)
    }
    fn try_send(&self, data: Bytes) -> clasp_transport::Result<()> {
        if let Ok((msg, _)) = codec::decode(&data) {
            self.sent.lock().push(msg);
        }
        Ok(())
    }
    fn is_connected(&self) -> bool {
        true
    }
    async fn close(&self) -> clasp_transport::Result<()> {
        self.closes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn send_keepalive(&self) -> bool {
        self.keepalives.fetch_add(1, Ordering::SeqCst);
        true
    }
    fn last_received(&self) -> Option<std::time::Instant> {
        *self.received.lock()
    }
}

pub(super) struct PeerReceiver(mpsc::Receiver<TransportEvent>);

#[async_trait::async_trait]
impl TransportReceiver for PeerReceiver {
    async fn recv(&mut self) -> Option<TransportEvent> {
        self.0.recv().await
    }
}

/// Test handle on one scripted connection.
pub(super) struct Peer {
    /// Feeds the router's read loop. `is_closed()` turns true once the
    /// connection task has exited and dropped its receiver.
    pub(super) inbound: mpsc::Sender<TransportEvent>,
    pub(super) sent: Arc<parking_lot::Mutex<Vec<Message>>>,
    pub(super) closes: Arc<AtomicUsize>,
    /// Transport keepalives the router sent this peer.
    pub(super) keepalives: Arc<AtomicUsize>,
    /// What the transport reports as the last time it heard the peer.
    /// `None` (the default) is a transport that does not track it.
    pub(super) received: Arc<parking_lot::Mutex<Option<std::time::Instant>>>,
}

impl Peer {
    /// Open a connection on `router` and complete the handshake.
    pub(super) async fn connect(router: &Router) -> Self {
        Self::connect_with_token(router, None).await
    }

    /// Open a connection presenting `token` in HELLO and complete the
    /// handshake.
    pub(super) async fn connect_with_token(router: &Router, token: Option<String>) -> Self {
        Self::connect_with(router, vec![], token).await
    }

    /// Open a connection whose HELLO lists `features` and presents
    /// `token`, and complete the handshake.
    pub(super) async fn connect_with(
        router: &Router,
        features: Vec<String>,
        token: Option<String>,
    ) -> Self {
        let (inbound, rx) = mpsc::channel(64);
        let sent = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let closes = Arc::new(AtomicUsize::new(0));
        let keepalives = Arc::new(AtomicUsize::new(0));
        let received = Arc::new(parking_lot::Mutex::new(None));
        let sender = PeerSender {
            sent: Arc::clone(&sent),
            closes: Arc::clone(&closes),
            keepalives: Arc::clone(&keepalives),
            received: Arc::clone(&received),
        };
        *router.running.write() = true;
        let addr = "127.0.0.1:1".parse().unwrap();
        let slot = router.connection_slot(addr).expect("under max_sessions");
        router.handle_connection(Arc::new(sender), PeerReceiver(rx), addr, "internal", slot);
        let peer = Self {
            inbound,
            sent,
            closes,
            keepalives,
            received,
        };
        peer.send(Message::Hello(HelloMessage {
            version: 2,
            name: "peer".to_string(),
            features,
            capabilities: None,
            token,
        }))
        .await;
        assert!(
            eventually(|| peer
                .sent
                .lock()
                .iter()
                .any(|m| matches!(m, Message::Snapshot(_))))
            .await,
            "handshake did not complete"
        );
        peer
    }

    pub(super) async fn send(&self, msg: Message) {
        self.inbound
            .send(TransportEvent::Data(codec::encode(&msg).unwrap()))
            .await
            .expect("connection task is gone");
    }

    pub(super) fn publish(address: &str) -> Message {
        Message::Publish(PublishMessage {
            address: address.to_string(),
            signal: None,
            value: Some(clasp_core::Value::Int(1)),
            payload: None,
            samples: None,
            rate: None,
            id: None,
            phase: None,
            timestamp: None,
            timeline: None,
        })
    }
}

pub(super) async fn eventually(check: impl Fn() -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    check()
}

pub(super) fn authenticated_router(tokens: &[(&str, &str, Option<Duration>)]) -> Router {
    let cpsk = CpskValidator::new();
    for (token, scopes, ttl) in tokens {
        let mut info = clasp_core::TokenInfo::new(
            token.to_string(),
            clasp_core::security::parse_scopes(scopes).unwrap(),
        );
        if let Some(ttl) = ttl {
            info = info.with_expires_in(*ttl);
        }
        cpsk.register(token.to_string(), info);
    }
    Router::new(RouterConfig {
        security_mode: SecurityMode::Authenticated,
        ..RouterConfig::default()
    })
    .with_validator(cpsk)
}

pub(super) const TOKEN_A: &str = "cpsk_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

pub(super) const TOKEN_B: &str = "cpsk_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

pub(super) fn last_error(peer: &Peer) -> Option<u16> {
    peer.sent.lock().iter().rev().find_map(|m| match m {
        Message::Error(e) => Some(e.code),
        _ => None,
    })
}

pub(super) fn published(peer: &Peer) -> Vec<String> {
    peer.sent
        .lock()
        .iter()
        .filter_map(|m| match m {
            Message::Publish(p) => Some(p.address.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn publish_as(address: &str, signal: Option<SignalType>) -> Message {
    let Message::Publish(mut publish) = Peer::publish(address) else {
        unreachable!()
    };
    publish.signal = signal;
    Message::Publish(publish)
}

pub(super) fn errors(peer: &Peer) -> usize {
    peer.sent
        .lock()
        .iter()
        .filter(|m| matches!(m, Message::Error(_)))
        .count()
}
