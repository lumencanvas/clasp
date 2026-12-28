use super::*;
use serde_json::json;

const STATION: &str = include_str!("../../../examples/goose_station.scd");

fn good() -> Mms {
    Mms::BitString {
        unused: 3,
        bytes: vec![0, 0],
    }
}

#[test]
fn a_station_file_gives_every_streams_members_and_addresses() {
    let options = with_scl(&json!({ "scl": STATION })).unwrap();
    let points: Vec<(String, String, Option<String>)> = options["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["name"].as_str().unwrap().to_string(),
                p["source"].as_str().unwrap().to_string(),
                p["unit"].as_str().map(String::from),
            )
        })
        .collect();
    assert_eq!(
        points,
        [
            (
                "bay1ld0_ptrc1_tr_general".into(),
                "BAY1LD0/LLN0$GO$gcbTrip[0.0]q[0.1]".into(),
                None
            ),
            (
                "bay1ld0_xcbr1_pos_stval".into(),
                "BAY1LD0/LLN0$GO$gcbTrip[1]q[2]".into(),
                None
            ),
            (
                "bay2ld0_mmxu1_hz_mag_f".into(),
                "BAY2LD0/LLN0$GO$gcbMeas[0.0]q[1]".into(),
                Some("Hz".into())
            ),
        ]
    );
    assert_eq!(
        options["points"][2]["address"], "bay2ld0/mmxu1/hz/mag/f",
        "{options}"
    );
    let settings = Settings::from_options("eth0", &options).unwrap();
    let trip = settings.stream("BAY1LD0/LLN0$GO$gcbTrip").unwrap();
    assert_eq!(trip.mac.unwrap().to_string(), "01-0C-CD-01-00-01");
    assert_eq!((trip.appid, trip.conf_rev), (Some(1), Some(1)));
    assert_eq!(
        settings.stream("BAY2LD0/LLN0$GO$gcbMeas").unwrap().conf_rev,
        Some(3)
    );

    // One IED; streams the options give win; points listed are kept.
    let options = with_scl(&json!({
        "scl": STATION,
        "ied": "BAY2",
        "streams": [{"gocb": "BAY2LD0/LLN0.gcbMeas", "conf_rev": 9}],
        "points": [{"name": "hz", "source": "BAY2LD0/LLN0$GO$gcbMeas[0.0]"}],
    }))
    .unwrap();
    assert_eq!(options["points"].as_array().unwrap().len(), 1);
    let streams = options["streams"].as_array().unwrap();
    assert_eq!(streams.len(), 1, "{streams:?}");
    assert_eq!(streams[0]["conf_rev"], 9);
    assert!(with_scl(&json!({"scl": STATION, "ied": "BAY9"}))
        .unwrap_err()
        .contains("no IED \"BAY9\""));
}

#[test]
fn a_members_value_comes_with_its_quality() {
    let member = |s: &str| Member::parse(s).unwrap();
    let values = vec![
        Mms::Structure(vec![Mms::Boolean(true), good()]),
        Mms::BitString {
            unused: 6,
            bytes: vec![0x40],
        },
        Mms::BitString {
            unused: 3,
            bytes: vec![0b1100_0000, 0],
        },
    ];
    assert_eq!(
        value(&member("A/LLN0$GO$g[0.0]q[0.1]"), &values),
        Reading::Good(Value::Bool(true))
    );
    // Questionable is uncertain; invalid bad.
    assert!(matches!(
        value(&member("A/LLN0$GO$g[1]q[2]"), &values),
        Reading::Uncertain(Value::Int(1), _)
    ));
    let invalid = vec![
        Mms::Integer(3),
        Mms::BitString {
            unused: 3,
            bytes: vec![0b0100_0000, 0],
        },
    ];
    assert!(matches!(
        value(&member("A/LLN0$GO$g[0]q[1]"), &invalid),
        Reading::Bad(_)
    ));
    // A member the data set does not send.
    let Reading::Bad(why) = value(&member("A/LLN0$GO$g[5]"), &values) else {
        panic!()
    };
    assert!(why.contains("sends 3 members"), "{why}");
}

#[test]
fn goose_points_are_read_only() {
    let point = |access: &str| PointConfig {
        name: "p".into(),
        source: "A/LLN0$GO$g[0]".into(),
        access: Some(access.into()),
        ..Default::default()
    };
    assert_eq!(
        GooseSources.resolve(&point("read"), None, Access::Read),
        Ok(None)
    );
    assert!(GooseSources
        .resolve(&point("readwrite"), None, Access::ReadWrite)
        .unwrap_err()
        .contains("read only"));
}

#[test]
fn a_test_stream_is_in_doubt_and_one_needing_commissioning_is_bad() {
    let options = json!({"points": [
        {"name": "a", "source": "A/LLN0$GO$g[0]"},
        {"name": "b", "source": "B/LLN0$GO$h[0]"},
    ]});
    let device = Device::build(&options, &GooseSources, OPTIONS, "/goose").unwrap();
    let mut d =
        GooseDriver::new(Settings::from_options("eth0", &options).unwrap(), &device).unwrap();
    assert_eq!(d.streams.len(), 2);
    let mut out = Vec::new();
    let state = |simulated, commissioning| Heard::State {
        stream: 0,
        values: vec![Mms::Integer(7)],
        simulated,
        commissioning,
    };
    d.take(state(true, false), &mut out).unwrap();
    assert!(matches!(&out[0], (0, Reading::Uncertain(Value::Int(7), w)) if w.contains("test")));
    out.clear();
    d.take(state(false, true), &mut out).unwrap();
    assert!(matches!(&out[0], (0, Reading::Bad(w)) if w.contains("ndsCom")));
    // The stream not heard is bad once the wait is over; the heard one not.
    out.clear();
    d.unheard(&mut out);
    assert_eq!(out.len(), 1);
    assert!(
        matches!(&out[0], (1, Reading::Bad(w)) if w.contains("no GOOSE heard from B/LLN0$GO$h"))
    );
    assert!(matches!(
        d.take(Heard::Ended("gone".into()), &mut out),
        Err(DriverError::Link(_))
    ));
}
