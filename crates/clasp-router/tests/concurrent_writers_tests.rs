//! Clients writing the same param at the same time: every subscriber gets
//! the writes in the order the router applied them, so it ends on the
//! value the router holds.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use clasp_client::Clasp;
use clasp_core::{codec, HelloMessage, Message, SubscribeMessage};
use clasp_test_utils::TestRouter;
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};

const SUBSCRIBERS: usize = 12;
const WRITERS: usize = 4;
const WRITES: i64 = 1500;

/// A subscriber without the client library, so it sees each SET's
/// revision. Returns the revisions of `address` in arrival order.
async fn subscriber(url: String, ready: tokio::sync::mpsc::Sender<()>) -> Arc<Mutex<Vec<u64>>> {
    let (sender, mut receiver) = WebSocketTransport::connect(&url).await.unwrap();
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: "raw".to_string(),
        features: vec!["param".to_string()],
        capabilities: None,
        token: None,
    });
    sender.send(codec::encode(&hello).unwrap()).await.unwrap();
    let subscribe = Message::Subscribe(SubscribeMessage {
        id: 1,
        pattern: "/race/**".to_string(),
        types: vec![],
        options: None,
    });
    sender
        .send(codec::encode(&subscribe).unwrap())
        .await
        .unwrap();
    sender
        .send(codec::encode(&Message::Ping).unwrap())
        .await
        .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        let _keep = sender;
        let mut ready = Some(ready);
        while let Some(event) = receiver.recv().await {
            let TransportEvent::Data(data) = event else {
                continue;
            };
            match codec::decode(&data).unwrap().0 {
                // The PONG comes after the subscription is in place.
                Message::Pong => {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(()).await;
                    }
                }
                Message::Set(set) if set.address == "/race/x" => {
                    log.lock().unwrap().push(set.revision.unwrap());
                }
                _ => {}
            }
        }
    });
    seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_writers_reach_every_subscriber_in_revision_order() {
    let router = TestRouter::start().await;
    let (ready_tx, mut ready_rx) = tokio::sync::mpsc::channel(SUBSCRIBERS);
    let mut logs = Vec::new();
    for _ in 0..SUBSCRIBERS {
        logs.push(subscriber(router.url(), ready_tx.clone()).await);
    }
    for _ in 0..SUBSCRIBERS {
        ready_rx.recv().await.unwrap();
    }

    let mut writers = Vec::new();
    for w in 0..WRITERS {
        let client = Clasp::connect_to(&router.url()).await.unwrap();
        writers.push(tokio::spawn(async move {
            for i in 0..WRITES {
                client
                    .set("/race/x", i * WRITERS as i64 + w as i64)
                    .await
                    .unwrap();
            }
            client
        }));
    }
    let mut clients = Vec::new();
    for w in writers {
        clients.push(w.await.unwrap());
    }

    // Wait until nothing more arrives. A subscriber may get fewer than
    // every write: a full queue coalesces a param to its latest value.
    let count = || logs.iter().map(|l| l.lock().unwrap().len()).sum::<usize>();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut last = usize::MAX;
    while tokio::time::Instant::now() < deadline && count() != last {
        last = count();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    // Every write bumps the revision by one, from 1, so the router ends on
    // the revision of the last of them.
    let last_write = (WRITERS as u64) * (WRITES as u64);
    for (n, log) in logs.iter().enumerate() {
        let log = log.lock().unwrap();
        let swapped = log.windows(2).filter(|w| w[1] <= w[0]).count();
        assert_eq!(
            swapped, 0,
            "subscriber {n} got {swapped} writes out of revision order"
        );
        assert_eq!(
            log.last().copied(),
            Some(last_write),
            "subscriber {n} did not end on the last write ({} received)",
            log.len()
        );
    }
}
