//! The ADS gateway against a TwinCAT PLC in this process: symbols by
//! name, typed by the PLC, strings, members, elements and whole arrays,
//! locations, refusals alone, writes in the symbol's own type, a program
//! download that moves every symbol (and a write that comes before any
//! read sees it), a PLC without sum commands, and a PLC that goes away and
//! comes back.

#![cfg(feature = "ads")]

mod ads_support;

use ads_support::device::Plc;
use ads_support::{set, spec, Seen};
use clasp_core::Value;
use serde_json::json;

const PLC: [u8; 6] = [5, 80, 201, 7, 1, 1];

fn points() -> serde_json::Value {
    json!([
        {"name": "temp", "source": "MAIN.fTemp", "unit": "C"},
        {"name": "run", "source": "MAIN.bRun", "access": "rw"},
        {"name": "count", "source": "MAIN.nCount", "access": "rw"},
        {"name": "label", "source": "MAIN.sName", "access": "rw"},
        {"name": "speeds", "source": "MAIN.aSpeeds", "access": "rw"},
        {"name": "speed2", "source": "MAIN.aSpeeds[2]", "access": "rw"},
        {"name": "amps", "source": "MAIN.stMotor.fAmps"},
        {"name": "on", "source": "main.stmotor.bon", "access": "rw"},
        {"name": "setpoint", "source": "0x4040:60", "type": "int16", "access": "rw"},
        {"name": "wide", "source": "GVL.wsLabel"},
        {"name": "motor", "source": "MAIN.stMotor"},
        {"name": "gone", "source": "MAIN.nothing"}
    ])
}

#[tokio::test]
async fn a_twincat_plc_reads_writes_and_comes_back() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    let mut bridge = clasp_industrial::create_bridge(spec(
        "line",
        &plc.addr.to_string(),
        json!({
            "namespace": "/line",
            "target_net_id": "5.80.201.7.1.1",
            "interval_ms": 50,
            "writes": true,
            "timeout_ms": 500,
            "points": points(),
        }),
    ))
    .unwrap();
    let mut seen = Seen::start(&mut bridge, "/line").await;
    assert!(
        seen.until(|s| s.at("temp").is_some()
            && s.at("_quality/gone").is_some()
            && s.at("_quality/motor").is_some()
            && s.state() == Some("up"))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(seen.at("temp"), Some(&Value::Float(21.5)));
    assert_eq!(seen.at("run"), Some(&Value::Bool(true)));
    assert_eq!(seen.at("count"), Some(&Value::Int(7)));
    assert_eq!(seen.at("label"), Some(&Value::String("Line 1".into())));
    assert_eq!(
        seen.at("speeds"),
        Some(&Value::Array((1..=4).map(Value::Int).collect()))
    );
    assert_eq!(seen.at("speed2"), Some(&Value::Int(3)));
    assert_eq!(seen.at("amps"), Some(&Value::Float(3.25)));
    assert_eq!(seen.at("on"), Some(&Value::Bool(true)));
    assert_eq!(seen.at("setpoint"), Some(&Value::Int(500)));
    assert_eq!(seen.at("wide"), Some(&Value::String("Ventil".into())));
    assert!(
        seen.quality("gone").contains("no such symbol"),
        "{}",
        seen.quality("gone")
    );
    assert!(
        seen.quality("motor").contains("Name.Member"),
        "{}",
        seen.quality("motor")
    );
    assert!(seen.at("_quality/temp").is_none());

    for (name, value) in [
        ("run", Value::Bool(false)),
        ("count", Value::Int(-9)),
        ("label", Value::String("Line 2".into())),
        ("speed2", Value::Float(30.0)),
        ("on", Value::Int(0)),
        ("setpoint", Value::Int(650)),
    ] {
        bridge
            .send(set(&format!("/line/{name}"), value))
            .await
            .unwrap();
    }
    assert!(
        seen.until(|s| s.at("run") == Some(&Value::Bool(false))
            && s.at("count") == Some(&Value::Int(-9))
            && s.at("label") == Some(&Value::String("Line 2".into()))
            && s.at("speed2") == Some(&Value::Int(30))
            && s.at("on") == Some(&Value::Bool(false))
            && s.at("setpoint") == Some(&Value::Int(650)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(plc.get("MAIN.nCount"), (-9i32).to_le_bytes());
    assert_eq!(&plc.get("MAIN.sName")[..7], b"Line 2\0");
    assert_eq!(plc.get("MAIN.aSpeeds")[4..6], 30i16.to_le_bytes());
    assert_eq!(plc.get("GVL.nSetpoint"), 650i16.to_le_bytes());
    assert!(seen.errors.is_empty(), "{:?}", seen.errors);

    // A whole array is written as a list of as many.
    bridge
        .send(set(
            "/line/speeds",
            Value::Array([5, 6, 7, 8].map(Value::Int).to_vec()),
        ))
        .await
        .unwrap();
    assert!(seen.until(|s| s.at("speed2") == Some(&Value::Int(7))).await);
    // A value the symbol's type cannot hold is refused before it is sent,
    // and so is text too long for the string.
    bridge
        .send(set("/line/setpoint", Value::Int(70_000)))
        .await
        .unwrap();
    assert!(seen.until(|s| !s.errors.is_empty()).await);
    assert!(seen.errors[0].contains("32767"), "{:?}", seen.errors);
    bridge
        .send(set("/line/label", Value::String("x".repeat(21))))
        .await
        .unwrap();
    assert!(seen.until(|s| s.errors.len() > 1).await);
    assert_eq!(plc.get("GVL.nSetpoint"), 650i16.to_le_bytes());
    assert_eq!(&plc.get("MAIN.sName")[..7], b"Line 2\0");

    // The PLC goes away: down, then up again when it is back.
    plc.stop();
    assert!(seen.until(|s| s.state() == Some("down")).await);
    plc.set("MAIN.nCount", &42i32.to_le_bytes());
    plc.resume().await;
    assert!(
        seen.until(|s| s.state() == Some("up") && s.at("count") == Some(&Value::Int(42)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_download_that_moves_every_symbol_is_followed() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    let mut bridge = clasp_industrial::create_bridge(spec(
        "moved",
        &plc.addr.to_string(),
        json!({
            "namespace": "/moved",
            "interval_ms": 50,
            "writes": true,
            "points": [
                {"name": "count", "source": "MAIN.nCount", "access": "rw"},
                {"name": "temp", "source": "MAIN.fTemp"}
            ],
        }),
    ))
    .unwrap();
    let mut seen = Seen::start(&mut bridge, "/moved").await;
    assert!(
        seen.until(|s| s.at("count") == Some(&Value::Int(7))).await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // Every symbol 100 bytes on; where nCount was now holds what was 100
    // bytes before it, zeros.
    plc.change_program(100);
    plc.set("MAIN.nCount", &8i32.to_le_bytes());
    assert!(
        seen.until(|s| s.at("count") == Some(&Value::Int(8))).await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(seen.at("temp"), Some(&Value::Float(21.5)));
    bridge
        .send(set("/moved/count", Value::Int(11)))
        .await
        .unwrap();
    assert!(seen.until(|s| s.at("count") == Some(&Value::Int(11))).await);
    assert_eq!(plc.get("MAIN.nCount"), 11i32.to_le_bytes());
    assert!(seen.errors.is_empty(), "{:?}", seen.errors);
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_write_after_a_download_goes_where_the_symbol_now_is() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    let mut bridge = clasp_industrial::create_bridge(spec(
        "after",
        &plc.addr.to_string(),
        json!({
            "namespace": "/after",
            // No poll between the download and the write.
            "interval_ms": 600_000,
            "writes": true,
            "points": [{"name": "count", "source": "MAIN.nCount", "access": "rw"}],
        }),
    ))
    .unwrap();
    let mut seen = Seen::start(&mut bridge, "/after").await;
    assert!(seen.until(|s| s.at("count") == Some(&Value::Int(7))).await);
    // nCount was at 8; now it is at 108, and 8 is another variable's.
    plc.change_program(100);
    bridge
        .send(set("/after/count", Value::Int(11)))
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while plc.get("MAIN.nCount") != 11i32.to_le_bytes() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{:?} {:?}",
            plc.get("MAIN.nCount"),
            seen.errors
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(plc.raw(8, 4), [0; 4], "the old place is left alone");
    // The handle is released after the write lands: wait for it.
    while plc.handles() != 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "every handle is given back: {} held",
            plc.handles()
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_plc_without_sum_commands_is_read_one_at_a_time() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    plc.serve_sums(false);
    let mut bridge = clasp_industrial::create_bridge(spec(
        "single",
        &plc.addr.to_string(),
        json!({
            "namespace": "/single",
            "interval_ms": 50,
            "points": points(),
        }),
    ))
    .unwrap();
    let mut seen = Seen::start(&mut bridge, "/single").await;
    assert!(
        seen.until(|s| s.at("wide").is_some() && s.at("_quality/gone").is_some())
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(seen.at("temp"), Some(&Value::Float(21.5)));
    assert_eq!(seen.at("amps"), Some(&Value::Float(3.25)));
    assert!(seen.quality("gone").contains("no such symbol"));
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn sources_that_are_not_symbols_are_refused_before_starting() {
    let refused = |points: serde_json::Value| {
        clasp_industrial::create_bridge(spec("x", "127.0.0.1", json!({ "points": points })))
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default()
    };
    let why = refused(json!([{"name": "x", "source": "MAIN.a b"}]));
    assert!(why.contains("not in a TwinCAT symbol"), "{why}");
    let why = refused(json!([{"name": "x", "source": "0x4020:10"}]));
    assert!(why.contains("give the point a type"), "{why}");
    let why = refused(json!([{"name": "x", "source": "MAIN.f", "order": "CDAB"}]));
    assert!(why.contains("no order"), "{why}");
    let why = refused(json!([{"name": "x", "source": "MAIN.f", "type": "bcd16"}]));
    assert!(why.contains("register"), "{why}");
    let why = clasp_industrial::create_bridge(spec(
        "x",
        "127.0.0.1",
        json!({"ams_net_id": "10.0.0.5.1.1.1", "points": []}),
    ))
    .err()
    .map(|e| e.to_string())
    .unwrap_or_default();
    assert!(why.contains("six numbers"), "{why}");
    let unknown = clasp_industrial::create_bridge(spec("x", "127.0.0.1", json!({"slot": 1})));
    assert!(unknown.is_err());
}
