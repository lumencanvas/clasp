//! Every scenario kind against an in-process router: everything sent is
//! delivered, nothing is lost or out of order, and the counts add up.

use clasp_bench::report::Report;
use clasp_bench::run;
use clasp_bench::scenario::{Kind, Scenario, Signal};
use clasp_router::{Router, RouterConfig};
use std::time::Duration;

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
    format!("ws://{addr}")
}

fn scenario(url: &str, kind: Kind, connections: usize) -> Scenario {
    let mut s = Scenario::example(kind);
    s.url = url.to_string();
    s.connections = connections;
    s.rate = 50.0;
    s.duration_secs = 1.0;
    s.warmup_secs = 0.2;
    s.drain_secs = 0.5;
    s.connect_rate = 2000.0;
    s.relay_pid = None;
    s
}

/// Everything sent arrived once, in order. Events must all arrive. A param
/// still queued for a subscriber is replaced by a newer value of the same
/// address (by design: the latest value, not every step), which happens
/// whenever a writer falls 20 ms behind, as on a busy test machine; such a
/// coalesced value shows as a gap, so for params gaps cover what is missing.
fn assert_all_delivered(r: &Report) {
    let t = r.traffic.as_ref().expect("traffic");
    let signal = r.scenario.signal;
    assert_eq!(r.connects.failed, 0, "{:?}", r.connects.failures);
    assert!(t.sent > 0);
    match signal {
        Signal::Event => {
            assert_eq!(t.delivered, t.expected, "{signal:?} {t:?}");
            assert_eq!(t.gaps, 0, "{signal:?} {t:?}");
        }
        // Gaps are counted on every message, deliveries only in the
        // measured window, so a value coalesced at its edge adds a gap
        // and no expected delivery.
        Signal::Param => {
            assert!(t.delivered <= t.expected, "{signal:?} {t:?}");
            assert!(t.delivered + t.gaps >= t.expected, "{signal:?} {t:?}");
        }
    }
    assert_eq!(t.reordered, 0);
    assert_eq!(t.repeated, 0);
    assert_eq!(t.dropped_publishers + t.dropped_subscribers, 0);
    assert!(t.latency_us.count == t.delivered);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fanout_fanin_and_rooms_deliver_everything() {
    let url = router().await;

    let r = run::run(scenario(&url, Kind::Fanout, 20)).await.unwrap();
    assert_all_delivered(&r);
    let t = r.traffic.as_ref().unwrap();
    assert_eq!(t.expected, t.sent * 20);

    let r = run::run(scenario(&url, Kind::Fanin, 20)).await.unwrap();
    assert_all_delivered(&r);
    assert_eq!(r.traffic.as_ref().unwrap().publishers, 20);

    for signal in [Signal::Event, Signal::Param] {
        let mut rooms = scenario(&url, Kind::Rooms, 20);
        rooms.room_size = 5;
        rooms.signal = signal;
        let r = run::run(rooms).await.unwrap();
        assert_all_delivered(&r);
        let t = r.traffic.as_ref().unwrap();
        // Each member hears the four others, not itself.
        assert_eq!(t.expected, t.sent * 4);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn params_and_slow_subscribers_are_counted_apart() {
    let url = router().await;
    let mut s = scenario(&url, Kind::Fanout, 10);
    s.signal = Signal::Param;
    s.slow_fraction = 0.5;
    s.payload_bytes = 64;
    let r = run::run(s).await.unwrap();
    let t = r.traffic.as_ref().unwrap();
    assert_eq!(t.slow_subscribers, 5);
    assert_eq!(t.reading_subscribers, 5);
    assert_eq!(t.expected, t.sent * 5);
    assert_all_delivered(&r);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_clients_stay_in_and_a_storm_brings_them_back() {
    let url = router().await;
    let mut idle = scenario(&url, Kind::Idle, 30);
    idle.duration_secs = 0.3;
    let r = run::run(idle).await.unwrap();
    let i = r.idle.as_ref().unwrap();
    assert_eq!((i.open, i.alive_at_end), (30, 30));
    assert_eq!(i.ping_rtt_us.count, 30);

    let r = run::run(scenario(&url, Kind::ReconnectStorm, 30))
        .await
        .unwrap();
    let s = r.storm.as_ref().unwrap();
    assert_eq!(s.reconnected, 30, "{:?}", s.failures);
    assert!(s.all_back_secs > 0.0);
    assert_eq!(s.reconnect_us.count, 30);
    // Only the first connect of each client counts as a connect.
    assert_eq!(r.connects.attempted, 30);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_router_is_counted_as_failures() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut s = scenario(&format!("ws://127.0.0.1:{port}"), Kind::Idle, 5);
    s.duration_secs = 0.1;
    // Windows retries a refused SYN for about 2 s before reporting it, so a
    // 1 s timeout would count these as timeouts there.
    s.connect_timeout_secs = if cfg!(windows) { 5.0 } else { 1.0 };
    let r = run::run(s).await.unwrap();
    assert_eq!(r.connects.ok, 0);
    assert_eq!(r.connects.failed, 5);
    assert!(
        r.connects.failures.contains_key("refused"),
        "{:?}",
        r.connects.failures
    );
}

/// In a cluster a pod reads kept params in from the buckets after a client
/// subscribes, and sends them as live SETs: a value an earlier run left at
/// the address, with that run's (higher) sequence numbers. It is counted
/// apart, or every later message from that publisher would look reordered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_value_from_an_earlier_run_is_not_counted_as_reordered() {
    let url = router().await;
    let mut s = scenario(&url, Kind::Rooms, 20);
    s.room_size = 5;
    s.signal = Signal::Param;
    s.duration_secs = 2.0;
    // Publisher 1 of room 0, as an earlier run (id 7) left it at seq 10^6.
    let left = clasp_core::Value::Array(vec![
        clasp_core::Value::Int(1),
        clasp_core::Value::Int(1_000_000),
        clasp_core::Value::Int(0),
        clasp_core::Value::Int(0),
        clasp_core::Value::Int(7),
    ]);
    let inject = {
        let url = url.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(800)).await;
            clasp_bench::probe::set(&url, None, "/bench/rooms/0/1", left)
                .await
                .unwrap();
        })
    };
    let r = run::run(s).await.unwrap();
    inject.await.unwrap();
    assert_all_delivered(&r);
    // The other four members of room 0 got it.
    assert_eq!(r.traffic.as_ref().unwrap().from_earlier_runs, 4);
}
