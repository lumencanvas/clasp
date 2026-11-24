//! Integration tests for `RedisPresence`.
//!
//! The tests that need a server are `#[ignore]`d. Start one and run them:
//!
//! ```text
//! docker run --rm -d --name clasp-redis -p 16379:6379 redis:7-alpine
//! cargo test -p clasp-presence --features "redis conformance" --test redis -- --ignored
//! ```
//!
//! `TEST_REDIS_URL` overrides the default `redis://127.0.0.1:16379`.
#![cfg(all(feature = "redis", feature = "conformance"))]

use std::time::{Duration, Instant};

use clasp_presence::{conformance, PresenceError, PresenceStore, RedisPresence};

const TTL: Duration = Duration::from_millis(400);

fn redis_url() -> String {
    std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:16379".to_string())
}

/// A store whose keys sit under a prefix unique to this test run, so tests
/// can share one server and run in parallel.
async fn store(ttl: Duration) -> RedisPresence {
    let prefix = format!("clasp-test:{}:", conformance::unique_prefix());
    RedisPresence::connect(&redis_url(), ttl)
        .await
        .expect("connect to the test redis (is it running? see TEST_REDIS_URL)")
        .with_prefix(prefix)
}

#[tokio::test]
#[ignore = "needs a Redis server at TEST_REDIS_URL"]
async fn redis_passes_conformance() {
    let store = store(TTL).await;
    conformance::run(&store, TTL).await;
}

#[tokio::test]
#[ignore = "needs a Redis server at TEST_REDIS_URL"]
async fn redis_passes_conformance_through_a_trait_object() {
    let store: Box<dyn PresenceStore> = Box::new(store(TTL).await);
    conformance::run(store.as_ref(), TTL).await;
}

#[tokio::test]
#[ignore = "needs a Redis server at TEST_REDIS_URL"]
async fn two_stores_with_one_prefix_see_each_other() {
    let a = store(Duration::from_secs(10)).await;
    let b = RedisPresence::connect(&redis_url(), Duration::from_secs(10))
        .await
        .unwrap()
        .with_prefix(a.prefix().to_string());

    assert_eq!(a.register("s", "pod-a").await.unwrap(), None);
    assert_eq!(b.find_pod("s").await.unwrap().as_deref(), Some("pod-a"));
    // Pod b takes the session over and learns who had it.
    assert_eq!(
        b.register("s", "pod-b").await.unwrap().as_deref(),
        Some("pod-a")
    );
    // Pod a's heartbeat reports the loss and leaves the entry alone.
    assert_eq!(
        a.heartbeat(&["s".to_string()], "pod-a").await.unwrap(),
        vec!["s".to_string()]
    );
    assert_eq!(a.find_pod("s").await.unwrap().as_deref(), Some("pod-b"));
    // A stale unregister from pod a must not remove pod b's entry.
    assert!(!a.unregister("s", "pod-a").await.unwrap());
    assert!(b.unregister("s", "pod-b").await.unwrap());
    assert_eq!(a.find_pod("s").await.unwrap(), None);
}

#[tokio::test]
#[ignore = "needs a Redis server at TEST_REDIS_URL"]
async fn stores_with_different_prefixes_are_isolated() {
    let a = store(Duration::from_secs(10)).await;
    let b = store(Duration::from_secs(10)).await;
    assert_ne!(a.prefix(), b.prefix());
    a.register("s", "pod-a").await.unwrap();
    assert_eq!(b.find_pod("s").await.unwrap(), None);
    assert!(a.unregister("s", "pod-a").await.unwrap());
}

#[tokio::test]
#[ignore = "needs a Redis server at TEST_REDIS_URL"]
async fn heartbeat_of_five_thousand_sessions_registers_them_all() {
    let store = store(Duration::from_secs(30)).await;
    let sessions: Vec<String> = (0..5000).map(|i| format!("bulk-{i}")).collect();

    // Nothing exists yet, so the heartbeat creates every entry.
    let started = Instant::now();
    let lost = store.heartbeat(&sessions, "pod-a").await.unwrap();
    let elapsed = started.elapsed();
    assert!(lost.is_empty(), "nothing can be lost on first heartbeat");
    assert!(
        elapsed < Duration::from_secs(5),
        "5000 sessions took {elapsed:?}; the heartbeat is meant to be pipelined"
    );

    for session in &sessions {
        assert_eq!(
            store.find_pod(session).await.unwrap().as_deref(),
            Some("pod-a"),
            "{session} was not created by the heartbeat"
        );
    }

    // Another pod takes a few sessions spread over several chunks. The next
    // heartbeat must report exactly those, in order, and keep the rest.
    let taken = ["bulk-0", "bulk-499", "bulk-500", "bulk-2750", "bulk-4999"];
    for session in taken {
        assert_eq!(
            store.register(session, "pod-b").await.unwrap().as_deref(),
            Some("pod-a")
        );
    }
    let lost = store.heartbeat(&sessions, "pod-a").await.unwrap();
    assert_eq!(lost, taken);
    for session in taken {
        assert_eq!(
            store.find_pod(session).await.unwrap().as_deref(),
            Some("pod-b")
        );
    }

    // Clean up.
    for session in &sessions {
        let owner = if taken.contains(&session.as_str()) {
            "pod-b"
        } else {
            "pod-a"
        };
        assert!(store.unregister(session, owner).await.unwrap());
    }
}

#[tokio::test]
#[ignore = "needs a Redis server at TEST_REDIS_URL"]
async fn heartbeat_refreshes_the_ttl_in_milliseconds() {
    let ttl = Duration::from_millis(400);
    let store = store(ttl).await;
    let sessions = vec!["kept".to_string()];
    store.register("kept", "pod-a").await.unwrap();
    store.register("dropped", "pod-a").await.unwrap();

    // Heartbeat one of the two for longer than the TTL.
    for _ in 0..8 {
        tokio::time::sleep(ttl / 4).await;
        assert!(store
            .heartbeat(&sessions, "pod-a")
            .await
            .unwrap()
            .is_empty());
    }
    assert_eq!(
        store.find_pod("kept").await.unwrap().as_deref(),
        Some("pod-a")
    );
    assert_eq!(
        store.find_pod("dropped").await.unwrap(),
        None,
        "an entry that is not refreshed must expire after a sub-second TTL"
    );
    assert!(store.unregister("kept", "pod-a").await.unwrap());
}

#[tokio::test]
#[ignore = "needs a Redis server at TEST_REDIS_URL; flushes the server's script cache"]
async fn heartbeat_survives_a_script_cache_flush() {
    let store = store(Duration::from_secs(10)).await;
    let sessions: Vec<String> = (0..3).map(|i| format!("flush-{i}")).collect();
    assert!(store
        .heartbeat(&sessions, "pod-a")
        .await
        .unwrap()
        .is_empty());

    // A restart or failover empties the script cache. The pipelined heartbeat
    // sends the script by hash, so it has to notice and load it again.
    let client = redis::Client::open(redis_url()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    let _: () = redis::cmd("SCRIPT")
        .arg("FLUSH")
        .query_async(&mut conn)
        .await
        .unwrap();

    store.register("flush-1", "pod-b").await.unwrap();
    let lost = store.heartbeat(&sessions, "pod-a").await.unwrap();
    assert_eq!(lost, vec!["flush-1".to_string()]);

    // The single-key script reloads itself as well.
    let _: () = redis::cmd("SCRIPT")
        .arg("FLUSH")
        .query_async(&mut conn)
        .await
        .unwrap();
    assert!(store.unregister("flush-0", "pod-a").await.unwrap());
    assert!(store.unregister("flush-1", "pod-b").await.unwrap());
    assert!(store.unregister("flush-2", "pod-a").await.unwrap());
}

#[tokio::test]
#[ignore = "takes a few seconds: waits for the connection attempts to give up"]
async fn connecting_to_a_dead_port_fails_fast() {
    // Bind then drop a listener to get a local port nothing listens on.
    let port = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let started = Instant::now();
    let result = RedisPresence::connect(&format!("redis://127.0.0.1:{port}"), TTL).await;
    let elapsed = started.elapsed();
    assert!(result.is_err(), "nothing listens on port {port}");
    assert!(
        elapsed < Duration::from_secs(7),
        "connect to a dead port took {elapsed:?}"
    );
}

#[tokio::test]
#[ignore = "takes a few seconds: waits for the connect deadline"]
async fn connecting_to_a_server_that_never_answers_times_out() {
    // Accept connections and hold them open without ever replying, like a
    // hung Redis.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            if let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        }
    });

    let started = Instant::now();
    let result = RedisPresence::connect(&format!("redis://127.0.0.1:{port}"), TTL).await;
    let elapsed = started.elapsed();
    server.abort();

    match result {
        Err(PresenceError::Timeout(_)) => {}
        other => panic!("expected a timeout from a silent server, got {other:?}"),
    }
    assert!(
        elapsed < Duration::from_secs(7),
        "connect to a silent server took {elapsed:?}"
    );
}

#[tokio::test]
#[ignore = "needs a Redis server at TEST_REDIS_URL; takes a few seconds"]
async fn a_server_that_stops_answering_cannot_block_a_caller() {
    // A proxy in front of the real server lets the test cut the store off
    // mid-flight: after `stall` is set, bytes are swallowed and never
    // answered, which is what a hung Redis looks like from the client.
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let upstream = redis_url()
        .trim_start_matches("redis://")
        .trim_end_matches('/')
        .to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let stall = Arc::new(AtomicBool::new(false));
    let proxy_stall = stall.clone();
    let proxy = tokio::spawn(async move {
        loop {
            let Ok((client, _)) = listener.accept().await else {
                continue;
            };
            let stall = proxy_stall.clone();
            let upstream = upstream.clone();
            tokio::spawn(async move {
                let Ok(server) = tokio::net::TcpStream::connect(&upstream).await else {
                    return;
                };
                let (mut client_read, mut client_write) = client.into_split();
                let (mut server_read, mut server_write) = server.into_split();
                tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut server_read, &mut client_write).await;
                });
                let mut buf = [0u8; 4096];
                loop {
                    match client_read.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            if stall.load(Ordering::SeqCst) {
                                continue;
                            }
                            if server_write.write_all(&buf[..n]).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            });
        }
    });

    let store = RedisPresence::connect(&format!("redis://127.0.0.1:{port}"), TTL)
        .await
        .expect("connect through the proxy")
        .with_prefix(format!("clasp-test:{}:", conformance::unique_prefix()));
    store.register("s", "pod-a").await.unwrap();
    assert_eq!(store.find_pod("s").await.unwrap().as_deref(), Some("pod-a"));

    stall.store(true, Ordering::SeqCst);
    let sessions = vec!["s".to_string()];
    let started = Instant::now();
    let (found, beat) = tokio::join!(store.find_pod("s"), store.heartbeat(&sessions, "pod-a"));
    let elapsed = started.elapsed();
    proxy.abort();

    assert!(
        matches!(found, Err(PresenceError::Timeout(_))),
        "find_pod against a hung server: {found:?}"
    );
    assert!(
        matches!(beat, Err(PresenceError::Timeout(_))),
        "heartbeat against a hung server: {beat:?}"
    );
    assert!(
        elapsed < Duration::from_secs(4),
        "calls against a hung server took {elapsed:?}"
    );
}
