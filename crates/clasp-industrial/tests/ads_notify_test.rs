//! ADS device notifications against a TwinCAT PLC in this process: a
//! change comes well before the next poll, a write comes back by one, a
//! download and a lost connection have them added again, a PLC without
//! sum commands is read instead, and none are left when the bridge stops.

#![cfg(feature = "ads")]

mod ads_support;

use ads_support::device::Plc;
use ads_support::{set, spec, Seen};
use clasp_bridge::Bridge;
use clasp_core::Value;
use serde_json::json;
use std::time::{Duration, Instant};

const PLC: [u8; 6] = [5, 80, 201, 7, 1, 1];

fn options(interval_ms: u64) -> serde_json::Value {
    json!({
        "namespace": "/line",
        "target_net_id": "5.80.201.7.1.1",
        "interval_ms": interval_ms,
        "notify": true,
        "writes": true,
        "timeout_ms": 500,
        "points": [
            {"name": "temp", "source": "MAIN.fTemp"},
            {"name": "count", "source": "MAIN.nCount", "access": "rw"},
            {"name": "amps", "source": "MAIN.stMotor.fAmps"},
            {"name": "setpoint", "source": "0x4040:60", "type": "int16"},
            {"name": "gone", "source": "MAIN.nothing"}
        ]
    })
}

async fn started(plc: &Plc, interval_ms: u64) -> (Box<dyn Bridge>, Seen) {
    let mut bridge =
        clasp_industrial::create_bridge(spec("line", &plc.addr.to_string(), options(interval_ms)))
            .unwrap();
    let mut seen = Seen::start(&mut bridge, "/line").await;
    assert!(
        seen.until(|s| s.at("temp").is_some()
            && s.at("setpoint").is_some()
            && s.at("_quality/gone").is_some()
            && s.state() == Some("up"))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    (bridge, seen)
}

/// Wait for `check`, a few seconds at most.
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

#[tokio::test]
async fn a_change_comes_before_the_next_poll() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    let (mut bridge, mut seen) = started(&plc, 10_000).await;
    // Every point placed, by symbol handle or by its address.
    assert!(eventually(|| plc.notifications() == 4).await);
    assert_eq!(plc.handles(), 3, "one for each symbol");
    // As often as the poll group, in 100 ns.
    assert!(plc.cycles().iter().all(|&c| c == 100_000_000));

    let at = Instant::now();
    plc.set("MAIN.fTemp", &30.5f32.to_le_bytes());
    plc.set("GVL.nSetpoint", &640i16.to_le_bytes());
    plc.set("MAIN.stMotor.fAmps", &4.5f32.to_le_bytes());
    assert!(
        seen.until(|s| s.at("temp") == Some(&Value::Float(30.5))
            && s.at("setpoint") == Some(&Value::Int(640))
            && s.at("amps") == Some(&Value::Float(4.5)))
            .await,
        "{:?}",
        seen.values
    );
    assert!(at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());

    // A write comes back by its notification.
    bridge
        .send(set("/line/count", Value::Int(42)))
        .await
        .unwrap();
    assert!(seen.until(|s| s.at("count") == Some(&Value::Int(42))).await);
    assert!(at.elapsed() < Duration::from_secs(4), "{:?}", at.elapsed());
    assert!(seen.errors.is_empty(), "{:?}", seen.errors);

    bridge.stop().await.unwrap();
    assert!(
        eventually(|| plc.notifications() == 0 && plc.handles() == 0).await,
        "{} notifications, {} handles",
        plc.notifications(),
        plc.handles()
    );
}

#[tokio::test]
async fn a_download_has_them_added_again() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    let (mut bridge, mut seen) = started(&plc, 200).await;
    assert!(eventually(|| plc.notifications() == 4).await);
    // Every symbol moves: the old handles send nothing, and the next poll
    // sees the new version.
    plc.change_program(16);
    plc.set("MAIN.fTemp", &12.25f32.to_le_bytes());
    assert!(
        seen.until(|s| s.at("temp") == Some(&Value::Float(12.25)))
            .await,
        "{:?}",
        seen.values
    );
    assert!(eventually(|| plc.notifications() == 4 && plc.handles() == 3).await);
    let later = Instant::now();
    plc.set("MAIN.fTemp", &13.0f32.to_le_bytes());
    assert!(
        seen.until(|s| s.at("temp") == Some(&Value::Float(13.0)))
            .await
    );
    assert!(later.elapsed() < Duration::from_secs(2));
    bridge.stop().await.unwrap();
    assert!(eventually(|| plc.notifications() == 0 && plc.handles() == 0).await);
}

#[tokio::test]
async fn a_lost_connection_has_them_added_again() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    let (mut bridge, mut seen) = started(&plc, 10_000).await;
    assert!(eventually(|| plc.notifications() == 4).await);
    plc.stop();
    assert!(seen.until(|s| s.state() != Some("up")).await);
    assert_eq!(plc.notifications(), 0, "gone with the connection");
    plc.resume().await;
    assert!(seen.until(|s| s.state() == Some("up")).await);
    assert!(eventually(|| plc.notifications() == 4).await);
    let at = Instant::now();
    plc.set("MAIN.fTemp", &8.5f32.to_le_bytes());
    assert!(
        seen.until(|s| s.at("temp") == Some(&Value::Float(8.5)))
            .await
    );
    assert!(at.elapsed() < Duration::from_secs(2));
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_plc_without_sum_commands_is_read() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    plc.serve_sums(false);
    let (mut bridge, mut seen) = started(&plc, 100).await;
    plc.set("MAIN.fTemp", &19.0f32.to_le_bytes());
    assert!(
        seen.until(|s| s.at("temp") == Some(&Value::Float(19.0)))
            .await
    );
    assert_eq!(plc.notifications(), 0);
    assert!(seen.errors.is_empty(), "{:?}", seen.errors);
    bridge.stop().await.unwrap();
}
