//! Cross-pod bus interest must be released only by the registration that took
//! it.
//!
//! The router reference-counts NATS subject interest per local subscription.
//! Sessions that subscribe through a path other than the client SUBSCRIBE
//! handler (federation peers, the MQTT and OSC adapters) share the same
//! subscription trie and session map, so their teardown runs through the same
//! release code. If that teardown decrements a count it never incremented, it
//! unsubscribes a subject an ordinary client still needs, and that client
//! silently stops receiving cross-pod signals.
//!
//! These tests drive a real WebSocket-served router wired to a recording bus
//! and assert on the subscribe/unsubscribe calls the bus actually sees.

#![cfg(feature = "websocket")]
#![cfg(any(feature = "federation", feature = "osc-server"))]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use clasp_bus::{BusResult, InboundSignal, SignalBus};
use clasp_core::{codec, HelloMessage, Message, SubscribeMessage};
use clasp_router::{Router, RouterConfig};
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::timeout;

/// A bus that records subscribe and unsubscribe calls. `is_local` is false so
/// the router treats it as a real cross-pod bus and tracks interest.
#[derive(Default)]
struct RecordingBus {
    subscribed: Mutex<Vec<String>>,
    unsubscribed: Mutex<Vec<String>>,
}

/// The recorded subscribe and unsubscribe calls for address subjects. The
/// late-joiner state subjects every pod with a bus holds for its whole life
/// are left out: these tests are about address interest.
impl RecordingBus {
    fn subscribed(&self) -> Vec<String> {
        addresses_only(&self.subscribed.lock().unwrap())
    }
    fn unsubscribed(&self) -> Vec<String> {
        addresses_only(&self.unsubscribed.lock().unwrap())
    }
}

fn addresses_only(subjects: &[String]) -> Vec<String> {
    subjects
        .iter()
        .filter(|s| {
            !clasp_bus::is_state_request_subject(s) && !clasp_bus::is_state_reply_subject(s)
        })
        .cloned()
        .collect()
}

#[async_trait]
impl SignalBus for RecordingBus {
    async fn publish(&self, _subject: &str, _payload: Bytes) -> BusResult<()> {
        Ok(())
    }
    async fn subscribe(&self, subject: &str) -> BusResult<()> {
        self.subscribed.lock().unwrap().push(subject.to_string());
        Ok(())
    }
    async fn unsubscribe(&self, subject: &str) -> BusResult<()> {
        self.unsubscribed.lock().unwrap().push(subject.to_string());
        Ok(())
    }
    fn is_local(&self) -> bool {
        false
    }
}

async fn find_available_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

/// Poll `check` until it holds or `max` elapses.
async fn eventually(max: Duration, check: impl Fn() -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < max {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    check()
}

async fn handshake<S: TransportSender, R: TransportReceiver>(
    sender: &S,
    receiver: &mut R,
    name: &str,
    features: &[&str],
) {
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: name.to_string(),
        features: features.iter().map(|f| f.to_string()).collect(),
        capabilities: None,
        token: None,
    });
    sender.send(codec::encode(&hello).unwrap()).await.unwrap();
    let done = timeout(Duration::from_secs(3), async {
        loop {
            if let Some(TransportEvent::Data(data)) = receiver.recv().await {
                if let Ok((Message::Snapshot(_), _)) = codec::decode(&data) {
                    break;
                }
            }
        }
    })
    .await;
    assert!(done.is_ok(), "handshake timed out");
}

async fn subscribe<S: TransportSender>(sender: &S, id: u32, pattern: &str) {
    let msg = Message::Subscribe(SubscribeMessage {
        id,
        pattern: pattern.to_string(),
        types: vec![],
        options: None,
    });
    sender.send(codec::encode(&msg).unwrap()).await.unwrap();
}

#[cfg(feature = "federation")]
mod federation {
    use super::*;
    use clasp_core::{FederationOp, FederationSyncMessage, UnsubscribeMessage};
    use std::collections::HashMap;

    fn room_subjects() -> Vec<String> {
        vec!["clasp.room.>".to_string()]
    }

    struct Harness {
        router: Arc<Router>,
        bus: Arc<RecordingBus>,
        url: String,
        handle: tokio::task::JoinHandle<()>,
        // Held so the router's inbound fan-out task stays parked instead of
        // seeing a closed channel.
        _inbound: mpsc::Sender<InboundSignal>,
    }

    async fn start() -> Harness {
        let bus = Arc::new(RecordingBus::default());
        let (tx, rx) = mpsc::channel(8);
        let router = Arc::new(
            Router::new(RouterConfig {
                features: vec!["param".to_string(), "federation".to_string()],
                ..Default::default()
            })
            .with_signal_bus(bus.clone(), rx),
        );
        let port = find_available_port().await;
        let addr = format!("127.0.0.1:{}", port);
        let handle = {
            let router = Arc::clone(&router);
            let addr = addr.clone();
            tokio::spawn(async move {
                let _ = router.serve_websocket(&addr).await;
            })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        Harness {
            router,
            bus,
            url: format!("ws://{}", addr),
            handle,
            _inbound: tx,
        }
    }

    async fn declare<S: TransportSender, R: TransportReceiver>(
        sender: &S,
        receiver: &mut R,
        patterns: &[&str],
    ) {
        let msg = Message::FederationSync(FederationSyncMessage {
            op: FederationOp::DeclareNamespaces,
            patterns: patterns.iter().map(|p| p.to_string()).collect(),
            revisions: HashMap::new(),
            since_revision: None,
            origin: Some("peer".to_string()),
        });
        sender.send(codec::encode(&msg).unwrap()).await.unwrap();
        let acked = timeout(Duration::from_secs(3), async {
            loop {
                if let Some(TransportEvent::Data(data)) = receiver.recv().await {
                    if let Ok((Message::Ack(_), _)) = codec::decode(&data) {
                        break;
                    }
                }
            }
        })
        .await;
        assert!(acked.is_ok(), "DeclareNamespaces was not acknowledged");
    }

    /// A federation peer that declared the same namespace as a client's
    /// subscription must not, on leaving, release the client's bus interest.
    #[tokio::test]
    async fn federation_peer_disconnect_keeps_client_bus_interest() {
        let h = start().await;

        let (client, mut client_rx) = WebSocketTransport::connect(&h.url).await.unwrap();
        handshake(&client, &mut client_rx, "client", &["param"]).await;
        subscribe(&client, 1, "/room/**").await;
        assert!(
            eventually(Duration::from_secs(2), || h.bus.subscribed()
                == room_subjects())
            .await,
            "client subscription should register bus interest, got {:?}",
            h.bus.subscribed()
        );

        let (peer, mut peer_rx) = WebSocketTransport::connect(&h.url).await.unwrap();
        handshake(&peer, &mut peer_rx, "peer", &["param", "federation"]).await;
        declare(&peer, &mut peer_rx, &["/room/**"]).await;
        assert_eq!(h.router.session_count(), 2);

        peer.close().await.unwrap();
        drop(peer_rx);
        assert!(
            eventually(Duration::from_secs(3), || h.router.session_count() == 1).await,
            "peer session should be torn down"
        );
        // Give the teardown's bus calls time to land before asserting none did.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            h.bus.unsubscribed().is_empty(),
            "the client is still subscribed to /room/**, but the peer leaving \
             unsubscribed {:?}",
            h.bus.unsubscribed()
        );

        // The client's own unsubscribe is the last release and does unsubscribe.
        let unsub = Message::Unsubscribe(UnsubscribeMessage { id: 1 });
        client.send(codec::encode(&unsub).unwrap()).await.unwrap();
        assert!(
            eventually(Duration::from_secs(2), || h.bus.unsubscribed()
                == room_subjects())
            .await,
            "last release should unsubscribe, got {:?}",
            h.bus.unsubscribed()
        );
        // Each subject was subscribed exactly once over the whole exchange.
        assert_eq!(h.bus.subscribed(), room_subjects());

        h.handle.abort();
    }

    /// Federation peers register their own interest, so a namespace only a
    /// peer wants is subscribed on the bus, moved on re-declare, and released
    /// exactly once when the peer leaves.
    #[tokio::test]
    async fn federation_peer_interest_follows_declared_namespaces() {
        let h = start().await;

        let (peer, mut peer_rx) = WebSocketTransport::connect(&h.url).await.unwrap();
        handshake(&peer, &mut peer_rx, "peer", &["param", "federation"]).await;

        declare(&peer, &mut peer_rx, &["/room/**"]).await;
        assert_eq!(h.bus.subscribed(), room_subjects());

        // Re-declaring the same namespace keeps the subject subscribed
        // throughout: no unsubscribe, no second subscribe.
        declare(&peer, &mut peer_rx, &["/room/**"]).await;
        assert_eq!(h.bus.subscribed(), room_subjects());
        assert!(h.bus.unsubscribed().is_empty());

        // Re-declare a different namespace: the old one is released.
        declare(&peer, &mut peer_rx, &["/other/**"]).await;
        let other = vec!["clasp.other.>".to_string()];
        assert_eq!(
            h.bus.subscribed(),
            [room_subjects(), other.clone()].concat()
        );
        assert_eq!(h.bus.unsubscribed(), room_subjects());

        peer.close().await.unwrap();
        drop(peer_rx);
        assert!(
            eventually(Duration::from_secs(3), || h.router.session_count() == 0).await,
            "peer session should be torn down"
        );
        assert!(
            eventually(Duration::from_secs(2), || h.bus.unsubscribed()
                == [room_subjects(), other.clone()].concat())
            .await,
            "peer leaving should release its namespace exactly once, got {:?}",
            h.bus.unsubscribed()
        );

        h.handle.abort();
    }

    /// DeclareNamespaces assigns subscription ids from 50000. If the peer had
    /// an ordinary subscription under one of those ids, the declaration
    /// displaces it, and the displaced pattern's interest must be released
    /// rather than pinned forever.
    #[tokio::test]
    async fn federation_declare_releases_a_displaced_client_subscription() {
        let h = start().await;

        let (peer, mut peer_rx) = WebSocketTransport::connect(&h.url).await.unwrap();
        handshake(&peer, &mut peer_rx, "peer", &["param", "federation"]).await;

        subscribe(&peer, 50000, "/room/**").await;
        assert!(
            eventually(Duration::from_secs(2), || h.bus.subscribed()
                == room_subjects())
            .await
        );

        declare(&peer, &mut peer_rx, &["/other/**"]).await;
        assert_eq!(
            h.bus.unsubscribed(),
            room_subjects(),
            "the displaced /room/** subscription must release its interest"
        );

        h.handle.abort();
    }
}

#[cfg(feature = "osc-server")]
mod osc {
    use super::*;
    use clasp_router::{MultiProtocolConfig, OscServerConfig};
    use tokio::net::UdpSocket;

    /// An OSC peer's session lives in the shared session map but never
    /// registers bus interest. When the router's idle sweep removes it, the
    /// sweep must not release interest held by a WebSocket client with the
    /// same pattern.
    ///
    /// The sweep runs at most every 10 seconds and evicts on the pass after
    /// the one that probed the session, so this test takes about 20 seconds.
    #[tokio::test]
    async fn idle_sweep_of_osc_session_keeps_client_bus_interest() {
        let bus = Arc::new(RecordingBus::default());
        let (_inbound, rx) = mpsc::channel::<InboundSignal>(8);
        let router = Arc::new(
            Router::new(RouterConfig {
                session_timeout: 1,
                ..Default::default()
            })
            .with_signal_bus(bus.clone(), rx),
        );

        let ws_port = find_available_port().await;
        let osc_port = {
            let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            s.local_addr().unwrap().port()
        };
        let handle = {
            let router = Arc::clone(&router);
            // Which fields exist depends on the features.
            #[allow(clippy::needless_update)]
            let config = MultiProtocolConfig {
                websocket_addr: Some(format!("127.0.0.1:{}", ws_port)),
                osc: Some(OscServerConfig {
                    bind_addr: format!("127.0.0.1:{}", osc_port),
                    namespace: "/osc".to_string(),
                    session_timeout_secs: 300,
                    auto_subscribe: true,
                    ..Default::default()
                }),
                ..Default::default()
            };
            tokio::spawn(async move {
                let _ = router.serve_all(config).await;
            })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;

        let url = format!("ws://127.0.0.1:{}", ws_port);
        let (client, mut client_rx) = WebSocketTransport::connect(&url).await.unwrap();
        handshake(&client, &mut client_rx, "client", &["param"]).await;
        subscribe(&client, 1, "/osc/**").await;
        let osc_subjects = vec!["clasp.osc.>".to_string()];
        assert!(
            eventually(Duration::from_secs(2), || bus.subscribed() == osc_subjects).await,
            "client subscription should register bus interest, got {:?}",
            bus.subscribed()
        );

        // Keep the WebSocket client active so only the OSC session goes idle.
        // The client writes a param it is itself subscribed to, on a pattern
        // the OSC session does not match, so each write is delivered back to
        // the client and to nobody else.
        subscribe(&client, 2, "/keepalive").await;
        let client = Arc::new(client);
        let pinger = {
            let client = Arc::clone(&client);
            tokio::spawn(async move {
                let mut n = 0i64;
                loop {
                    n += 1;
                    let set = Message::Set(clasp_core::SetMessage {
                        address: "/keepalive".to_string(),
                        value: clasp_core::Value::Int(n),
                        revision: None,
                        lock: false,
                        unlock: false,
                        ttl: None,
                    });
                    if client.send(codec::encode(&set).unwrap()).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            })
        };
        let drain = tokio::spawn(async move { while client_rx.recv().await.is_some() {} });

        // One OSC datagram creates the OSC session and its auto-subscription
        // to /osc/**, the same pattern the client holds.
        let osc = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let packet = rosc::encoder::encode(&rosc::OscPacket::Message(rosc::OscMessage {
            addr: "/fader/1".to_string(),
            args: vec![rosc::OscType::Float(0.5)],
        }))
        .unwrap();
        osc.send_to(&packet, format!("127.0.0.1:{}", osc_port))
            .await
            .unwrap();
        assert!(
            eventually(Duration::from_secs(2), || router.session_count() == 2).await,
            "OSC session should be created"
        );
        assert_eq!(router.subscription_count(), 3);

        // Wait for the idle sweep to remove the OSC session.
        assert!(
            eventually(Duration::from_secs(35), || router.session_count() == 1).await,
            "idle sweep should remove the OSC session"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            bus.unsubscribed().is_empty(),
            "the client is still subscribed to /osc/**, but sweeping the OSC \
             session unsubscribed {:?}",
            bus.unsubscribed()
        );
        assert_eq!(router.subscription_count(), 2);

        pinger.abort();
        drain.abort();
        handle.abort();
    }
}
