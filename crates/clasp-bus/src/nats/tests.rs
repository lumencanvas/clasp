//! Tests for the NATS signal bus. Those that need a NATS server are
//! ignored by default.

use super::*;

#[test]
fn envelope_roundtrips() {
    let env = BusEnvelope {
        origin: "pod-a".into(),
        payload: vec![1, 2, 3, 0xff, 0x00],
        seq: Some(9),
    };
    let bytes = env.encode().unwrap();
    let back = BusEnvelope::decode(&bytes).unwrap();
    assert_eq!(back.origin, "pod-a");
    assert_eq!(back.payload, vec![1, 2, 3, 0xff, 0x00]);
    assert_eq!(back.seq, Some(9));
}

fn dedup() -> Mutex<SignalDeduper> {
    Mutex::new(SignalDeduper::new())
}

/// Run one payload through [`forward`], the function the reader tasks
/// run, and return what it handed to the router, if anything.
fn inbound_from(
    subject: String,
    payload: &[u8],
    my_origin: &str,
    dedup: &Mutex<SignalDeduper>,
) -> Option<InboundSignal> {
    let (tx, mut rx) = mpsc::channel(1);
    let step = block_on(forward(subject, payload, my_origin, dedup, &tx));
    assert!(step.is_continue(), "the receiver is still open");
    rx.try_recv().ok()
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

fn envelope(origin: &str, seq: u64, payload: &[u8]) -> Vec<u8> {
    rmp_serde::to_vec(&BusEnvelopeRef {
        origin,
        payload,
        seq,
    })
    .unwrap()
}

/// What the publish path writes decodes into the owned envelope.
#[test]
fn publish_form_decodes_with_its_sequence() {
    let back = BusEnvelope::decode(&envelope("pod-a", 41, b"sig")).unwrap();
    assert_eq!(back.origin, "pod-a");
    assert_eq!(back.payload, b"sig".to_vec());
    assert_eq!(back.seq, Some(41));
}

/// The envelope as written before the sequence number existed.
#[derive(Serialize, Deserialize)]
struct LegacyEnvelope {
    origin: String,
    payload: Vec<u8>,
}

/// A two-field envelope still decodes, with no sequence, and is forwarded
/// every time because it cannot be deduplicated.
#[test]
fn envelope_without_sequence_still_decodes_and_is_never_deduplicated() {
    let bytes = rmp_serde::to_vec(&LegacyEnvelope {
        origin: "old-pod".into(),
        payload: b"sig".to_vec(),
    })
    .unwrap();
    let back = BusEnvelope::decode(&bytes).unwrap();
    assert_eq!(back.origin, "old-pod");
    assert_eq!(back.seq, None);

    let d = dedup();
    assert!(inbound_from("clasp.a".into(), &bytes, "me", &d).is_some());
    assert!(inbound_from("clasp.a".into(), &bytes, "me", &d).is_some());
}

/// The same envelope arriving on two subscriptions is forwarded once.
#[test]
fn inbound_drops_second_copy_of_one_signal() {
    let d = dedup();
    let bytes = envelope("other", 1, b"sig");
    assert!(inbound_from("clasp.a.b".into(), &bytes, "me", &d).is_some());
    assert!(
        inbound_from("clasp.a.b".into(), &bytes, "me", &d).is_none(),
        "the copy from the second matching subscription must be dropped"
    );
    // The next signal from the same pod is distinct, even with the same
    // payload.
    let next = envelope("other", 2, b"sig");
    assert!(inbound_from("clasp.a.b".into(), &next, "me", &d).is_some());
    // The same sequence from another pod is distinct too.
    let third = envelope("third", 1, b"sig");
    assert!(inbound_from("clasp.a.b".into(), &third, "me", &d).is_some());
}

/// Own echoes are dropped before the deduper and never occupy it.
#[test]
fn own_echo_does_not_reach_the_deduper() {
    let d = dedup();
    let bytes = envelope("me", 1, b"sig");
    assert!(inbound_from("clasp.a".into(), &bytes, "me", &d).is_none());
    assert_eq!(d.lock().unwrap().tracked_origins(), 0);
}

#[test]
fn decode_rejects_truncated() {
    let env = BusEnvelope {
        origin: "x".into(),
        payload: vec![1, 2, 3, 4, 5],
        seq: Some(1),
    };
    let mut bytes = env.encode().unwrap();
    bytes.truncate(bytes.len() / 2);
    assert!(BusEnvelope::decode(&bytes).is_err());
}

#[test]
fn inbound_drops_own_origin() {
    // Loop prevention: a pod must not re-deliver its own echoed signals.
    let env = BusEnvelope {
        origin: "me".into(),
        payload: b"sig".to_vec(),
        seq: Some(1),
    };
    let bytes = env.encode().unwrap();
    assert!(inbound_from("clasp.a".into(), &bytes, "me", &dedup()).is_none());
}

#[test]
fn inbound_passes_foreign_origin() {
    let env = BusEnvelope {
        origin: "other".into(),
        payload: b"sig".to_vec(),
        seq: Some(1),
    };
    let bytes = env.encode().unwrap();
    let got =
        inbound_from("clasp.a".into(), &bytes, "me", &dedup()).expect("deliver foreign signal");
    assert_eq!(got.subject, "clasp.a");
    assert_eq!(got.origin, "other", "the publisher's pod id is carried");
    assert_eq!(got.payload, b"sig".to_vec());
}

#[test]
fn inbound_drops_malformed() {
    assert!(inbound_from("clasp.a".into(), b"\xff\xff not msgpack", "me", &dedup()).is_none());
}

/// Two readers, as two overlapping subscriptions would have, each handed
/// a copy of the same signals and feeding one inbound channel: the router
/// gets each signal once.
#[tokio::test]
async fn two_readers_forward_each_signal_once() {
    let d = dedup();
    let (tx, mut rx) = mpsc::channel(16);
    for seq in 1..=3u64 {
        let bytes = envelope("other", seq, &[seq as u8]);
        // The wildcard subscription's reader and the literal one's.
        for _reader in 0..2 {
            let step = forward("clasp.a.b".into(), &bytes, "me", &d, &tx).await;
            assert!(step.is_continue());
        }
    }
    let mut got = Vec::new();
    while let Ok(signal) = rx.try_recv() {
        got.push(signal.payload);
    }
    assert_eq!(got, vec![vec![1], vec![2], vec![3]]);
}

/// Once the router has dropped the receiver the reader is told to stop.
#[tokio::test]
async fn forward_breaks_when_the_receiver_is_gone() {
    let d = dedup();
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    let bytes = envelope("other", 1, b"sig");
    let step = forward("clasp.a".into(), &bytes, "me", &d, &tx).await;
    assert!(step.is_break());
}

/// A reader takes its channel slot before it marks a signal as seen. A
/// reader that is aborted (by `unsubscribe`) while waiting for a slot has
/// therefore not marked anything, and the other subscription's reader
/// still forwards its copy of the same signal.
#[tokio::test]
async fn aborted_reader_does_not_swallow_a_signal_another_reader_wants() {
    let d = Arc::new(dedup());
    let (tx, mut rx) = mpsc::channel(1);

    // Fill the channel so the next reader has to wait for a slot.
    let filler = envelope("other", 1, b"filler");
    assert!(forward("clasp.a.b".into(), &filler, "me", &d, &tx)
        .await
        .is_continue());

    let wanted = envelope("other", 2, b"wanted");
    let first = {
        let (d, tx, wanted) = (Arc::clone(&d), tx.clone(), wanted.clone());
        tokio::spawn(async move { forward("clasp.a.b".into(), &wanted, "me", &d, &tx).await })
    };
    // Let the first reader run up to its wait for a slot, then abort it
    // as `unsubscribe` would.
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(
        !first.is_finished(),
        "the reader should be waiting for a slot"
    );
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());

    // A slot frees, and the second subscription's reader gets its copy.
    assert_eq!(rx.recv().await.unwrap().payload, b"filler".to_vec());
    assert!(forward("clasp.a.b".into(), &wanted, "me", &d, &tx)
        .await
        .is_continue());
    let got = rx
        .try_recv()
        .expect("the surviving reader must forward the signal");
    assert_eq!(got.payload, b"wanted".to_vec());
}

/// Readers on separate threads, as the reader tasks of overlapping
/// subscriptions are on a multi-thread runtime, each walk the same
/// in-order stream from one publisher. The router must receive the
/// signals in publish order. That holds only if marking a signal as seen
/// and putting it in the channel are one step: if a reader could mark
/// seq k and be preempted before sending it, the other reader would skip
/// k as a duplicate and send k+1 ahead of it.
///
/// The race needs a preemption at one exact point, so this is a stress
/// test with more reader threads than a machine has cores to force
/// preemptions. It cannot fail on correct code, and on the split
/// mark-then-send it failed within three rounds on every run tried.
#[test]
fn concurrent_readers_keep_one_publishers_signals_in_order() {
    const SIGNALS: u64 = 50_000;
    const ROUNDS: usize = 3;
    const READERS: usize = 16;

    let envelopes: Arc<Vec<Vec<u8>>> = Arc::new(
        (1..=SIGNALS)
            .map(|seq| envelope("other", seq, &seq.to_le_bytes()))
            .collect(),
    );

    for round in 0..ROUNDS {
        // A window that holds every id, so a late copy is never
        // forwarded again and mistaken for a reordering.
        let d = Arc::new(Mutex::new(SignalDeduper::with_limits(
            SIGNALS as usize + 1,
            4,
        )));
        let (tx, mut rx) = mpsc::channel(DEFAULT_INBOUND_CAPACITY);
        let readers: Vec<_> = (0..READERS)
            .map(|_| {
                let (envelopes, d, tx) = (Arc::clone(&envelopes), Arc::clone(&d), tx.clone());
                std::thread::spawn(move || {
                    block_on(async {
                        for bytes in envelopes.iter() {
                            let step = forward("clasp.a.b".into(), bytes, "me", &d, &tx).await;
                            assert!(step.is_continue());
                        }
                    })
                })
            })
            .collect();
        drop(tx);

        let mut last = 0u64;
        let mut received = 0u64;
        while let Some(signal) = rx.blocking_recv() {
            let seq = u64::from_le_bytes(signal.payload.as_slice().try_into().unwrap());
            assert!(
                seq > last,
                "round {round}: seq {seq} was delivered after seq {last}"
            );
            last = seq;
            received += 1;
        }
        for reader in readers {
            reader.join().unwrap();
        }
        assert_eq!(
            received, SIGNALS,
            "round {round}: every signal arrives once"
        );
    }
}

#[test]
fn slow_consumer_events_are_counted_and_warnings_throttled() {
    let events = ConnectionEvents::new();
    // The first event of a streak warns at once.
    assert_eq!(events.record_slow_consumer(0), Some((1, 1)));
    // A burst within the interval is counted but not logged.
    for i in 0..99 {
        assert_eq!(events.record_slow_consumer(1 + i), None);
    }
    assert_eq!(events.slow_consumer.load(Ordering::Relaxed), 100);
    assert_eq!(
        events.record_slow_consumer(SLOW_CONSUMER_LOG_INTERVAL_MS - 1),
        None
    );
    // Once the interval has passed the next event warns again and reports
    // how many events the warning stands for.
    assert_eq!(
        events.record_slow_consumer(SLOW_CONSUMER_LOG_INTERVAL_MS),
        Some((102, 101))
    );
    assert_eq!(
        events.record_slow_consumer(SLOW_CONSUMER_LOG_INTERVAL_MS + 1),
        None
    );
    assert_eq!(
        events.record_slow_consumer(3 * SLOW_CONSUMER_LOG_INTERVAL_MS),
        Some((104, 2))
    );
}

#[test]
fn connection_events_are_handled_without_panicking() {
    let events = ConnectionEvents::new();
    events.on_event("pod-a", async_nats::Event::Connected);
    events.on_event("pod-a", async_nats::Event::Disconnected);
    events.on_event("pod-a", async_nats::Event::LameDuckMode);
    events.on_event("pod-a", async_nats::Event::Draining);
    events.on_event("pod-a", async_nats::Event::Closed);
    assert_eq!(events.slow_consumer.load(Ordering::Relaxed), 0);
    events.on_event("pod-a", async_nats::Event::SlowConsumer(3));
    events.on_event("pod-a", async_nats::Event::SlowConsumer(3));
    assert_eq!(events.slow_consumer.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn connect_with_options_reports_connection_failure() {
    // Nothing listens on port 1; the error must surface as a BusError and
    // not hang, whatever options are supplied.
    let options = async_nats::ConnectOptions::new()
        .name("clasp-test")
        .connection_timeout(std::time::Duration::from_millis(500));
    let result =
        NatsSignalBus::connect_with_options("nats://127.0.0.1:1", "pod-a", options, 8).await;
    assert!(matches!(result, Err(BusError::Connection(_))));
}

// -- Integration test (requires a running NATS server) ---------------------

#[tokio::test]
#[ignore = "requires a NATS server at nats://localhost:4222"]
async fn delivers_across_pods_and_prevents_loops() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let url = "nats://localhost:4222";
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let subject = format!("clasp.test.{nonce}");

    let (bus_a, mut rx_a) = NatsSignalBus::connect(url, "pod-a").await.unwrap();
    let (bus_b, mut rx_b) = NatsSignalBus::connect(url, "pod-b").await.unwrap();

    // Both pods have interest in the subject.
    bus_a.subscribe(&subject).await.unwrap();
    bus_b.subscribe(&subject).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    // A publishes; B must receive it, A must NOT (loop prevention).
    bus_a
        .publish(&subject, Bytes::from_static(b"hello"))
        .await
        .unwrap();
    bus_a.client.flush().await.unwrap();

    let got = tokio::time::timeout(Duration::from_secs(2), rx_b.recv())
        .await
        .expect("B receives within timeout")
        .expect("B inbound channel open");
    assert_eq!(got.payload, b"hello".to_vec());
    assert_eq!(got.origin, "pod-a");
    assert_eq!(got.subject, subject);

    assert!(
        tokio::time::timeout(Duration::from_millis(300), rx_a.recv())
            .await
            .is_err(),
        "A must not receive its own published signal"
    );
}

/// NATS delivers once per matching subscription. A bus holding both a
/// wildcard and a literal subscription that match one publish must still
/// hand the router exactly one signal.
#[tokio::test]
#[ignore = "requires a NATS server at nats://localhost:4222"]
async fn overlapping_interest_delivers_exactly_once() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let url = "nats://localhost:4222";
    // A unique root per run so reruns and parallel runs do not collide.
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = format!("clasptest{nonce}x{}", std::process::id());
    let wide = format!("{root}.a.>");
    let narrow = format!("{root}.a.b");

    let (receiver, mut rx) = NatsSignalBus::connect(url, format!("{root}-rx"))
        .await
        .unwrap();
    let (publisher, _rx_pub) = NatsSignalBus::connect(url, format!("{root}-tx"))
        .await
        .unwrap();

    receiver.subscribe(&wide).await.unwrap();
    receiver.subscribe(&narrow).await.unwrap();
    receiver.client.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Three distinct signals, all matching both subscriptions.
    for body in [&b"one"[..], b"two", b"three"] {
        publisher
            .publish(&narrow, Bytes::copy_from_slice(body))
            .await
            .unwrap();
    }
    publisher.client.flush().await.unwrap();

    // Collect everything that arrives until the bus goes quiet.
    let mut got = Vec::new();
    while let Ok(Some(signal)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
        assert_eq!(signal.subject, narrow);
        assert_eq!(signal.origin, format!("{root}-tx"));
        got.push(signal.payload);
    }
    got.sort();
    let mut expected = vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()];
    expected.sort();
    assert_eq!(
        got, expected,
        "each signal must arrive exactly once despite two matching subscriptions"
    );
}

/// A bus built with `connect_with_options` connects and delivers end to
/// end, with an event callback already set on the options. This does not
/// show that the caller's options take effect: nothing here depends on
/// the connection name, and credentials and TLS are not exercised.
/// `slow_consumer_events_are_counted_against_real_nats` is the one test
/// that fails if the options are discarded, through its
/// `subscription_capacity(1)`.
#[tokio::test]
#[ignore = "requires a NATS server at nats://localhost:4222"]
async fn connect_with_options_delivers() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let url = "nats://localhost:4222";
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let subject = format!("clasptest{nonce}x{}.opts", std::process::id());

    let options = async_nats::ConnectOptions::new()
        .name("clasp-bus-options-test")
        // Replaced by the bus's own callback; must not break connecting.
        .event_callback(|_| async {});
    let (receiver, mut rx) = NatsSignalBus::connect_with_options(url, "opts-rx", options, 16)
        .await
        .unwrap();
    let (publisher, _rx_pub) = NatsSignalBus::connect(url, "opts-tx").await.unwrap();

    receiver.subscribe(&subject).await.unwrap();
    receiver.client.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    publisher
        .publish(&subject, Bytes::from_static(b"hi"))
        .await
        .unwrap();
    publisher.client.flush().await.unwrap();

    let got = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("signal arrives")
        .expect("channel open");
    assert_eq!(got.payload, b"hi".to_vec());
    assert_eq!(receiver.slow_consumer_events(), 0);
}

/// A pod that does not drain its inbound channel makes the NATS client
/// drop messages; the bus counts those slow-consumer events.
#[tokio::test]
#[ignore = "requires a NATS server at nats://localhost:4222"]
async fn slow_consumer_events_are_counted_against_real_nats() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let url = "nats://localhost:4222";
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let subject = format!("clasptest{nonce}x{}.slow", std::process::id());

    // A one-message client buffer and a one-signal inbound channel that
    // the test never drains: the reader stalls on the second signal.
    let options = async_nats::ConnectOptions::new().subscription_capacity(1);
    let (receiver, _rx_never_drained) =
        NatsSignalBus::connect_with_options(url, "slow-rx", options, 1)
            .await
            .unwrap();
    let (publisher, _rx_pub) = NatsSignalBus::connect(url, "slow-tx").await.unwrap();

    receiver.subscribe(&subject).await.unwrap();
    receiver.client.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(receiver.slow_consumer_events(), 0);

    for _ in 0..200 {
        publisher
            .publish(&subject, Bytes::from_static(b"flood"))
            .await
            .unwrap();
    }
    publisher.client.flush().await.unwrap();

    let start = std::time::Instant::now();
    while receiver.slow_consumer_events() == 0 && start.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        receiver.slow_consumer_events() > 0,
        "a stalled pod should surface slow-consumer events"
    );
}

/// The NATS config shipped for clusters
/// (`deploy/relay/config/nats-cluster.conf`) must let relay pods do
/// everything the bus needs, and nothing else: no connection without
/// credentials, signals and mailbox frames cross pods, and any other
/// subject is refused by the server.
#[tokio::test]
#[ignore = "requires NATS running deploy/relay/config/nats-cluster.conf; set \
            TEST_NATS_SECURED_URL and TEST_NATS_SECURED_PASSWORD"]
async fn shipped_cluster_config_allows_the_bus_and_nothing_else() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let url = std::env::var("TEST_NATS_SECURED_URL").expect("TEST_NATS_SECURED_URL");
    let password = std::env::var("TEST_NATS_SECURED_PASSWORD").expect("TEST_NATS_SECURED_PASSWORD");
    let relay = || {
        async_nats::ConnectOptions::with_user_and_password("relay".into(), password.clone())
            .connection_timeout(Duration::from_secs(2))
    };
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    // No credentials, or the wrong password: refused.
    assert!(NatsSignalBus::connect_with_options(
        &url,
        "anonymous",
        async_nats::ConnectOptions::new().connection_timeout(Duration::from_secs(2)),
        8,
    )
    .await
    .is_err());
    assert!(NatsSignalBus::connect_with_options(
        &url,
        "wrong-password",
        async_nats::ConnectOptions::with_user_and_password("relay".into(), "nope".into())
            .connection_timeout(Duration::from_secs(2)),
        8,
    )
    .await
    .is_err());

    // A signal subject, a mailbox subject and a state-sync subject all
    // cross pods.
    let (pod_a, _rx_a) = NatsSignalBus::connect_with_options(&url, "pod-a", relay(), 64)
        .await
        .expect("relay user connects");
    let (pod_b, mut rx_b) = NatsSignalBus::connect_with_options(&url, "pod-b", relay(), 64)
        .await
        .expect("relay user connects");
    let signal = format!("clasp.permtest.n{nonce}");
    let mailbox = crate::delivery_subject(&format!("pod-b-{nonce}"));
    let state = crate::state_reply_subject(&format!("pod-b-{nonce}"));
    pod_b.subscribe(&signal).await.unwrap();
    pod_b.subscribe(&mailbox).await.unwrap();
    pod_b.subscribe(&state).await.unwrap();
    pod_b.client.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    pod_a
        .publish(&signal, Bytes::from_static(b"signal"))
        .await
        .unwrap();
    pod_a
        .publish(&mailbox, Bytes::from_static(b"direct"))
        .await
        .unwrap();
    pod_a
        .publish(&state, Bytes::from_static(b"state"))
        .await
        .unwrap();
    let mut got = Vec::new();
    for _ in 0..3 {
        let inbound = tokio::time::timeout(Duration::from_secs(2), rx_b.recv())
            .await
            .expect("pod B receives within timeout")
            .expect("inbound channel open");
        got.push(inbound.subject);
    }
    got.sort();
    let mut want = vec![signal.clone(), mailbox.clone(), state.clone()];
    want.sort();
    assert_eq!(got, want);

    // Any other subject: the server refuses the publish and the subscribe.
    let (errors_tx, mut errors) = mpsc::unbounded_channel::<String>();
    let raw = relay()
        .event_callback(move |event| {
            let errors_tx = errors_tx.clone();
            async move {
                if let async_nats::Event::ServerError(err) = event {
                    let _ = errors_tx.send(err.to_string());
                }
            }
        })
        .connect(&url)
        .await
        .expect("relay user connects");
    raw.publish(format!("other.n{nonce}"), Bytes::from_static(b"x"))
        .await
        .unwrap();
    let _denied = raw.subscribe(format!("other.n{nonce}.>")).await.unwrap();
    raw.flush().await.unwrap();
    let mut violations = 0;
    while let Ok(Some(err)) = tokio::time::timeout(Duration::from_secs(2), errors.recv()).await {
        if err.to_lowercase().contains("permissions violation") {
            violations += 1;
        }
        if violations == 2 {
            break;
        }
    }
    assert_eq!(
        violations, 2,
        "publish and subscribe outside clasp must be refused"
    );
}

/// With the server unreachable, the NATS client's publish would wait
/// forever once its buffer filled. The bus's never does: past the queue
/// limit a publish is dropped and counted.
#[tokio::test]
async fn publish_never_waits_on_an_unreachable_server() {
    let options = async_nats::ConnectOptions::new()
        .retry_on_initial_connect()
        .client_capacity(1);
    let (bus, _rx) = NatsSignalBus::connect_with_options(
        "nats://127.0.0.1:1",
        "offline",
        options,
        NatsSignalBus::DEFAULT_INBOUND_CAPACITY,
    )
    .await
    .expect("connect returns at once with retry_on_initial_connect");

    let payload = Bytes::from(vec![0u8; 64 * 1024]);
    let count = 2 * PUBLISH_QUEUE_BYTES / payload.len();
    let all = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut refused = 0;
        for _ in 0..count {
            if bus.publish("clasp.x", payload.clone()).await.is_err() {
                refused += 1;
            }
        }
        refused
    })
    .await
    .expect("publish waited on the server");
    assert!(all >= count / 2 - 1, "only {all} of {count} refused");
    assert_eq!(bus.dropped_publishes(), all as u64);
}

#[test]
fn a_reconnect_is_a_connect_after_a_disconnect() {
    let events = ConnectionEvents::new();
    events.on_event("pod", async_nats::Event::Connected);
    assert_eq!(events.reconnects.load(Ordering::Acquire), 0);
    events.on_event("pod", async_nats::Event::Disconnected);
    events.on_event("pod", async_nats::Event::Connected);
    events.on_event("pod", async_nats::Event::Connected);
    assert_eq!(events.reconnects.load(Ordering::Acquire), 1);
}

/// A nats-server this test starts and stops, from `NATS_SERVER_BIN`.
struct Server {
    bin: String,
    port: u16,
    child: std::process::Child,
}

impl Server {
    fn start(bin: &str, port: u16) -> Self {
        let child = std::process::Command::new(bin)
            .args(["-a", "127.0.0.1", "-p", &port.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("start nats-server");
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Self {
            bin: bin.to_string(),
            port,
            child,
        }
    }

    fn restart(&mut self) {
        self.stop();
        *self = Self::start(&self.bin.clone(), self.port);
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

#[tokio::test]
#[ignore = "requires NATS_SERVER_BIN pointing at a nats-server binary"]
async fn seeds_fail_over_no_echo_holds_and_reconnects_are_counted() {
    use std::time::Duration;
    let bin = std::env::var("NATS_SERVER_BIN").expect("NATS_SERVER_BIN");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = Server::start(&bin, port);
    let direct = format!("nats://127.0.0.1:{port}");

    // The first seed refuses connections; the bus uses the second.
    let options =
        async_nats::ConnectOptions::new().reconnect_delay_callback(|_| Duration::from_millis(100));
    let (bus, _rx) = NatsSignalBus::connect_with_options(
        &format!("nats://127.0.0.1:1, {direct}"),
        "seeded",
        options,
        NatsSignalBus::DEFAULT_INBOUND_CAPACITY,
    )
    .await
    .expect("connect through the second seed");

    // no_echo: the bus's own connection does not get its publish back,
    // another connection does.
    let mut own = bus.client().subscribe("clasp.echo").await.unwrap();
    let other = async_nats::connect(&direct).await.unwrap();
    let mut theirs = other.subscribe("clasp.echo").await.unwrap();
    bus.client().flush().await.unwrap();
    other.flush().await.unwrap();
    bus.publish("clasp.echo", Bytes::from_static(b"x"))
        .await
        .unwrap();
    let seen = tokio::time::timeout(Duration::from_secs(2), theirs.next()).await;
    assert!(
        matches!(seen, Ok(Some(_))),
        "the other connection got nothing"
    );
    let echoed = tokio::time::timeout(Duration::from_millis(300), own.next()).await;
    assert!(echoed.is_err(), "the bus got its own publish back");

    assert_eq!(bus.reconnects(), 0);
    server.restart();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while bus.reconnects() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no reconnect counted"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(bus.reconnects(), 1);
}
