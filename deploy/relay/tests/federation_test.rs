//! A federation leaf relay takes the hub's writes to its namespaces.

#![cfg(all(unix, feature = "federation"))]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use common::RelayProcess;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(10);

async fn connect(relay: &RelayProcess) -> Clasp {
    Clasp::builder(&relay.url())
        .name("federation-test")
        .reconnect(false)
        .connect()
        .await
        .expect("connect")
}

/// Wait until `seen` holds `value`.
async fn saw(seen: &Arc<Mutex<Vec<Value>>>, value: &Value) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if seen.lock().unwrap().contains(value) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// Every write on the hub reaches the leaf, not only the first to each
/// param: the hub's revisions are its own, so the leaf must not check them
/// against its copy's.
#[tokio::test(flavor = "multi_thread")]
async fn every_hub_write_to_a_param_reaches_the_leaf() {
    let hub = RelayProcess::start(&[]);
    let hub_url = hub.url();
    let leaf = RelayProcess::start(&[
        "--federation-hub",
        &hub_url,
        "--federation-id",
        "leaf-1",
        "--federation-namespace",
        "/site/**",
    ]);

    let reader = connect(&leaf).await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    reader
        .subscribe("/site/level", move |value, _| {
            sink.lock().unwrap().push(value)
        })
        .await
        .expect("subscribe");

    let writer = connect(&hub).await;
    for value in 1..=3 {
        let value = Value::Int(value);
        // The leaf links to the hub in the background: write until the
        // first value gets through, then once each.
        let deadline = Instant::now() + WAIT;
        loop {
            writer.set("/site/level", value.clone()).await.expect("set");
            if saw(&seen, &value).await || Instant::now() > deadline {
                break;
            }
        }
        assert!(
            seen.lock().unwrap().contains(&value),
            "the leaf never got {value:?}; it got {:?}",
            seen.lock().unwrap()
        );
    }
}
