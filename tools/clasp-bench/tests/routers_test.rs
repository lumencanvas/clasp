//! Several routers in one run: deliveries across routers reported apart,
//! clients that get back in after their router goes away, interval lines,
//! and the get/set probes. "Routers" here are URLs of one in-process
//! router, some behind a proxy the test can kill like a pod.

use std::time::Duration;

use clasp_bench::probe;
use clasp_bench::run;
use clasp_bench::scenario::{Kind, Scenario, Signal};
use clasp_core::Value;
use clasp_router::{Router, RouterConfig};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

async fn router() -> String {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let serving = addr.clone();
    tokio::spawn(async move {
        let _ = Router::new(RouterConfig::default())
            .serve_websocket(&serving)
            .await;
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    addr
}

/// A TCP proxy to `upstream`; dropping (or aborting) the set closes the
/// listener and every connection through it, as a killed pod would.
async fn proxy(upstream: String) -> (String, JoinSet<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let mut set = JoinSet::new();
    set.spawn(async move {
        let mut links = JoinSet::new();
        while let Ok((mut client, _)) = listener.accept().await {
            let upstream = upstream.clone();
            links.spawn(async move {
                if let Ok(mut server) = TcpStream::connect(&upstream).await {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                }
            });
        }
    });
    (addr, set)
}

fn scenario(urls: Vec<String>, kind: Kind, connections: usize) -> Scenario {
    let mut s = Scenario::example(kind);
    s.urls = urls;
    s.connections = connections;
    s.rate = 50.0;
    s.duration_secs = 1.0;
    s.warmup_secs = 0.2;
    s.drain_secs = 0.5;
    s.connect_rate = 2000.0;
    s
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deliveries_across_routers_are_reported_apart() {
    let addr = router().await;
    let url = format!("ws://{addr}");
    // 20 subscribers alternate between the two; the publisher (index 20)
    // is on router 0, so the 10 subscribers on router 1 are across.
    let r = run::run(scenario(vec![url.clone(), url], Kind::Fanout, 20))
        .await
        .unwrap();
    let t = r.traffic.as_ref().unwrap();
    assert_eq!(t.delivered, t.expected, "{t:?}");
    assert_eq!(t.expected, t.sent * 20);
    let across = t.cross_router_latency_us.as_ref().expect("two routers");
    assert_eq!(across.count, t.sent * 10);
    assert!(r.rejoin.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_killed_routers_clients_rejoin_the_other_and_carry_on() {
    let addr = router().await;
    let (proxied, pod) = proxy(addr.clone()).await;
    let mut s = scenario(
        vec![format!("ws://{proxied}"), format!("ws://{addr}")],
        Kind::Rooms,
        20,
    );
    s.room_size = 10;
    s.signal = Signal::Param;
    s.duration_secs = 2.0;
    s.rejoin = true;
    s.storm_spread_secs = 0.0;
    let running = tokio::spawn(run::run(s));
    tokio::time::sleep(Duration::from_millis(900)).await;
    drop(pod);
    let r = running.await.unwrap().unwrap();
    let j = r.rejoin.as_ref().expect("rejoin report");
    // The 10 clients on the proxy (even indexes) were dropped and are back
    // on the other router; nobody is left out.
    assert_eq!(j.dropped_connections, 10, "{j:?}");
    assert_eq!(j.rejoins, 10);
    assert_eq!(j.not_back, 0);
    assert_eq!(j.open_at_end, vec![0, 20]);
    assert_eq!(j.rejoin_us.count, 10);
    assert!(j.rejoin_us.max < 2_000_000, "{j:?}");
    let t = r.traffic.as_ref().unwrap();
    // Publishers carry on with their sequence, so nothing reads as
    // reordered, and traffic kept flowing after the kill.
    assert_eq!(t.reordered, 0, "{t:?}");
    assert_eq!(t.repeated, 0, "{t:?}");
    assert!(t.delivered > t.expected / 2, "{t:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interval_lines_show_open_connections_per_router() {
    let addr = router().await;
    let url = format!("ws://{addr}");
    let dir = std::env::temp_dir().join(format!("clasp-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("intervals.jsonl");
    let mut s = scenario(vec![url.clone(), url], Kind::Rooms, 10);
    s.room_size = 5;
    s.report_every_secs = 0.25;
    s.intervals_path = Some(path.to_string_lossy().into_owned());
    run::run(s).await.unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(lines.len() >= 3, "{text}");
    let running: Vec<_> = lines.iter().filter(|l| l["phase"] == "run").collect();
    assert!(!running.is_empty(), "{text}");
    assert_eq!(running[0]["open"], serde_json::json!([5, 5]));
    let delivered: u64 = lines
        .iter()
        .flat_map(|l| l["delivered"].as_array().unwrap().clone())
        .map(|n| n.as_u64().unwrap())
        .sum();
    assert!(delivered > 0, "{text}");
    assert!(running[0]["cross_router_latency_us"].is_object());
    let p99s: Vec<u64> = running
        .iter()
        .flat_map(|l| l["p99_by_router_us"].as_array().unwrap().clone())
        .map(|n| n.as_u64().unwrap())
        .collect();
    assert!(p99s.iter().any(|&p| p > 0), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_waits_for_a_value_that_set_wrote() {
    let addr = router().await;
    let url = format!("ws://{addr}");
    let missing = probe::get(&url, None, "/conv/a", None, Duration::from_secs(2))
        .await
        .unwrap();
    assert!(missing.matched);
    assert_eq!(missing.value, None);

    let writer = url.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        probe::set(&writer, None, "/conv/a", Value::Int(42))
            .await
            .unwrap();
    });
    let read = probe::get(
        &url,
        None,
        "/conv/a",
        Some(Value::Int(42)),
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert!(read.matched, "{read:?}");
    assert_eq!(read.value, Some(serde_json::json!(42)));
    assert!(read.waited_ms >= 300, "{read:?}");
    assert!(read.attempts > 1);

    let late = probe::get(
        &url,
        None,
        "/conv/a",
        Some(Value::Int(7)),
        Duration::from_millis(500),
    )
    .await
    .unwrap();
    assert!(!late.matched);
}
