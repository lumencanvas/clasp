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

/// The relay arguments for kv mode on `TEST_NATS_URL`, as the `relay`
/// user if `TEST_NATS_USER` and `TEST_NATS_PASSWORD` are set. `None`
/// without `TEST_NATS_URL`.
fn kv_args() -> Option<Vec<String>> {
    let nats_url = std::env::var("TEST_NATS_URL").ok()?;
    let mut args: Vec<String> = ["--nats-url", &nats_url, "--state-backend", "kv"]
        .map(String::from)
        .to_vec();
    if let (Ok(user), Ok(password)) = (
        std::env::var("TEST_NATS_USER"),
        std::env::var("TEST_NATS_PASSWORD"),
    ) {
        args.extend([
            "--nats-user".into(),
            user,
            "--nats-password".into(),
            password,
        ]);
    }
    Some(args)
}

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
    let Some(args) = kv_args() else {
        eprintln!("TEST_NATS_URL not set, skipping");
        return;
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let ns = format!("/kvrelay{}", std::process::id());
    let x = format!("{ns}/x");

    let relay1 = RelayProcess::start(&args);
    assert!(
        relay1
            .log_with("NATS key-value buckets")
            .contains("NATS key-value buckets"),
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

/// A value set just before the relay is stopped reaches the buckets: the
/// relay waits for the write-back's last flush before it exits, even with
/// no session left to drain.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_value_set_just_before_shutdown_reaches_the_buckets() {
    let Some(args) = kv_args() else {
        eprintln!("TEST_NATS_URL not set, skipping");
        return;
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let x = format!("/kvstop{}/x", std::process::id());

    let mut relay1 = RelayProcess::start(&args);
    let writer = connect(&relay1, "writer").await;
    writer.set(&x, Value::Int(7)).await.expect("set");
    // The GET answers after the SET was handled, and long before the next
    // write-back flush.
    writer.get(&x).await.expect("get");
    writer.close().await;
    relay1.sigterm();
    relay1
        .wait_for_exit(Duration::from_secs(15))
        .expect("relay exits after SIGTERM");

    let relay2 = RelayProcess::start(&args);
    let reader = connect(&relay2, "reader").await;
    assert_eq!(
        reader.get(&x).await.expect("get"),
        Value::Int(7),
        "relay1:\n{}",
        relay1.log()
    );
}

/// The error code `client` is answered with within two seconds, if any.
async fn error_code(client: &Clasp) -> Option<u16> {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        if let Some(error) = client.last_error() {
            return Some(error.code);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    None
}

/// With --strict-params, a lock taken through one relay keeps writers on
/// another out until its holder lets it go.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a NATS server with JetStream; set TEST_NATS_URL"]
async fn a_strict_lock_holds_across_relays() {
    let Some(mut args) = kv_args() else {
        eprintln!("TEST_NATS_URL not set, skipping");
        return;
    };
    let ns = format!("/kvstrict{}", std::process::id());
    let x = format!("{ns}/door");
    args.extend(["--strict-params".into(), format!("{ns}/**")]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let relay1 = RelayProcess::start(&args);
    let relay2 = RelayProcess::start(&args);
    assert!(
        relay1.log_with("Strict params").contains("Strict params"),
        "log:\n{}",
        relay1.log()
    );

    let holder = connect(&relay1, "holder-on-1").await;
    holder.set_locked(&x, Value::Int(1)).await.expect("lock");
    assert_eq!(error_code(&holder).await, None, "the lock was refused");

    let other = connect(&relay2, "other-on-2").await;
    other.set(&x, Value::Int(2)).await.expect("send");
    assert_eq!(
        error_code(&other).await,
        Some(401),
        "a write through relay 2"
    );

    holder
        .set_unlocked(&x, Value::Int(3))
        .await
        .expect("unlock");
    // Answered after the unlock, which is stored by then.
    assert_eq!(holder.get(&x).await.expect("get"), Value::Int(3));
    other.clear_error();
    other.set(&x, Value::Int(4)).await.expect("send");
    assert_eq!(error_code(&other).await, None, "unlocked");
    assert_eq!(holder.get(&x).await.expect("get"), Value::Int(4));
}
