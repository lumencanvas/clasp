//! Two real relay processes joined by a real NATS server.
//!
//! Ignored by default and gated on `TEST_NATS_URL`. To run:
//!
//! ```bash
//! docker run --rm -d --name clasp-nats-test -p 4222:4222 nats:2.11-alpine
//! TEST_NATS_URL=nats://127.0.0.1:4222 \
//!     cargo test --features nats --test cluster_nats_test -- --ignored --nocapture
//! ```

#![cfg(all(unix, feature = "nats"))]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use common::RelayProcess;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Drain timeout of the relays. SIGTERM must return far sooner than this.
const DRAIN_TIMEOUT_SECS: &str = "30";

async fn connect(relay: &RelayProcess, name: &str) -> Clasp {
    Clasp::builder(&relay.url())
        .name(name)
        .reconnect(false)
        .connect()
        .await
        .unwrap_or_else(|e| panic!("{name} failed to connect: {e}"))
}

/// Subscribe `client` to `pattern` and forward what arrives, with the arrival
/// time, to a channel.
async fn collect(client: &Clasp, pattern: &str) -> mpsc::UnboundedReceiver<(Value, String, Instant)> {
    let (tx, rx) = mpsc::unbounded_channel();
    client
        .subscribe(pattern, move |value, address| {
            let _ = tx.send((value, address.to_string(), Instant::now()));
        })
        .await
        .expect("subscribe");
    rx
}

fn pod_id(log: &str) -> String {
    log.lines()
        .find_map(|line| line.split("Pod id: ").nth(1))
        .unwrap_or_else(|| panic!("no pod id in log:\n{log}"))
        .trim()
        .to_string()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a NATS server; set TEST_NATS_URL"]
async fn two_relays_share_signals_over_nats() {
    let Ok(nats_url) = std::env::var("TEST_NATS_URL") else {
        eprintln!("TEST_NATS_URL not set, skipping");
        return;
    };

    let args = ["--nats-url", nats_url.as_str(), "--drain-timeout", DRAIN_TIMEOUT_SECS];
    // Both relays get the same stable name on purpose: the boot suffix alone
    // has to keep their pod ids apart.
    let mut relay1 = RelayProcess::start(&[&args[..], &["--pod-id", "b3"]].concat());
    let relay2 = RelayProcess::start(&[&args[..], &["--pod-id", "b3"]].concat());

    let (log1, log2) = (relay1.log(), relay2.log());
    assert!(log1.contains("Signal bus: NATS at"), "log:\n{log1}");
    assert!(log2.contains("Signal bus: NATS at"), "log:\n{log2}");
    let (pod1, pod2) = (pod_id(&log1), pod_id(&log2));
    assert!(pod1.starts_with("b3-") && pod2.starts_with("b3-"));
    assert_ne!(pod1, pod2, "pods must not share an id");
    eprintln!("pod ids: {pod1} and {pod2}");

    // A namespace of its own so reruns against the same NATS do not interact.
    let ns = format!("/b3/{}", std::process::id());

    let publisher = connect(&relay1, "publisher-on-1").await;
    let subscriber = connect(&relay2, "subscriber-on-2").await;
    let mut received = collect(&subscriber, &format!("{ns}/**")).await;

    // ---- Event: relay 1 -> NATS -> relay 2 -------------------------------
    //
    // The subscription on relay 2 becomes NATS interest asynchronously, so the
    // first events can leave before it exists. Publish until one arrives.
    let event_addr = format!("{ns}/event");
    let warmup_started = Instant::now();
    let mut warmup_sent = 0u32;
    loop {
        assert!(
            warmup_started.elapsed() < Duration::from_secs(10),
            "no event crossed from relay 1 to relay 2 within 10s.\nrelay1:\n{}\nrelay2:\n{}",
            relay1.log(),
            relay2.log()
        );
        publisher.emit(&event_addr, Value::Int(-1)).await.expect("emit");
        warmup_sent += 1;
        if let Ok(Some((value, address, _))) =
            tokio::time::timeout(Duration::from_millis(100), received.recv()).await
        {
            assert_eq!(address, event_addr);
            assert_eq!(value, Value::Int(-1));
            break;
        }
    }
    eprintln!(
        "first cross-pod event arrived after {warmup_sent} publish(es), {:?}",
        warmup_started.elapsed()
    );
    // Drop warm-up events still in flight.
    tokio::time::sleep(Duration::from_millis(300)).await;
    while received.try_recv().is_ok() {}

    // Interest is established. Every event from here on must arrive, once.
    const EVENTS: i64 = 200;
    let mut latencies = Vec::with_capacity(EVENTS as usize);
    for i in 0..EVENTS {
        let sent = Instant::now();
        publisher.emit(&event_addr, Value::Int(i)).await.expect("emit");
        let (value, address, arrived) = tokio::time::timeout(Duration::from_secs(5), received.recv())
            .await
            .unwrap_or_else(|_| panic!("event {i} did not reach relay 2"))
            .expect("subscriber channel closed");
        assert_eq!(address, event_addr);
        assert_eq!(value, Value::Int(i), "events must arrive in order, without duplicates");
        latencies.push(arrived.duration_since(sent));
    }
    latencies.sort();
    eprintln!(
        "cross-pod event latency over {EVENTS} events (client 1 emit to client 2 callback): \
         min {:?}, p50 {:?}, p99 {:?}, max {:?}",
        latencies[0],
        latencies[latencies.len() / 2],
        latencies[latencies.len() * 99 / 100],
        latencies[latencies.len() - 1]
    );
    // No duplicate deliveries trailing behind.
    assert!(
        tokio::time::timeout(Duration::from_millis(300), received.recv()).await.is_err(),
        "unexpected extra event on relay 2"
    );

    // ---- Param: SET on relay 1, subscriber and GET on relay 2 --------------
    let param_addr = format!("{ns}/param");
    let sent = Instant::now();
    publisher.set(&param_addr, Value::Int(42)).await.expect("set");
    let (value, address, arrived) = tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .expect("param SET did not reach the subscriber on relay 2")
        .expect("subscriber channel closed");
    assert_eq!(address, param_addr);
    assert_eq!(value, Value::Int(42));
    eprintln!("cross-pod param SET latency: {:?}", arrived.duration_since(sent));

    // A client that never subscribed has nothing cached, so this GET is
    // answered from relay 2's own state.
    let reader = connect(&relay2, "reader-on-2").await;
    let got = reader.get(&param_addr).await.expect("GET on relay 2");
    assert_eq!(got, Value::Int(42), "relay 2 must hold the value set on relay 1");

    // ---- Late joiner: a value written where relay 2 had no interest --------
    //
    // The bus did not carry it to relay 2. A SUBSCRIBE there makes relay 2
    // fetch it from relay 1, and the subscriber gets it after its snapshot.
    let quiet_ns = format!("/b3-quiet/{}", std::process::id());
    let quiet_addr = format!("{quiet_ns}/param");
    publisher.set(&quiet_addr, Value::Int(7)).await.expect("set");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let sent = Instant::now();
    let mut late_joined = collect(&reader, &format!("{quiet_ns}/*")).await;
    let (value, address, arrived) = tokio::time::timeout(Duration::from_secs(5), late_joined.recv())
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the value set on relay 1 never reached a late subscriber on relay 2.\nrelay1:\n{}\nrelay2:\n{}",
                relay1.log(),
                relay2.log()
            )
        })
        .expect("subscriber channel closed");
    assert_eq!(address, quiet_addr);
    assert_eq!(value, Value::Int(7));
    eprintln!("late-joiner value fetched from relay 1 in {:?}", arrived.duration_since(sent));

    // ---- P2P signal across pods, with no presence store ---------------------
    //
    // Relay 2's session ids end in its pod token, so relay 1 sends a signal
    // for one of its sessions straight to relay 2's mailbox.
    let target = connect(&relay2, "p2p-target-on-2").await;
    let target_session = target.session_id().expect("session id");
    let signal_addr = format!("/clasp/p2p/signal/{target_session}");
    let mut inbox = collect(&target, &signal_addr).await;
    let sent = Instant::now();
    publisher.emit(&signal_addr, "offer").await.expect("emit");
    let (value, _, arrived) = tokio::time::timeout(Duration::from_secs(5), inbox.recv())
        .await
        .unwrap_or_else(|_| {
            panic!(
                "a P2P signal from relay 1 never reached its target on relay 2.\nrelay1:\n{}\nrelay2:\n{}",
                relay1.log(),
                relay2.log()
            )
        })
        .expect("signal channel closed");
    assert_eq!(value, Value::String("offer".into()));
    eprintln!(
        "cross-pod P2P signal without Redis in {:?}",
        arrived.duration_since(sent)
    );

    // ---- SIGTERM: relay 1 leaves promptly and cleanly ----------------------
    relay1.sigterm();
    let (status, took) = relay1
        .wait_for_exit(Duration::from_secs(5))
        .unwrap_or_else(|| panic!("relay 1 still running 5s after SIGTERM:\n{}", relay1.log()));
    assert_eq!(status.code(), Some(0), "log:\n{}", relay1.log());
    let log1 = relay1.log();
    assert!(log1.contains("Drained 1 session(s)"), "log:\n{log1}");
    assert!(log1.contains("slow-consumer event(s) over this run"), "log:\n{log1}");
    eprintln!("relay 1 exited {took:?} after SIGTERM with {status}");

    // Relay 2 is unaffected and still serves the shared value.
    let late = connect(&relay2, "late-reader-on-2").await;
    assert_eq!(late.get(&param_addr).await.expect("GET after peer left"), Value::Int(42));
}
