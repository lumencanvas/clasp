//! A publisher's messages reach every subscriber in the order it sent
//! them, however many subscribers there are. Events a full queue drops
//! (by design) are left out of the order, not counted against it.

use clasp_client::Clasp;
use clasp_core::Value;
use clasp_test_utils::TestRouter;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SUBSCRIBERS: usize = 16;
const EVENTS: i64 = 3000;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn events_reach_many_subscribers_in_the_order_they_were_sent() {
    let router = TestRouter::start().await;
    let seen: Vec<Arc<Mutex<Vec<i64>>>> = (0..SUBSCRIBERS)
        .map(|_| Arc::new(Mutex::new(Vec::new())))
        .collect();
    let mut subscribers = Vec::new();
    for log in &seen {
        let client = Clasp::connect_to(&router.url()).await.unwrap();
        let log = Arc::clone(log);
        client
            .subscribe("/order/**", move |value, _| {
                if let Value::Int(i) = value {
                    log.lock().unwrap().push(i);
                }
            })
            .await
            .unwrap();
        subscribers.push(client);
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Bursts of 100 with a pause between them: enough to reorder messages
    // that are fanned out concurrently, but within what each subscriber's
    // queue holds, since a full queue drops events by design.
    let publisher = Clasp::connect_to(&router.url()).await.unwrap();
    for i in 0..EVENTS {
        publisher.emit("/order/e", Value::Int(i)).await.unwrap();
        if i % 100 == 99 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    // A full queue drops the newest events, which a machine busy with other
    // tests can cause; what arrives must still be in order. Wait until every
    // subscriber has them all or none has had a new one for a second.
    let counts = || -> Vec<usize> { seen.iter().map(|s| s.lock().unwrap().len()).collect() };
    let start = Instant::now();
    let (mut last, mut progressed) = (counts(), Instant::now());
    while start.elapsed() < Duration::from_secs(10)
        && progressed.elapsed() < Duration::from_secs(1)
        && last.iter().any(|&n| n < EVENTS as usize)
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let now = counts();
        if now != last {
            (last, progressed) = (now, Instant::now());
        }
    }
    for (n, log) in seen.iter().enumerate() {
        let log = log.lock().unwrap();
        assert!(
            log.len() >= EVENTS as usize / 2,
            "subscriber {n} got only {} of {EVENTS} events",
            log.len()
        );
        let unordered = log.windows(2).filter(|w| w[1] <= w[0]).count();
        assert_eq!(
            unordered, 0,
            "subscriber {n} saw {unordered} events out of order or twice"
        );
    }
}
