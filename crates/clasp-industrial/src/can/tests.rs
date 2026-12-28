use super::*;
use clasp_core::Value;

pub(crate) const DBC: &str = r#"VERSION ""

NS_ :

BS_:

BU_: ECU Gateway

BO_ 256 EngineData: 8 ECU
 SG_ EngineSpeed : 0|16@1+ (0.25,0) [0|16383.75] "rpm" Gateway
 SG_ CoolantTemp : 16|8@1+ (1,-40) [-40|215] "degC" Gateway
 SG_ Running : 24|1@1+ (1,0) [0|1] "" Gateway
 SG_ Gear : 28|4@1+ (1,0) [0|15] "" Gateway
 SG_ Torque : 39|12@0- (0.5,0) [-1024|1023.5] "Nm" Gateway

BO_ 2566844926 Dash: 8 Gateway
 SG_ Mode M : 0|8@1+ (1,0) [0|0] "" ECU
 SG_ Fuel m1 : 8|8@1+ (0.5,0) [0|100] "%" ECU
 SG_ Odometer m2 : 8|32@1+ (0.1,0) [0|0] "km" ECU

CM_ SG_ 256 EngineSpeed "Crankshaft speed";
BA_DEF_ BO_ "GenMsgCycleTime" INT 0 10000;
BA_DEF_DEF_ "GenMsgCycleTime" 0;
BA_ "GenMsgCycleTime" BO_ 256 100;
VAL_ 256 Gear 0 "P" 1 "R" 2 "N" 3 "D" ;
"#;

fn db() -> Database {
    Database::parse(DBC).unwrap()
}

fn signal(name: &str) -> signal::Signal {
    Source::parse(name, Some(&db())).unwrap().signal
}

#[test]
fn a_dbc_file_s_messages_and_signals() {
    let db = db();
    assert_eq!(db.messages.len(), 2);
    let engine = db.message("EngineData").unwrap();
    assert_eq!(
        engine.frame,
        FrameId {
            id: 0x100,
            extended: false
        }
    );
    assert_eq!(engine.cycle_ms, Some(100));
    let dash = db.message("0x18FEF1FE").unwrap();
    assert_eq!(
        dash.frame,
        FrameId {
            id: 0x18FEF1FE,
            extended: true
        }
    );
    assert_eq!(dash.cycle_ms, None);
    let points = db.points();
    assert_eq!(points.len(), 8);
    let speed = &points[0];
    assert_eq!(speed.name, "enginedata_enginespeed");
    assert_eq!(speed.address.as_deref(), Some("enginedata/enginespeed"));
    assert_eq!(speed.source, "EngineData.EngineSpeed");
    assert_eq!(speed.unit.as_deref(), Some("rpm"));
    assert_eq!(speed.range, Some([0.0, 16383.75]));
    assert_eq!(speed.description.as_deref(), Some("Crankshaft speed"));
    // A range of 0 to 0 is none.
    assert_eq!(points[7].range, None);
    assert!(Source::parse("EngineData.Nope", Some(&db))
        .unwrap_err()
        .contains("no signal"));
    assert!(Source::parse("Nope.Speed", Some(&db))
        .unwrap_err()
        .contains("no message"));
    assert!(Source::parse("EngineData.EngineSpeed", None)
        .unwrap_err()
        .contains("no dbc"));
}

#[test]
fn signals_in_both_byte_orders() {
    let mut data = [0u8; 8];
    data[0] = 0x40;
    data[1] = 0x1F;
    data[2] = 130;
    data[3] = 0x31;
    assert_eq!(
        signal("EngineData.EngineSpeed").decode(&data),
        Some(Value::Float(2000.0))
    );
    assert_eq!(
        signal("EngineData.CoolantTemp").decode(&data),
        Some(Value::Int(90))
    );
    assert_eq!(
        signal("EngineData.Running").decode(&data),
        Some(Value::Bool(true))
    );
    assert_eq!(
        signal("EngineData.Gear").decode(&data),
        Some(Value::String("D".into()))
    );
    // Motorola: byte 4 then the top nibble of byte 5, signed.
    let torque = signal("EngineData.Torque");
    let bits = torque.encode(&Value::Float(-100.0)).unwrap();
    torque.layout.put(&mut data, bits);
    assert_eq!((data[4], data[5] >> 4), (0xF3, 0x8));
    assert_eq!(torque.decode(&data), Some(Value::Float(-100.0)));
    // The other signals are left as they were.
    assert_eq!(
        signal("EngineData.EngineSpeed").decode(&data),
        Some(Value::Float(2000.0))
    );
    assert!(torque
        .encode(&Value::Float(0.3))
        .unwrap_err()
        .contains("step"));
    assert!(torque
        .encode(&Value::Float(2000.0))
        .unwrap_err()
        .contains("range"));
    let gear = signal("EngineData.Gear");
    assert_eq!(gear.encode(&Value::String("r".into())).unwrap(), 1);
    assert_eq!(gear.encode(&Value::Int(2)).unwrap(), 2);
    assert!(gear
        .encode(&Value::String("X".into()))
        .unwrap_err()
        .contains("P, R, N, D"));
    let written = Source::parse("0x123 8|16@1- (0.1,0)", None).unwrap();
    assert_eq!(
        written.frame,
        FrameId {
            id: 0x123,
            extended: false
        }
    );
    let mut data = [0u8; 8];
    written.signal.layout.put(
        &mut data,
        written.signal.encode(&Value::Float(-1.5)).unwrap(),
    );
    assert_eq!(&data[1..3], &[0xF1, 0xFF]);
    assert_eq!(written.signal.decode(&data), Some(Value::Float(-1.5)));
    assert!(Source::parse("0x123 60|16@1+", None)
        .unwrap_err()
        .contains("does not fit"));
    assert!(Source::parse("0x123 8x16", None).is_err());
}

#[test]
fn multiplexed_signals_and_identifiers() {
    let fuel = signal("Dash.Fuel");
    let odo = signal("Dash.Odometer");
    assert_eq!(fuel.mux, signal::Mux::When(1));
    assert_eq!(odo.mux, signal::Mux::When(2));
    assert_eq!(
        frame_id("0x123").unwrap(),
        FrameId {
            id: 0x123,
            extended: false
        }
    );
    assert_eq!(
        frame_id("291").unwrap(),
        FrameId {
            id: 0x123,
            extended: false
        }
    );
    assert_eq!(
        frame_id("0x100x").unwrap(),
        FrameId {
            id: 0x100,
            extended: true
        }
    );
    assert_eq!(
        frame_id("0x98FEF1FE").unwrap(),
        FrameId {
            id: 0x18FEF1FE,
            extended: true
        }
    );
    assert!(frame_id("0x3FFFFFFF").is_err());
    assert!(frame_id("speed").is_err());
}

#[test]
fn slcan_lines() {
    use slcan::{format, parse};
    let frame = Frame {
        id: FrameId {
            id: 0x123,
            extended: false,
        },
        data: vec![0xDE, 0xAD, 0xBE, 0xEF],
        remote: false,
    };
    assert_eq!(format(&frame), "t1234DEADBEEF\r");
    assert_eq!(parse(b"t1234DEADBEEF"), Some(Heard::Frame(frame)));
    let ext = Frame {
        id: FrameId {
            id: 0x18FEF1FE,
            extended: true,
        },
        data: vec![0xAB],
        remote: false,
    };
    assert_eq!(format(&ext), "T18FEF1FE1AB\r");
    // A timestamp after the data is left.
    assert_eq!(parse(b"T18FEF1FE1AB1234"), Some(Heard::Frame(ext)));
    assert!(matches!(parse(b"r1230"), Some(Heard::Frame(f)) if f.remote));
    assert_eq!(parse(b"z"), Some(Heard::Sent));
    assert_eq!(parse(b""), Some(Heard::Ok));
    assert_eq!(parse(b"t12"), None);
    assert_eq!(parse(b"t1239"), None);
}

#[test]
fn settings_and_interfaces() {
    let s = Settings::from_options("can0", &serde_json::json!({})).unwrap();
    assert_eq!(s.interface, Interface::Socket("can0".into()));
    let s =
        Settings::from_options("/dev/ttyACM0", &serde_json::json!({"bitrate": 250000})).unwrap();
    assert_eq!(s.interface, Interface::Serial("/dev/ttyACM0".into()));
    assert_eq!(s.describe(), "can slcan /dev/ttyACM0 at 250 kbit/s");
    assert_eq!(
        Settings::from_options("COM3", &serde_json::json!({}))
            .unwrap()
            .interface,
        Interface::Serial("COM3".into())
    );
    assert_eq!(
        Settings::from_options("tcp://10.0.0.5:4001", &serde_json::json!({}))
            .unwrap()
            .interface,
        Interface::Tcp("10.0.0.5:4001".into())
    );
    assert!(Settings::from_options("tcp://10.0.0.5", &serde_json::json!({})).is_err());
    assert!(
        Settings::from_options("/dev/x", &serde_json::json!({"bitrate": 333333}))
            .unwrap_err()
            .contains("kbit")
    );
    assert!(Settings::from_options("", &serde_json::json!({})).is_err());
    let s = Settings::from_options("can0", &serde_json::json!({"dbc": DBC})).unwrap();
    assert_eq!(s.stale_after(Some(100)), Some(Duration::from_millis(300)));
    assert_eq!(s.stale_after(None), None);
    let s = Settings::from_options("can0", &serde_json::json!({"stale_ms": 0})).unwrap();
    assert_eq!(s.stale_after(Some(100)), None);
    assert!(Settings::from_options("can0", &serde_json::json!({"dbc": "BO_ nonsense"})).is_err());
}
