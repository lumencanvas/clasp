//! A publisher's messages reach every subscriber in the order it sent
//! them, however many subscribers there are.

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

    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10)
        && seen
            .iter()
            .any(|s| s.lock().unwrap().len() < EVENTS as usize)
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for (n, log) in seen.iter().enumerate() {
        let log = log.lock().unwrap();
        assert_eq!(log.len(), EVENTS as usize, "subscriber {n} missed events");
        let swapped = log.windows(2).filter(|w| w[1] < w[0]).count();
        assert_eq!(
            swapped, 0,
            "subscriber {n} saw {swapped} events out of order"
        );
    }
}
