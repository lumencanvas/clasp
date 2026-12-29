use super::*;
use crate::can::target::{Key, Point, Target};
use crate::can::Settings;
use clasp_core::Value;
use serde_json::json;
use tokio::time::{Duration, Instant};

pub(crate) const DBC: &str = r#"VERSION ""

NS_ :

BS_:

BU_: Engine Gateway

BO_ 2364540158 EEC1: 8 Engine
 SG_ ActualTorque : 16|8@1+ (1,-125) [-125|125] "%" Gateway
 SG_ EngineSpeed : 24|16@1+ (0.125,0) [0|8031.875] "rpm" Gateway

BO_ 2566844158 ET1: 8 Engine
 SG_ CoolantTemp : 0|8@1+ (1,-40) [-40|210] "degC" Gateway

BO_ 2566841854 HOURS: 8 Engine
 SG_ EngineTotalHours : 0|32@1+ (0.05,0) [0|210554060.75] "h" Gateway

BO_ 2348810494 TSC1: 8 Gateway
 SG_ OverrideControlMode : 0|2@1+ (1,0) [0|3] "" Engine
 SG_ RequestedSpeed : 8|16@1+ (0.125,0) [0|8031.875] "rpm" Engine

BA_DEF_ BO_ "GenMsgCycleTime" INT 0 10000;
BA_DEF_DEF_ "GenMsgCycleTime" 0;
BA_ "GenMsgCycleTime" BO_ 2364540158 100;
"#;

fn settings() -> Settings {
    Settings::j1939_from_options("can0", &json!({ "dbc": DBC })).unwrap()
}

#[test]
fn identifiers_split_into_priority_group_and_addresses() {
    let eec1 = Id::split(0x0CF0_0400);
    assert_eq!(
        eec1,
        Id {
            priority: 3,
            pgn: 0xF004,
            da: GLOBAL,
            sa: 0
        }
    );
    assert_eq!(eec1.join(), 0x0CF0_0400);
    // TSC1 goes to one node: its destination is not part of its group.
    let tsc1 = Id::split(0x0C00_0003);
    assert_eq!((tsc1.pgn, tsc1.da, tsc1.sa), (0, 0, 3));
    assert_eq!(tsc1.join(), 0x0C00_0003);
    let ask = Id::split(0x18EA_FFF9);
    assert_eq!(
        (ask.priority, ask.pgn, ask.da, ask.sa),
        (6, REQUEST, GLOBAL, 0xF9)
    );
    assert_eq!(pgn(0xEA12), 0xEA00);
    assert_eq!(pgn(0xFECA), 0xFECA);
    let r = request(VI, SERVICE_TOOL);
    assert_eq!(r.id.id, 0x18EA_FFF9);
    assert_eq!(r.data, vec![0xEC, 0xFE, 0x00]);
}

#[test]
fn sources_say_from_which_node_and_whether_to_ask() {
    assert_eq!(address("0x00"), Ok(0));
    assert_eq!(address("249"), Ok(249));
    assert!(address("254").is_err());
    assert!(address("x").is_err());
    assert_eq!(
        Words::parse("HOURS.EngineTotalHours request from 0x03").unwrap(),
        Words {
            base: "HOURS.EngineTotalHours".into(),
            from: Some(3),
            request: true
        }
    );
    assert_eq!(
        Words::parse("61444 24|16@1+ (0.125,0) from 0")
            .unwrap()
            .base,
        "61444 24|16@1+ (0.125,0)"
    );
    assert!(Words::parse("from 0").is_err());

    let s = settings();
    let p = Point::parse("EEC1.EngineSpeed from 0", &s).unwrap();
    assert_eq!(p.key, Key::Pgn(0xF004, Some(0)));
    // Writes go from the gateway's own address.
    assert_eq!(p.send.unwrap().id, 0x0CF0_04F9);
    let p = Point::parse("61444 24|16@1+ (0.125,0)", &s).unwrap();
    assert_eq!(p.key, Key::Pgn(61444, None));
    assert_eq!(p.send.unwrap().id, 0x18F0_04F9);
    // A PDU1 message from a node is sent to that node.
    let p = Point::parse("TSC1.RequestedSpeed from 0", &s).unwrap();
    assert_eq!(p.send.unwrap().id, 0x0C00_00F9);
    let p = Point::parse("TSC1.RequestedSpeed", &s).unwrap();
    assert_eq!(p.send.unwrap().id, 0x0C00_00F9, "the DBC's destination");
    let p = Point::parse("HOURS.EngineTotalHours request", &s).unwrap();
    assert_eq!(p.ask(0xF9), Some((0xFEE5, 0xF9, true)));
    let p = Point::parse("dm1 from 3", &s).unwrap();
    assert!(matches!(p.target, Target::Special(Special::Dm1)));
    assert_eq!(p.key, Key::Pgn(DM1, Some(3)));
    assert_eq!(p.ask(0xF9), None);
    let p = Point::parse("nodes", &s).unwrap();
    assert_eq!(p.ask(0xF9), Some((ADDRESS_CLAIMED, NULL, false)));
    assert!(Point::parse("nodes from 3", &s).is_err());
    assert!(Point::parse("VIN request", &s).is_err());
}

fn cm(size: u16, packets: u8, group: u32) -> [u8; 8] {
    let [lo, hi] = size.to_le_bytes();
    [
        32,
        lo,
        hi,
        packets,
        0xFF,
        group as u8,
        (group >> 8) as u8,
        (group >> 16) as u8,
    ]
}

#[test]
fn long_messages_are_put_back_together() {
    let mut a = Assembler::default();
    let now = Instant::now();
    let from = |sa: u8, pgn: u32| Id {
        priority: 7,
        pgn,
        da: GLOBAL,
        sa,
    };
    let dm1 = [0x04, 0xFF, 0x6E, 0x00, 0x00, 0x01, 0x64, 0x00, 0x01, 0x02];
    // A packet before its announcement is no one's.
    assert_eq!(a.take(from(0, TP_DT), &[1, 0, 0, 0, 0, 0, 0, 0], now), None);
    assert_eq!(a.take(from(0, TP_CM), &cm(10, 2, DM1), now), None);
    // Out of order and once more: still two packets.
    let second = [2, 0x00, 0x01, 0x02, 0xFF, 0xFF, 0xFF, 0xFF];
    assert_eq!(a.take(from(0, TP_DT), &second, now), None);
    assert_eq!(a.take(from(0, TP_DT), &second, now), None);
    // Another node's transfer does not mix in.
    assert_eq!(a.take(from(3, TP_CM), &cm(9, 2, DM1), now), None);
    let first = [1, 0x04, 0xFF, 0x6E, 0x00, 0x00, 0x01, 0x64];
    assert_eq!(
        a.take(from(0, TP_DT), &first, now),
        Some(Whole {
            pgn: DM1,
            sa: 0,
            data: dm1.to_vec()
        })
    );
    // Given up, or gone quiet: dropped.
    assert_eq!(
        a.take(from(3, TP_CM), &[255, 0, 0, 0, 0, 0xCA, 0xFE, 0], now),
        None
    );
    assert_eq!(a.take(from(3, TP_DT), &first, now), None);
    assert_eq!(a.take(from(3, TP_CM), &cm(9, 2, DM1), now), None);
    assert_eq!(a.take(from(3, TP_DT), &first, now), None);
    let later = now + Duration::from_secs(2);
    assert_eq!(a.take(from(3, TP_DT), &second, later), None);
    // A size the packets cannot hold is refused.
    assert_eq!(a.take(from(4, TP_CM), &cm(30, 2, DM1), now), None);
    assert_eq!(a.take(from(4, TP_DT), &first, now), None);
}

fn map(v: &Value) -> &std::collections::HashMap<String, Value> {
    match v {
        Value::Map(m) => m,
        other => panic!("{other:?} is not a map"),
    }
}

#[test]
fn trouble_codes_lamps_names_and_vins() {
    // Malfunction and amber on; SPN 110 FMI 0 three times; an SPN past
    // 16 bits (0x51234) FMI 4.
    let dm = faults(&[0x44, 0xFF, 110, 0, 0, 3, 0x34, 0x12, (5 << 5) | 4, 1]);
    let m = map(&dm);
    assert_eq!(m["malfunction"], Value::Bool(true));
    assert_eq!(m["amber_warning"], Value::Bool(true));
    assert_eq!(m["red_stop"], Value::Bool(false));
    let Value::Array(codes) = &m["codes"] else {
        panic!()
    };
    assert_eq!(map(&codes[0])["spn"], Value::Int(110));
    assert_eq!(map(&codes[0])["count"], Value::Int(3));
    assert_eq!(map(&codes[1])["spn"], Value::Int(0x51234));
    assert_eq!(map(&codes[1])["fmi"], Value::Int(4));
    // None at all, as a quiet node sends it.
    let none = faults(&[0x00, 0xFF, 0, 0, 0, 0, 0xFF, 0xFF]);
    assert_eq!(map(&none)["codes"], Value::Array(vec![]));

    let name: u64 =
        12345 | (145 << 21) | (1 << 32) | (2 << 35) | (3 << 49) | (1 << 56) | (2 << 60) | (1 << 63);
    let node = claim(&name.to_le_bytes()).unwrap();
    let n = map(&node);
    assert_eq!(n["identity"], Value::Int(12345));
    assert_eq!(n["manufacturer"], Value::Int(145));
    assert_eq!(n["ecu_instance"], Value::Int(1));
    assert_eq!(n["function_instance"], Value::Int(2));
    assert_eq!(n["vehicle_system"], Value::Int(3));
    assert_eq!(n["industry_group"], Value::Int(2));
    assert_eq!(n["arbitrary_address"], Value::Bool(true));
    assert_eq!(n["name"], Value::String(format!("{name:016X}")));
    assert_eq!(claim(&[1, 2, 3]), None);

    assert_eq!(vin(b"1FUJGLDR12LM12345*"), Some("1FUJGLDR12LM12345".into()));
    assert_eq!(vin(b"*"), None);
}

#[test]
fn not_available_and_error_values_are_no_values() {
    let s = settings();
    let signal = |text: &str| match Point::parse(text, &s).unwrap().target {
        Target::Signal(source) => source.signal,
        Target::Special(_) => panic!(),
    };
    let coolant = signal("ET1.CoolantTemp");
    assert_eq!(
        flag(&coolant, &[0xFF; 8]),
        Some("the node sends it as not available")
    );
    assert_eq!(
        flag(&coolant, &[0xFE; 8]),
        Some("the node sends it as an error")
    );
    assert_eq!(flag(&coolant, &[0x7D; 8]), None);
    let speed = signal("EEC1.EngineSpeed");
    assert!(flag(&speed, &[0, 0, 0, 0x10, 0xFE, 0, 0, 0]).is_some());
    assert_eq!(flag(&speed, &[0, 0, 0, 0xE0, 0x2E, 0, 0, 0]), None);
    let mode = signal("TSC1.OverrideControlMode");
    assert_eq!(
        flag(&mode, &[3; 8]),
        Some("the node sends it as not available")
    );
    assert_eq!(flag(&mode, &[1; 8]), None);
}
