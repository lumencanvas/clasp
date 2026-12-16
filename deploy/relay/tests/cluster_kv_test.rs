//! Relays keeping their params in NATS JetStream key-value buckets
//! (`--state-backend kv`).
//!
//! Ignored by default and gated on `TEST_NATS_URL`; needs NATS 2.11 or later
//! with JetStream. To run:
//!
//! ```bash
//! nats-server -js
//! TEST_NATS_URL=nats://127.0.0.1:4222 \
//!     cargo test --features nats --test cluster_kv_test -- --ignored --nocapture
//! ```
//!
//! The buckets are the default ones, shared with any other run on the same
//! server, so the test writes under a namespace of its own. To run it as
//! the `relay` user of `config/nats-cluster.conf`, which checks the shipped
//! permissions, also set `TEST_NATS_USER` and `TEST_NATS_PASSWORD`.

#![cfg(all(unix, feature = "nats"))]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use common::RelayProcess;
use std::time::Duration;

async fn connect(relay: &RelayProcess, name: &str) -> Clasp {
    Clasp::builder(&relay.url())
        .name(name)
        .reconnect(false)
        .connect()
        .await
        .unwrap_or_else(|e| panic!("{name} failed to connect: {e}"))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_value_set_on_one_relay_is_read_on_another_and_outlives_it() {
    let Ok(nats_url) = std::env::var("TEST_NATS_URL") else {
        eprintln!("TEST_NATS_URL not set, skipping");
        return;
    };
    let mut args = vec!["--nats-url", nats_url.as_str(), "--state-backend", "kv"];
    let user = std::env::var("TEST_NATS_USER").ok();
    let password = std::env::var("TEST_NATS_PASSWORD").ok();
    if let (Some(user), Some(password)) = (&user, &password) {
        args.extend(["--nats-user", user, "--nats-password", password]);
    }
    let ns = format!("/kvrelay{}", std::process::id());
    let x = format!("{ns}/x");

    let relay1 = RelayProcess::start(&args);
    assert!(
        relay1.log().contains("NATS key-value buckets"),
        "log:\n{}",
        relay1.log()
    );
    let writer = connect(&relay1, "writer-on-1").await;
    writer.set(&x, Value::Int(42)).await.expect("set");

    // A relay started after the write, with no interest in the address,
    // answers it from the buckets once the write-back has run.
    let relay2 = RelayProcess::start(&args);
    let reader = connect(&relay2, "reader-on-2").await;
    let mut got = None;
    for _ in 0..50 {
        if let Ok(value) = reader.get(&x).await {
            got = Some(value);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        got,
        Some(Value::Int(42)),
        "relay1:\n{}\nrelay2:\n{}",
        relay1.log(),
        relay2.log()
    );

    // The value outlives the relay that wrote it.
    drop(writer);
    drop(relay1);
    writer_gone_then_update(&relay2, &x).await;
}

/// With the writing relay gone, a new write on the other relay wins and is
/// read back.
async fn writer_gone_then_update(relay: &RelayProcess, x: &str) {
    let client = connect(relay, "second-writer").await;
    client.set(x, Value::Int(43)).await.expect("set");
    let other = connect(relay, "second-reader").await;
    assert_eq!(other.get(x).await.expect("get"), Value::Int(43));
}
