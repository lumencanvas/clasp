//! Two gateways sharing one connection to a PLC that gives freed
//! notification handle numbers out again: when one gateway's call fails
//! and the connection is made again, the other hears of it at once, and
//! deleting its old notifications takes nothing of the new ones.

#![cfg(feature = "ads")]

mod ads_support;

use ads_support::device::Plc;
use ads_support::{spec, Seen};
use clasp_core::Value;
use serde_json::json;
use std::time::{Duration, Instant};

const PLC: [u8; 6] = [5, 80, 201, 7, 1, 1];

fn options(namespace: &str, interval_ms: u64, name: &str, source: &str) -> serde_json::Value {
    json!({
        "namespace": namespace,
        "target_net_id": "5.80.201.7.1.1",
        "interval_ms": interval_ms,
        "notify": true,
        "timeout_ms": 300,
        "points": [{"name": name, "source": source}]
    })
}

async fn eventually(check: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        if Instant::now() > deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_connection_keeps_every_gateways_notifications() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    let addr = plc.addr.to_string();
    // A polls seldom, so it learns of the new connection by being told.
    let mut a = clasp_industrial::create_bridge(spec(
        "a",
        &addr,
        options("/a", 30_000, "temp", "MAIN.fTemp"),
    ))
    .unwrap();
    let mut seen_a = Seen::start(&mut a, "/a").await;
    assert!(
        seen_a
            .until(|s| s.at("temp").is_some() && s.state() == Some("up"))
            .await
    );
    let mut b = clasp_industrial::create_bridge(spec(
        "b",
        &addr,
        options("/b", 200, "count", "MAIN.nCount"),
    ))
    .unwrap();
    let mut seen_b = Seen::start(&mut b, "/b").await;
    assert!(
        seen_b
            .until(|s| s.at("count").is_some() && s.state() == Some("up"))
            .await
    );
    assert!(eventually(|| plc.notifications() == 2).await);

    // The PLC answers nothing for a moment: B's poll fails and the
    // connection is let go.
    plc.hang(true);
    assert!(seen_b.until(|s| s.state() != Some("up")).await);
    plc.hang(false);
    assert!(seen_b.until(|s| s.state() == Some("up")).await);
    // A is told, connects, and adds its own again, without waiting 30 s.
    assert!(
        eventually(|| plc.notifications() == 2).await,
        "{} notifications",
        plc.notifications()
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(plc.notifications(), 2);

    plc.set("MAIN.nCount", &99i32.to_le_bytes());
    plc.set("MAIN.fTemp", &7.5f32.to_le_bytes());
    assert!(
        seen_b
            .until(|s| s.at("count") == Some(&Value::Int(99)))
            .await,
        "B's point froze: {}",
        seen_b.error()
    );
    assert!(
        seen_a
            .until(|s| s.at("temp") == Some(&Value::Float(7.5)))
            .await,
        "A's point froze: {}",
        seen_a.error()
    );
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}
