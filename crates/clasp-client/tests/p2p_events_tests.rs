//! P2P events between two clients over a real WebRTC link on this machine.
#![cfg(feature = "p2p")]

use bytes::Bytes;
use clasp_client::{Clasp, P2PEvent, RoutingMode, SendResult};
use clasp_core::P2PConfig;
use clasp_test_utils::TestRouter;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;

/// A P2P client whose events are recorded. No ICE servers: host
/// candidates are enough on one machine, and the test needs no network.
async fn peer(url: &str, name: &str) -> (Clasp, Arc<Mutex<Vec<P2PEvent>>>) {
    let config = P2PConfig {
        ice_servers: vec![],
        ..P2PConfig::default()
    };
    let client = Clasp::builder(url)
        .name(name)
        .p2p_config(config)
        .connect()
        .await
        .unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    client.on_p2p_event(move |event| sink.lock().push(event));
    (client, events)
}

fn connected_to(events: &Mutex<Vec<P2PEvent>>, peer: &str) -> usize {
    events
        .lock()
        .iter()
        .filter(|e| matches!(e, P2PEvent::Connected { peer_session_id } if peer_session_id == peer))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_side_is_told_once_that_the_link_is_up() {
    let router = TestRouter::start().await;
    let (a, a_events) = peer(&router.url(), "a").await;
    let (b, b_events) = peer(&router.url(), "b").await;
    let a_id = a.session_id().unwrap();
    let b_id = b.session_id().unwrap();

    a.connect_to_peer(&b_id).await.unwrap();

    let up = tokio::time::timeout(Duration::from_secs(15), async {
        while connected_to(&a_events, &b_id) == 0 || connected_to(&b_events, &a_id) == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(up.is_ok(), "the P2P link did not come up");
    assert!(a.is_peer_connected(&b_id) && b.is_peer_connected(&a_id));

    // Each side also hears from the other that the link is up; that must
    // not count as a second connection.
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(
        connected_to(&a_events, &b_id),
        1,
        "a: {:?}",
        a_events.lock()
    );
    assert_eq!(
        connected_to(&b_events, &a_id),
        1,
        "b: {:?}",
        b_events.lock()
    );

    a.close().await;
    b.close().await;
}

/// The data `events` got from `peer`, with whether each came reliably.
fn data_from(events: &Mutex<Vec<P2PEvent>>, peer: &str) -> Vec<(Bytes, bool)> {
    events
        .lock()
        .iter()
        .filter_map(|e| match e {
            P2PEvent::Data {
                peer_session_id,
                data,
                reliable,
            } if peer_session_id == peer => Some((data.clone(), *reliable)),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn data_without_a_link_goes_through_the_router() {
    let router = TestRouter::start().await;
    let (a, _) = peer(&router.url(), "a").await;
    let (b, b_events) = peer(&router.url(), "b").await;
    let a_id = a.session_id().unwrap();
    let b_id = b.session_id().unwrap();

    // No link: PreferP2P falls back to the router.
    let sent = a.send_p2p(&b_id, Bytes::from_static(b"one"), false).await;
    assert!(matches!(sent, Ok(SendResult::Relay)), "{sent:?}");

    // ServerOnly never tries a link.
    a.set_p2p_routing_mode(RoutingMode::ServerOnly);
    let sent = a.send_p2p(&b_id, Bytes::from_static(b"two"), true).await;
    assert!(matches!(sent, Ok(SendResult::Relay)), "{sent:?}");

    let arrived = tokio::time::timeout(Duration::from_secs(5), async {
        while data_from(&b_events, &a_id).len() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(arrived.is_ok(), "b got {:?}", b_events.lock());
    // Through the router, data is delivered in order, as on a reliable
    // channel.
    assert_eq!(
        data_from(&b_events, &a_id),
        vec![
            (Bytes::from_static(b"one"), true),
            (Bytes::from_static(b"two"), true)
        ]
    );

    // P2POnly refuses without a link.
    a.set_p2p_routing_mode(RoutingMode::P2POnly);
    assert!(a
        .send_p2p(&b_id, Bytes::from_static(b"three"), true)
        .await
        .is_err());

    a.close().await;
    b.close().await;
}
