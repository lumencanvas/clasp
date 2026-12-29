//! The GOOSE gateway against a station's recorded GOOSE, played from a
//! capture as an engineer would away from the substation: points from the
//! station's SCD, states in order with their quality, a stream that falls
//! silent going bad after its time allowed to live, a changed
//! configuration revision refused, a test stream let in only when asked,
//! and a stream with no address learned from its frames.

#![cfg(feature = "iec61850-goose")]

mod goose_support;
#[path = "iec61850_support/seen.rs"]
mod seen;

use clasp_bridge::{Bridge, BridgeSpec};
use clasp_core::Value;
use goose_support::{meas, questionable, record, trip, Act, Event, Scratch, MEAS, STATION, TRIP};
use seen::Seen;
use serde_json::json;

const GENERAL: &str = "/bay/bay1ld0/ptrc1/tr/general";
const POSITION: &str = "/bay/bay1ld0/xcbr1/pos/stval";
const HZ: &str = "/bay/bay2ld0/mmxu1/hz/mag/f";
const HZ_QUALITY: &str = "/bay/_quality/bay2ld0_mmxu1_hz_mag_f";

async fn start(options: serde_json::Value) -> (Box<dyn Bridge>, Seen) {
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "bay".into(),
        protocol: "iec61850-goose".into(),
        addr: String::new(),
        options: Some(options),
        ..Default::default()
    })
    .unwrap();
    let seen = Seen::new(bridge.start().await.unwrap());
    (bridge, seen)
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        other => format!("{other:?}"),
    }
}

#[tokio::test]
async fn a_station_played_from_a_capture() {
    let capture = Scratch::new("station");
    record(
        &capture.0,
        &[
            Event {
                at_ms: 200,
                gocb: TRIP,
                act: Act::State(trip(true, true, 200)),
            },
            Event {
                at_ms: 250,
                gocb: TRIP,
                act: Act::State(trip(true, false, 250)),
            },
            Event {
                at_ms: 300,
                gocb: MEAS,
                act: Act::State(meas(49.9, questionable())),
            },
            Event {
                at_ms: 400,
                gocb: MEAS,
                act: Act::Stop,
            },
        ],
        1500,
    );
    let (mut bridge, mut seen) = start(json!({
        "namespace": "/bay",
        "scl": STATION,
        "capture": capture.0.to_string_lossy(),
    }))
    .await;
    // The trip, then the breaker opening, in order.
    assert!(
        seen.until(|s| s.at(POSITION) == Some(&Value::Int(1))).await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(
        seen.history[GENERAL],
        [Value::Bool(false), Value::Bool(true)]
    );
    assert_eq!(seen.history[POSITION], [Value::Int(2), Value::Int(1)]);
    // The frequency, in doubt when its quality is questionable, then bad
    // once its stream has been silent past its time allowed to live.
    assert!(
        seen.until(|s| text(s.at(HZ_QUALITY)).contains("time allowed to live"))
            .await,
        "{:?}",
        seen.values
    );
    assert_eq!(seen.history[HZ], [Value::Float(50.0), Value::Float(49.9)]);
    assert!(
        seen.history[HZ_QUALITY]
            .iter()
            .any(|q| text(Some(q)).contains("questionable")),
        "{:?}",
        seen.history[HZ_QUALITY]
    );
    // The capture ends; what was counted is in the status.
    assert!(
        seen.until(|s| text(s.status("error").as_ref()).contains("played to its end"))
            .await,
        "{:?}",
        seen.values
    );
    let count = |key: &str| match seen.status(key) {
        Some(Value::Int(n)) => n,
        other => panic!("{key}: {other:?}"),
    };
    assert!(count("frames") > 10, "{:?}", seen.values);
    assert_eq!(count("expiries"), 1);
    assert!(count("changes") >= 5);
    assert_eq!(count("replays"), 0);
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_changed_configuration_and_a_test_stream_are_refused() {
    let capture = Scratch::new("refused");
    record(
        &capture.0,
        &[Event {
            at_ms: 0,
            gocb: TRIP,
            act: Act::Simulation(true),
        }],
        600,
    );
    let (mut bridge, mut seen) = start(json!({
        "namespace": "/bay",
        "scl": STATION,
        "capture": capture.0.to_string_lossy(),
        "streams": [{"gocb": MEAS, "mac": "01-0C-CD-01-00-02", "appid": 2, "conf_rev": 9}],
        "wait_ms": 500,
    }))
    .await;
    let quality = "/bay/_quality/bay1ld0_xcbr1_pos_stval";
    assert!(
        seen.until(|s| text(s.at(HZ_QUALITY)).contains("confRev 3 where 9")
            && text(s.at(quality)).contains("no GOOSE heard"))
            .await,
        "{:?}",
        seen.values
    );
    assert!(seen.at(HZ).is_none());
    assert!(seen.at(POSITION).is_none());
    bridge.stop().await.unwrap();

    // With simulation on, the test stream is taken, and in doubt.
    let (mut bridge, mut seen) = start(json!({
        "namespace": "/bay",
        "scl": STATION,
        "capture": capture.0.to_string_lossy(),
        "simulation": true,
    }))
    .await;
    assert!(
        seen.until(|s| s.at(POSITION) == Some(&Value::Int(2))
            && text(s.at(quality)).contains("test (simulated)"))
            .await,
        "{:?}",
        seen.values
    );
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_stream_with_no_address_is_learned_from_its_frames() {
    let capture = Scratch::new("learned");
    record(
        &capture.0,
        &[Event {
            at_ms: 100,
            gocb: MEAS,
            act: Act::State(meas(50.1, goose_support::good())),
        }],
        400,
    );
    let (mut bridge, mut seen) = start(json!({
        "namespace": "/bay",
        "capture": capture.0.to_string_lossy(),
        "points": [
            {"name": "hz", "source": "BAY2LD0/LLN0.gcbMeas[0.0]q[1]", "unit": "Hz"},
            {"name": "breaker", "source": "BAY1LD0/LLN0$GO$gcbTrip[1]q[2]"},
        ],
    }))
    .await;
    assert!(
        seen.until(|s| s.at("/bay/hz") == Some(&Value::Float(50.1))
            && s.at("/bay/breaker") == Some(&Value::Int(2)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    // A write is refused: GOOSE is listened to, never sent.
    assert!(clasp_industrial::create_bridge(BridgeSpec {
        id: "bay".into(),
        protocol: "iec61850-goose".into(),
        addr: "eth0".into(),
        options: Some(json!({"writes": true, "points": [
            {"name": "trip", "source": "BAY1LD0/LLN0$GO$gcbTrip[0.0]", "access": "readwrite"},
        ]})),
        ..Default::default()
    })
    .is_err());
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_look_at_a_capture_lists_its_streams_and_their_members() {
    let capture = Scratch::new("browse");
    record(&capture.0, &[], 100);
    let spec = BridgeSpec {
        id: "bay".into(),
        protocol: "iec61850-goose".into(),
        addr: String::new(),
        options: Some(json!({ "capture": capture.0.to_string_lossy() })),
        ..Default::default()
    };
    let top = clasp_industrial::browse(&spec, None).await.unwrap();
    let names: Vec<&str> = top.found.iter().map(|f| f.source.as_str()).collect();
    assert_eq!(names, [TRIP, MEAS]);
    let said = top.found[0].description.as_deref().unwrap();
    assert!(said.contains("APPID 0001 to 01-0C-CD-01-00-01"), "{said}");
    assert!(said.contains("3 members"), "{said}");
    assert_eq!(top.found[0].label.as_deref(), Some("BAY1Trip"));

    let members = clasp_industrial::browse(&spec, Some(TRIP)).await.unwrap();
    let shown: Vec<(&str, bool, Option<&Value>)> = members
        .found
        .iter()
        .map(|f| (f.source.as_str(), f.opens, f.value.as_ref()))
        .collect();
    assert_eq!(shown[0].0, "BAY1LD0/LLN0$GO$gcbTrip[0]");
    assert!(shown[0].1, "a whole data object opens");
    assert_eq!(
        shown[1],
        ("BAY1LD0/LLN0$GO$gcbTrip[1]", false, Some(&Value::Int(2)))
    );
    // Shown by place, suggested as a point by block and place.
    assert_eq!(members.found[1].label.as_deref(), Some("[1]"));
    assert_eq!(members.found[1].name, "gcbtrip_1");
    assert!(members.found[2]
        .description
        .as_deref()
        .unwrap()
        .contains("quality"));
    let parts = clasp_industrial::browse(&spec, Some("BAY1LD0/LLN0$GO$gcbTrip[0]"))
        .await
        .unwrap();
    assert_eq!(parts.found[0].source, "BAY1LD0/LLN0$GO$gcbTrip[0.0]");
    assert_eq!(parts.found[0].name, "gcbtrip_0_0");
    assert_eq!(parts.found[0].value, Some(Value::Bool(false)));
}
