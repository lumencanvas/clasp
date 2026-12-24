//! Presence and direct session-targeted routing across pods.
//!
//! Each test serves real WebSocket routers over the in-process loopback bus
//! and one shared `InMemoryPresence`, and drives them with the real client.
//! The one session-targeted path today is the P2P signal: a PUBLISH to
//! `/clasp/p2p/signal/{session_id}` goes to that one session and to nobody
//! else. With presence and a bus the target may sit on another pod, and the
//! signal reaches it through that pod's mailbox subject.
//!
//! What a test observes, and where:
//! - the target's client, for what was delivered;
//! - the sender's `last_error`, for 404 and 501;
//! - the broker's forward log, for which subjects crossed the bus and to
//!   which pod, independent of any receiving pod's local matching;
//! - the shared store, for who owns a session;
//! - each router's own counters.
//!
//! Timing: positive conditions are polled against a deadline. The few
//! negative conditions ("nothing arrives", "no error is sent") cannot be
//! polled for, so each waits one fixed settle period, after a positive
//! condition that proves the path under test already ran where one exists.

mod common;

use std::time::{Duration, Instant};

use bytes::Bytes;
use clasp_bus::{pod_mailbox, DeliveryEnvelope};
use clasp_client::Clasp;
use clasp_core::{codec, HelloMessage, Message, PublishMessage, SignalType, Value};
use clasp_presence::PresenceStore;
use clasp_test_utils::{wait_for, ValueCollector, DEFAULT_CHECK_INTERVAL};
use clasp_transport::websocket::{WebSocketReceiver, WebSocketSender};
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};
use common::{Cluster, Pod, Wiring};

/// A TTL no test comes near, for tests that are not about expiry. An entry
/// that disappears under this TTL was removed, not expired.
const LONG_TTL: Duration = Duration::from_secs(60);
/// Heartbeat interval for the tests.
const HEARTBEAT: Duration = Duration::from_millis(50);
/// Deadline for a condition that should become true.
const DEADLINE: Duration = Duration::from_secs(10);
/// How long to wait before concluding that something did not happen.
const SETTLE: Duration = Duration::from_millis(300);

// ============================================================================
// Helpers
// ============================================================================

async fn eventually<F, Fut>(check: F) -> bool
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    wait_for(check, DEFAULT_CHECK_INTERVAL, DEADLINE).await
}

fn signal_address(session_id: &str) -> String {
    format!("/clasp/p2p/signal/{session_id}")
}

/// Connect a client that stays down once disconnected, so a test sees an
/// eviction instead of a reconnect.
async fn connect(pod: &Pod) -> Clasp {
    Clasp::builder(&pod.url())
        .reconnect(false)
        .connect()
        .await
        .unwrap_or_else(|e| panic!("connect to pod {} failed: {e}", pod.id))
}

/// A bare transport-level client, for the one thing the real client does not
/// do: close its connection on demand. `Clasp::close` marks the client closed
/// but leaves the socket open, so the router never sees a disconnect.
struct RawClient {
    sender: WebSocketSender,
    _receiver: WebSocketReceiver,
    session_id: String,
}

impl RawClient {
    /// Connect, complete the handshake, and return once WELCOME has named
    /// the session.
    async fn connect(pod: &Pod) -> Self {
        let (sender, mut receiver) = WebSocketTransport::connect(&pod.url())
            .await
            .unwrap_or_else(|e| panic!("raw connect to pod {} failed: {e}", pod.id));
        let hello = Message::Hello(HelloMessage {
            version: 2,
            name: "raw".to_string(),
            features: vec![],
            capabilities: None,
            token: None,
        });
        sender
            .send(codec::encode(&hello).unwrap())
            .await
            .expect("HELLO send failed");
        let session_id = tokio::time::timeout(DEADLINE, async {
            loop {
                match receiver.recv().await {
                    Some(TransportEvent::Data(data)) => {
                        if let Ok((Message::Welcome(welcome), _)) = codec::decode(&data) {
                            break welcome.session;
                        }
                    }
                    Some(_) => {}
                    None => panic!("connection closed during the handshake"),
                }
            }
        })
        .await
        .expect("no WELCOME");
        Self {
            sender,
            _receiver: receiver,
            session_id,
        }
    }

    /// Close the connection as a well-behaved client does.
    async fn disconnect(self) {
        let _ = self.sender.close().await;
    }
}

fn session_id(client: &Clasp) -> String {
    client.session_id().expect("connected client has a session")
}

/// A connected client that collects every P2P signal addressed to it.
struct Target {
    client: Clasp,
    session_id: String,
    received: ValueCollector,
}

/// Connect a signal target on `pod`. If the cluster has a presence store,
/// wait until the pod has registered the session there.
async fn target_on(cluster: &Cluster, pod_id: &str) -> Target {
    let pod = cluster.pod(pod_id);
    let client = connect(pod).await;
    let session_id = session_id(&client);
    let received = ValueCollector::new();
    client
        .subscribe(&signal_address(&session_id), received.callback_ref())
        .await
        .expect("target subscribe failed");
    if let Some(store) = &cluster.store {
        assert!(
            eventually(|| async {
                store.find_pod(&session_id).await.unwrap().as_deref() == Some(pod_id)
            })
            .await,
            "pod {pod_id} must register its session in the presence store"
        );
    }
    Target {
        client,
        session_id,
        received,
    }
}

/// Send a P2P signal to `target_session`, clearing any earlier error first so
/// the next `last_error` belongs to this send.
async fn signal(sender: &Clasp, target_session: &str, payload: &str) {
    sender.clear_error();
    sender
        .emit(&signal_address(target_session), payload)
        .await
        .expect("signal send failed");
}

/// Wait for the sender to be told `code` about `target_session`.
async fn expect_error(sender: &Clasp, code: u16, target_session: &str) {
    let got = eventually(|| async { sender.last_error().is_some_and(|e| e.code == code) }).await;
    let last = sender.last_error();
    assert!(
        got,
        "sender must receive error {code}, last error: {last:?}"
    );
    assert_eq!(
        last.and_then(|e| e.address),
        Some(signal_address(target_session)),
        "the error names the signal address"
    );
}

/// Subjects under the mailbox root that the bus forwarded, with their pods.
fn mailbox_forwards(cluster: &Cluster) -> Vec<(String, String)> {
    cluster
        .broker
        .forwarded()
        .into_iter()
        .filter(|(_, subject)| subject.starts_with("clasp-direct."))
        .collect()
}

/// Subjects in the address space that the bus forwarded for P2P signals.
fn signal_address_forwards(cluster: &Cluster) -> Vec<(String, String)> {
    cluster
        .broker
        .forwarded()
        .into_iter()
        .filter(|(_, subject)| subject.starts_with("clasp.clasp.p2p.signal"))
        .collect()
}

/// The code of the last error the server sent this client, if any.
fn error_code(client: &Clasp) -> Option<u16> {
    client.last_error().map(|e| e.code)
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => panic!("expected a string payload, got {other:?}"),
    }
}

// ============================================================================
// Mailbox
// ============================================================================

/// The mailbox subject is subscribed at serve time, before any client has
/// connected, and it is the pod's only bus interest until a client subscribes.
/// A session is registered as it is accepted. The heartbeat is set far in the
/// future here, so neither can be the heartbeat's doing.
#[tokio::test]
async fn mailbox_exists_before_any_connection_and_sessions_register_on_hello() {
    let never = Duration::from_secs(3600);
    let cluster = Cluster::start(&["A", "B", "C"], Wiring::direct(LONG_TTL, never)).await;

    for id in ["A", "B", "C"] {
        assert_eq!(
            cluster.broker.mailboxes(id),
            vec![pod_mailbox(id)],
            "pod {id} holds exactly its own mailbox"
        );
        assert_eq!(cluster.pod(id).router.session_count(), 0);
    }
    assert!(cluster.store().is_empty(), "no session, no presence entry");

    // `target_on` waits for the entry; only the HELLO path can create it.
    let target = target_on(&cluster, "B").await;
    assert_eq!(cluster.store().len(), 1);

    // And direct routing works with no heartbeat having run.
    let sender = connect(cluster.pod("A")).await;
    signal(&sender, &target.session_id, "offer").await;
    assert!(target.received.wait_for_count(1, DEADLINE).await);
    assert_eq!(
        cluster.broker.mailboxes("A"),
        vec![pod_mailbox("A")],
        "serving more connections does not subscribe the mailbox again"
    );
}

/// Several transports serving one router share one mailbox subscription.
#[tokio::test]
async fn serving_one_router_twice_subscribes_the_mailbox_once() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;
    let pod_a = cluster.pod("A");

    // A second listener on the same router.
    let second = clasp_test_utils::TestRouter::start_with_shared_router(pod_a.router.clone()).await;

    assert_eq!(
        cluster.broker.subscribe_calls("A", &pod_mailbox("A")),
        1,
        "the mailbox is subscribed exactly once"
    );

    // A session on the second listener is reachable like any other.
    let client = Clasp::builder(&second.url())
        .reconnect(false)
        .connect()
        .await
        .expect("connect to the second listener failed");
    let session = session_id(&client);
    let received = ValueCollector::new();
    client
        .subscribe(&signal_address(&session), received.callback_ref())
        .await
        .unwrap();
    let sender = connect(cluster.pod("B")).await;
    assert!(
        eventually(|| async {
            cluster.store().find_pod(&session).await.unwrap().as_deref() == Some("A")
        })
        .await
    );
    signal(&sender, &session, "offer").await;
    assert!(received.wait_for_count(1, DEADLINE).await);
}

// ============================================================================
// a. Cross-pod delivery
// ============================================================================

/// A signal from a client on pod A reaches its target on pod B through B's
/// mailbox and nothing else: no other pod is sent anything, and the signal
/// never appears in the address subject space.
#[tokio::test]
async fn signal_reaches_a_target_on_another_pod_through_its_mailbox_only() {
    let cluster = Cluster::start(&["A", "B", "C"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;

    let target = target_on(&cluster, "B").await;

    // A bystander on C subscribed to everything gives C bus interest in the
    // whole address space. If the signal were published under its address, C
    // would be forwarded a copy.
    let bystander = connect(cluster.pod("C")).await;
    let overheard = ValueCollector::new();
    bystander
        .subscribe("/**", overheard.callback_ref())
        .await
        .expect("bystander subscribe failed");
    assert!(
        eventually(|| async { !cluster.broker.interests("C").is_empty() }).await,
        "C must register its wildcard interest"
    );

    let sender = connect(cluster.pod("A")).await;
    signal(&sender, &target.session_id, "offer").await;

    assert!(
        target.received.wait_for_count(1, DEADLINE).await,
        "the target on pod B must receive the signal sent on pod A"
    );
    let (address, value) = target.received.last_value().unwrap();
    assert_eq!(address, signal_address(&target.session_id));
    assert_eq!(text(&value), "offer");

    tokio::time::sleep(SETTLE).await;

    assert_eq!(target.received.count(), 1, "delivered exactly once");
    assert_eq!(
        mailbox_forwards(&cluster),
        vec![("B".to_string(), pod_mailbox("B"))],
        "one envelope, to B's mailbox"
    );
    assert!(
        signal_address_forwards(&cluster).is_empty(),
        "the signal must not travel under its address: {:?}",
        signal_address_forwards(&cluster)
    );
    assert!(
        cluster.broker.forwarded_to("C").is_empty(),
        "pod C must be sent nothing: {:?}",
        cluster.broker.forwarded_to("C")
    );
    assert_eq!(overheard.count(), 0, "the bystander on C hears nothing");
    assert_eq!(
        error_code(&sender),
        None,
        "a delivered signal is not an error"
    );
    assert_eq!(cluster.pod("B").router.direct_delivery_misses(), 0);
    drop(target.client);
}

/// A second signal, and a signal in the other direction, both arrive. The
/// path is not a one-shot.
#[tokio::test]
async fn signals_flow_both_ways_and_repeatedly() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;

    let on_a = target_on(&cluster, "A").await;
    let on_b = target_on(&cluster, "B").await;

    for n in 1..=3u32 {
        signal(&on_a.client, &on_b.session_id, &format!("to-b-{n}")).await;
        assert!(on_b.received.wait_for_count(n, DEADLINE).await);
        signal(&on_b.client, &on_a.session_id, &format!("to-a-{n}")).await;
        assert!(on_a.received.wait_for_count(n, DEADLINE).await);
    }

    let to_b: Vec<String> = on_b.received.values().iter().map(|v| text(&v.1)).collect();
    assert_eq!(to_b, ["to-b-1", "to-b-2", "to-b-3"]);
    let to_a: Vec<String> = on_a.received.values().iter().map(|v| text(&v.1)).collect();
    assert_eq!(to_a, ["to-a-1", "to-a-2", "to-a-3"]);
}

/// A target on the sender's own pod is reached directly, with no presence
/// lookup result on the bus.
#[tokio::test]
async fn local_target_is_delivered_without_the_bus() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;

    let target = target_on(&cluster, "A").await;
    let sender = connect(cluster.pod("A")).await;
    signal(&sender, &target.session_id, "local").await;

    assert!(target.received.wait_for_count(1, DEADLINE).await);
    assert!(
        mailbox_forwards(&cluster).is_empty(),
        "a local delivery publishes no envelope"
    );
}

// ============================================================================
// b. Unknown target
// ============================================================================

/// A target no pod has registered is still 404, and nothing is published.
#[tokio::test]
async fn unknown_target_is_404() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;
    let sender = connect(cluster.pod("A")).await;

    signal(&sender, "no-such-session", "offer").await;

    expect_error(&sender, 404, "no-such-session").await;
    assert!(mailbox_forwards(&cluster).is_empty());
}

/// An entry that points at the sender's own pod for a session that pod does
/// not hold is stale. The answer is 404, not a publish to its own mailbox.
#[tokio::test]
async fn entry_pointing_at_the_senders_own_pod_is_404() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;
    let sender = connect(cluster.pod("A")).await;
    cluster.store().register("ghost", "A").await.unwrap();

    signal(&sender, "ghost", "offer").await;

    expect_error(&sender, 404, "ghost").await;
    assert!(mailbox_forwards(&cluster).is_empty());
}

// ============================================================================
// c. Pod death
// ============================================================================

/// When a pod dies its entries stay until the TTL. A signal sent in that
/// window is forwarded to a mailbox nobody reads and is lost without an
/// error: delivery is at most once. Once the entry has expired the sender is
/// told 404 again.
#[tokio::test]
async fn dead_pod_loses_signals_silently_until_its_entries_expire() {
    let ttl = Duration::from_millis(1500);
    let mut cluster = Cluster::start(&["A", "B"], Wiring::direct(ttl, HEARTBEAT)).await;

    let target = target_on(&cluster, "B").await;
    let sender = connect(cluster.pod("A")).await;

    signal(&sender, &target.session_id, "before").await;
    assert!(
        target.received.wait_for_count(1, DEADLINE).await,
        "delivery works while pod B is alive"
    );

    cluster.pod_mut("B").kill();
    let killed_at = Instant::now();

    // Inside the TTL: the store still names B, so the signal is forwarded.
    signal(&sender, &target.session_id, "into-the-void").await;
    assert!(
        eventually(|| async { mailbox_forwards(&cluster).len() == 2 }).await,
        "the signal is still forwarded to the dead pod's mailbox"
    );
    assert_eq!(
        cluster.store().find_pod(&target.session_id).await.unwrap(),
        Some("B".to_string()),
        "the dead pod's entry outlives it until the TTL"
    );
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        error_code(&sender),
        None,
        "a signal lost to a dead pod is not reported"
    );
    assert_eq!(target.received.count(), 1, "and it is not delivered");

    // Past the TTL: nobody refreshed the entry, so it is gone.
    assert!(
        eventually(|| async {
            cluster
                .store()
                .find_pod(&target.session_id)
                .await
                .unwrap()
                .is_none()
        })
        .await,
        "the dead pod's entry must expire"
    );
    let expired_after = killed_at.elapsed();
    assert!(
        expired_after < ttl + Duration::from_secs(2),
        "the entry expired {expired_after:?} after the kill, TTL is {ttl:?}"
    );

    signal(&sender, &target.session_id, "after").await;
    expect_error(&sender, 404, &target.session_id).await;
    assert_eq!(mailbox_forwards(&cluster).len(), 2, "nothing more is sent");
}

// ============================================================================
// d. Graceful disconnect
// ============================================================================

/// A target that disconnects is unregistered at once, not at the TTL, and a
/// signal to it is 404.
#[tokio::test]
async fn disconnect_removes_the_presence_entry_promptly() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;

    let target = RawClient::connect(cluster.pod("B")).await;
    let target_session = target.session_id.clone();
    assert!(
        eventually(|| async {
            cluster
                .store()
                .find_pod(&target_session)
                .await
                .unwrap()
                .as_deref()
                == Some("B")
        })
        .await,
        "pod B must register the session"
    );
    let sender = connect(cluster.pod("A")).await;

    let closed_at = Instant::now();
    target.disconnect().await;

    assert!(
        eventually(|| async {
            cluster
                .store()
                .find_pod(&target_session)
                .await
                .unwrap()
                .is_none()
        })
        .await,
        "a disconnected session must be unregistered"
    );
    assert!(
        closed_at.elapsed() < LONG_TTL / 2,
        "removed by the unregister, not by expiry"
    );
    assert_eq!(cluster.store().len(), 1, "only the sender's entry is left");

    assert_eq!(cluster.pod("B").router.session_count(), 0);

    signal(&sender, &target_session, "late").await;
    expect_error(&sender, 404, &target_session).await;
    assert!(mailbox_forwards(&cluster).is_empty());
}

/// Stopping a router ends its sessions and unregisters every one of them.
#[tokio::test]
async fn router_stop_unregisters_its_sessions() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;

    let first = target_on(&cluster, "B").await;
    let second = target_on(&cluster, "B").await;
    let other = target_on(&cluster, "A").await;
    assert_eq!(cluster.store().len(), 3);

    cluster.pod("B").router.stop();

    assert!(
        eventually(|| async { cluster.store().len() == 1 }).await,
        "pod B's entries must be removed on shutdown, {} left",
        cluster.store().len()
    );
    assert_eq!(
        cluster.store().find_pod(&other.session_id).await.unwrap(),
        Some("A".to_string()),
        "pod A's entry is untouched"
    );
    drop((first.client, second.client));
}

// ============================================================================
// e. Stale presence and bad envelopes
// ============================================================================

/// An entry that points at pod B for a session B does not hold: B drops the
/// frame, counts a miss, and forwards nothing. Malformed envelopes are
/// dropped too, and the mailbox keeps working afterwards.
#[tokio::test]
async fn stale_entry_is_dropped_and_counted_by_the_owning_pod() {
    let cluster = Cluster::start(&["A", "B", "C"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;
    let pod_b = cluster.pod("B");
    let sender = connect(cluster.pod("A")).await;

    cluster.store().register("ghost", "B").await.unwrap();
    signal(&sender, "ghost", "offer").await;

    assert!(
        eventually(|| async { pod_b.router.direct_delivery_misses() == 1 }).await,
        "pod B must count the frame it could not deliver"
    );
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        error_code(&sender),
        None,
        "the sender is not told: delivery is at most once"
    );
    assert_eq!(
        cluster.broker.forwarded(),
        vec![("B".to_string(), pod_mailbox("B"))],
        "B must not forward the frame anywhere"
    );

    // Frames no router would produce: garbage, an empty payload, an unknown
    // version, a target cut short, and a valid envelope with no frame.
    let mailbox = pod_mailbox("B");
    let no_frame = DeliveryEnvelope {
        target_session: "ghost".to_string(),
        frame: Bytes::new(),
    };
    for payload in [
        Bytes::from_static(&[0xff, 0xff, 0xff, 0xff]),
        Bytes::new(),
        Bytes::from_static(&[9, 0, 1, b'x']),
        Bytes::from_static(&[1, 0, 200, b'x']),
        no_frame.encode(),
    ] {
        cluster.broker.inject("A", &mailbox, payload);
    }

    // The mailbox still delivers after all of that, which also shows the
    // inbound task survived. The frames above were queued ahead of this one.
    let target = target_on(&cluster, "B").await;
    signal(&sender, &target.session_id, "still-works").await;
    assert!(
        target.received.wait_for_count(1, DEADLINE).await,
        "the mailbox must keep delivering after bad frames"
    );
    assert_eq!(
        pod_b.router.direct_delivery_misses(),
        1,
        "a malformed envelope is not a miss"
    );
    assert_eq!(pod_b.router.session_count(), 1);
}

// ============================================================================
// f. Heartbeat
// ============================================================================

/// The heartbeat keeps a connected session findable well past the TTL, and
/// re-creates an entry that was removed from the store.
#[tokio::test]
async fn heartbeat_keeps_a_session_findable_and_recreates_a_lost_entry() {
    let ttl = Duration::from_millis(500);
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(ttl, HEARTBEAT)).await;

    let target = target_on(&cluster, "A").await;
    let store = cluster.store();

    // Three TTLs with no traffic from the client. Without the heartbeat the
    // entry would be gone after the first.
    let watch_until = Instant::now() + ttl * 3;
    while Instant::now() < watch_until {
        assert_eq!(
            store.find_pod(&target.session_id).await.unwrap(),
            Some("A".to_string()),
            "the entry must stay alive while the session is connected"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert!(
        store.expire_now(&target.session_id),
        "the entry was live before it was removed"
    );
    assert!(
        eventually(|| async {
            store.find_pod(&target.session_id).await.unwrap().as_deref() == Some("A")
        })
        .await,
        "the next heartbeat must re-create the entry"
    );
    assert_eq!(cluster.pod("A").router.session_count(), 1);
}

/// A store that fails does not end the heartbeat or drop a session. When the
/// store comes back, the entries come back.
#[tokio::test]
async fn heartbeat_survives_store_errors() {
    let ttl = Duration::from_millis(400);
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(ttl, HEARTBEAT)).await;
    let pod_a = cluster.pod("A");

    let target = target_on(&cluster, "A").await;
    let store = cluster.store();

    pod_a.presence.as_ref().unwrap().cut();
    assert!(
        eventually(|| async { store.find_pod(&target.session_id).await.unwrap().is_none() }).await,
        "with the store unreachable the entry expires"
    );
    assert_eq!(
        pod_a.router.session_count(),
        1,
        "a presence failure must not drop the session"
    );
    assert!(target.client.is_connected());

    pod_a.presence.as_ref().unwrap().restore();
    assert!(
        eventually(|| async {
            store.find_pod(&target.session_id).await.unwrap().as_deref() == Some("A")
        })
        .await,
        "the heartbeat must still be running and restore the entry"
    );
}

/// A session accepted while the store is unreachable works locally, and the
/// heartbeat registers it once the store is back.
#[tokio::test]
async fn failed_register_is_repaired_by_the_heartbeat() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;
    let pod_b = cluster.pod("B");
    let store = cluster.store();

    pod_b.presence.as_ref().unwrap().cut();
    let client = connect(pod_b).await;
    let session = session_id(&client);
    assert_eq!(pod_b.router.session_count(), 1, "the session is accepted");
    assert_eq!(store.find_pod(&session).await.unwrap(), None);

    pod_b.presence.as_ref().unwrap().restore();
    assert!(
        eventually(|| async { store.find_pod(&session).await.unwrap().as_deref() == Some("B") })
            .await,
        "the heartbeat must create the entry the register could not"
    );
}

// ============================================================================
// g. Lost ownership
// ============================================================================

/// A session the store says another pod owns is evicted on the next
/// heartbeat. The other pod's entry is left in place.
#[tokio::test]
async fn session_owned_by_another_pod_is_evicted_on_the_next_heartbeat() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;
    let pod_a = cluster.pod("A");
    let store = cluster.store();

    let kept = target_on(&cluster, "A").await;
    let lost = target_on(&cluster, "A").await;
    assert_eq!(pod_a.router.session_count(), 2);

    // Newest registration wins: another pod claims the session.
    assert_eq!(
        store.register(&lost.session_id, "elsewhere").await.unwrap(),
        Some("A".to_string())
    );

    assert!(
        eventually(|| async { pod_a.router.session_count() == 1 }).await,
        "pod A must evict the session it no longer owns"
    );
    assert!(
        eventually(|| async { !lost.client.is_connected() }).await,
        "the evicted client is disconnected"
    );
    assert_eq!(
        error_code(&lost.client),
        Some(501),
        "the client is told why"
    );
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        store.find_pod(&lost.session_id).await.unwrap(),
        Some("elsewhere".to_string()),
        "the new owner's entry must survive the eviction"
    );
    assert_eq!(
        store.find_pod(&kept.session_id).await.unwrap(),
        Some("A".to_string()),
        "the other session is unaffected"
    );
    assert!(kept.client.is_connected());
    assert_eq!(pod_a.router.session_count(), 1);
}

// ============================================================================
// h. Announce
// ============================================================================

/// A P2P announce published on pod A reaches announce subscribers on every
/// pod exactly once, and is not echoed to the announcer.
#[tokio::test]
async fn announce_reaches_subscribers_on_other_pods_exactly_once() {
    let cluster = Cluster::start(&["A", "B", "C"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;

    let mut listeners = Vec::new();
    for id in ["A", "B", "C"] {
        let client = connect(cluster.pod(id)).await;
        let heard = ValueCollector::new();
        client
            .subscribe("/clasp/p2p/announce", heard.callback_ref())
            .await
            .expect("announce subscribe failed");
        listeners.push((id, client, heard));
    }
    for id in ["B", "C"] {
        assert!(
            eventually(|| async { !cluster.broker.interests(id).is_empty() }).await,
            "pod {id} must register its announce interest"
        );
    }

    let announcer = connect(cluster.pod("A")).await;
    let own = ValueCollector::new();
    announcer
        .subscribe("/clasp/p2p/announce", own.callback_ref())
        .await
        .expect("announcer subscribe failed");
    let announcer_id = session_id(&announcer);
    announcer
        .emit("/clasp/p2p/announce", announcer_id.as_str())
        .await
        .expect("announce failed");

    for (id, _, heard) in &listeners {
        assert!(
            heard.wait_for_count(1, DEADLINE).await,
            "the listener on pod {id} must hear the announce"
        );
    }
    tokio::time::sleep(SETTLE).await;
    for (id, _, heard) in &listeners {
        assert_eq!(heard.count(), 1, "pod {id} hears it exactly once");
        assert_eq!(text(&heard.last_value().unwrap().1), announcer_id);
    }
    assert_eq!(own.count(), 0, "the announcer does not hear itself");
    assert!(
        mailbox_forwards(&cluster).is_empty(),
        "an announce is a broadcast, not a direct delivery"
    );
}

/// The announce is what makes a session on another pod reachable: a peer
/// learns the id from it and signals back.
#[tokio::test]
async fn peer_learns_a_session_from_an_announce_and_signals_it() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;

    let peer = connect(cluster.pod("B")).await;
    let heard = ValueCollector::new();
    peer.subscribe("/clasp/p2p/announce", heard.callback_ref())
        .await
        .expect("announce subscribe failed");
    assert!(eventually(|| async { !cluster.broker.interests("B").is_empty() }).await);

    let announcer = target_on(&cluster, "A").await;
    announcer
        .client
        .emit("/clasp/p2p/announce", announcer.session_id.as_str())
        .await
        .expect("announce failed");

    assert!(heard.wait_for_count(1, DEADLINE).await);
    let learned = text(&heard.last_value().unwrap().1);
    signal(&peer, &learned, "hello-back").await;

    assert!(
        announcer.received.wait_for_count(1, DEADLINE).await,
        "the announcer must receive the signal sent to the id it announced"
    );
    assert_eq!(
        text(&announcer.received.last_value().unwrap().1),
        "hello-back"
    );
}

// ============================================================================
// i. No eavesdropping
// ============================================================================

/// A client on pod B subscribed to `/clasp/p2p/signal/**` and to `/**`
/// receives nothing when A signals a target on C, and pod B is not even
/// forwarded the frame.
#[tokio::test]
async fn wildcard_subscribers_on_a_third_pod_cannot_observe_a_signal() {
    no_eavesdropping(false).await;
}

/// The same, with the signal sent inside a BUNDLE. A bundled PUBLISH must
/// take the signal route too, not the ordinary address route that every
/// interested pod receives.
#[tokio::test]
async fn wildcard_subscribers_cannot_observe_a_bundled_signal() {
    no_eavesdropping(true).await;
}

async fn no_eavesdropping(bundled: bool) {
    let cluster = Cluster::start(&["A", "B", "C"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;

    let eavesdropper = connect(cluster.pod("B")).await;
    let overheard = ValueCollector::new();
    eavesdropper
        .subscribe("/clasp/p2p/signal/**", overheard.callback_ref())
        .await
        .expect("eavesdropper subscribe failed");
    eavesdropper
        .subscribe("/**", overheard.callback_ref())
        .await
        .expect("eavesdropper subscribe failed");
    // At least one subject for each pattern.
    assert!(
        eventually(|| async { cluster.broker.interests("B").len() >= 2 }).await,
        "B must register interest for both patterns: {:?}",
        cluster.broker.interests("B")
    );

    // The same pair of subscriptions on the sender's own pod, where no bus
    // is involved at all.
    let local_eavesdropper = connect(cluster.pod("A")).await;
    let overheard_locally = ValueCollector::new();
    local_eavesdropper
        .subscribe("/clasp/p2p/signal/**", overheard_locally.callback_ref())
        .await
        .expect("local eavesdropper subscribe failed");
    local_eavesdropper
        .subscribe("/**", overheard_locally.callback_ref())
        .await
        .expect("local eavesdropper subscribe failed");

    let target = target_on(&cluster, "C").await;
    let sender = connect(cluster.pod("A")).await;
    if bundled {
        sender
            .bundle(vec![Message::Publish(PublishMessage {
                address: signal_address(&target.session_id),
                signal: Some(SignalType::Event),
                value: None,
                payload: Some(Value::String("secret".into())),
                samples: None,
                rate: None,
                id: None,
                phase: None,
                timestamp: None,
                timeline: None,
            })])
            .await
            .expect("bundle send failed");
    } else {
        signal(&sender, &target.session_id, "secret").await;
    }

    assert!(
        target.received.wait_for_count(1, DEADLINE).await,
        "the target on pod C must receive the signal"
    );
    tokio::time::sleep(SETTLE).await;

    assert_eq!(
        overheard.count(),
        0,
        "the eavesdropper on pod B must receive nothing: {:?}",
        overheard.values()
    );
    assert_eq!(
        overheard_locally.count(),
        0,
        "the eavesdropper on the sender's pod must receive nothing: {:?}",
        overheard_locally.values()
    );
    assert!(
        cluster.broker.forwarded_to("B").is_empty(),
        "pod B must not be forwarded the frame: {:?}",
        cluster.broker.forwarded_to("B")
    );
    assert_eq!(
        cluster.broker.forwarded(),
        vec![("C".to_string(), pod_mailbox("C"))],
        "the only thing on the bus is the envelope to C's mailbox"
    );
}

// ============================================================================
// j. Inactive configurations
// ============================================================================

/// A cross-pod bus with no presence store: each pod subscribes its mailbox,
/// named by its pod token, and gives its sessions ids that end in that token,
/// so a signal reaches a session on another pod with no store at all. A
/// target with no token, or with this pod's token but gone, is 404.
#[tokio::test]
async fn bus_without_presence_routes_by_the_token_in_the_session_id() {
    let cluster = Cluster::start(&["A", "B"], Wiring::bus_only()).await;
    assert!(cluster.store.is_none());
    for id in ["A", "B"] {
        assert!(
            eventually(|| async { cluster.broker.mailboxes(id) == vec![pod_mailbox(id)] }).await,
            "pod {id} holds its own mailbox: {:?}",
            cluster.broker.mailboxes(id)
        );
        assert_eq!(
            cluster.broker.interest_count(id),
            0,
            "pod {id} must register no address interest of its own"
        );
    }

    let target = target_on(&cluster, "B").await;
    assert_eq!(
        clasp_bus::session_pod_token(&target.session_id),
        Some(clasp_bus::pod_token("B").as_str()),
        "the session id names its pod: {}",
        target.session_id
    );
    let sender = connect(cluster.pod("A")).await;
    signal(&sender, &target.session_id, "offer").await;
    assert!(target.received.wait_for_count(1, DEADLINE).await);
    assert_eq!(
        mailbox_forwards(&cluster),
        vec![("B".to_string(), pod_mailbox("B"))]
    );

    signal(&sender, "no-such-session", "offer").await;
    expect_error(&sender, 404, "no-such-session").await;
    let gone_here = format!("x.{}", clasp_bus::pod_token("A"));
    signal(&sender, &gone_here, "offer").await;
    expect_error(&sender, 404, &gone_here).await;
    assert_eq!(mailbox_forwards(&cluster).len(), 1, "nothing more sent");
}

/// A presence store with the default in-process bus: sessions are recorded,
/// but there is nothing to route on, so the signal is 404.
#[tokio::test]
async fn presence_without_a_bus_does_no_direct_routing() {
    let cluster = Cluster::start(&["A", "B"], Wiring::presence_only(LONG_TTL, HEARTBEAT)).await;

    // `target_on` waits for the entry, so the session is known to the store.
    let target = target_on(&cluster, "B").await;
    let sender = connect(cluster.pod("A")).await;
    signal(&sender, &target.session_id, "offer").await;

    expect_error(&sender, 404, &target.session_id).await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(target.received.count(), 0);
    assert!(cluster.broker.forwarded().is_empty());
    assert_eq!(cluster.pod("B").router.direct_delivery_misses(), 0);
}

/// The default router, with neither: a signal to a session it does not hold
/// is 404 and a signal to one it holds is delivered.
#[tokio::test]
async fn default_router_is_unchanged() {
    let cluster = Cluster::start(
        &["A"],
        Wiring {
            bus: false,
            presence: None,
            max_bus_subjects: 0,
            state_sync: true,
        },
    )
    .await;

    let target = target_on(&cluster, "A").await;
    let sender = connect(cluster.pod("A")).await;

    signal(&sender, &target.session_id, "local").await;
    assert!(target.received.wait_for_count(1, DEADLINE).await);

    signal(&sender, "no-such-session", "offer").await;
    expect_error(&sender, 404, "no-such-session").await;
    assert_eq!(cluster.pod("A").router.direct_delivery_misses(), 0);
}

// ============================================================================
// Store failure on the sender side
// ============================================================================

/// If the presence lookup fails the sender is told 501, not 404: the target
/// may well exist. Once the store answers again the signal goes through.
#[tokio::test]
async fn failed_presence_lookup_is_501_not_404() {
    let cluster = Cluster::start(&["A", "B"], Wiring::direct(LONG_TTL, HEARTBEAT)).await;
    let pod_a = cluster.pod("A");

    let target = target_on(&cluster, "B").await;
    let sender = connect(pod_a).await;

    pod_a.presence.as_ref().unwrap().cut();
    signal(&sender, &target.session_id, "lost").await;
    expect_error(&sender, 501, &target.session_id).await;
    assert!(mailbox_forwards(&cluster).is_empty());

    pod_a.presence.as_ref().unwrap().restore();
    signal(&sender, &target.session_id, "found").await;
    assert!(target.received.wait_for_count(1, DEADLINE).await);
    assert_eq!(text(&target.received.last_value().unwrap().1), "found");
    assert_eq!(error_code(&sender), None);
}
