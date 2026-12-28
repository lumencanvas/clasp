use super::*;
use clasp_core::Value;
use mbus_kit::master::Heard;
use serde_json::json;
use std::collections::HashMap;

#[path = "../../tests/mbus_support/mod.rs"]
pub(super) mod sim;

fn device(points: serde_json::Value) -> Device {
    let options = with_defaults(&json!({ "points": points }));
    let mut device = Device::build(&options, &MbusSources, OPTIONS, "/mbus").unwrap();
    for point in &mut device.points {
        if point.unit.is_none() {
            point.unit = unit_of(&point.source);
        }
    }
    device
}

fn driver(points: serde_json::Value) -> MbusDriver {
    let settings = Settings::from_options("tcp://127.0.0.1:1", &json!({})).unwrap();
    MbusDriver::new(settings, &device(points)).unwrap()
}

fn heat() -> sim::Meter {
    sim::Meter::new(1, 12_345_678, b"KAM", 0x04, sim::Model::Heat)
}

fn complete(frames: Vec<Vec<u8>>) -> ReadOut {
    ReadOut {
        frames,
        outcome: Outcome::Complete,
    }
}

#[test]
fn a_heat_meter_s_records_by_their_words() {
    let t = Telegrams::from_frames(&heat().readout());
    assert_eq!(t.primary, Some(1));
    assert_eq!(t.meter.and_then(|m| m.id_number()), Some(12_345_678));
    assert_eq!(t.status, Some(0));
    assert_eq!(t.cut, None);
    let keys: Vec<&str> = t.records.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "fabrication number",
            "energy",
            "volume",
            "power",
            "volume flow",
            "flow temperature",
            "return temperature",
            "temperature difference",
            "operating time",
            "date and time",
            "energy storage 1",
            "date storage 1",
            "power maximum",
            "error flags",
        ]
    );
    let energy = t.find(&What::Record("energy".into())).unwrap();
    assert_eq!(
        energy.value,
        Val::Number {
            value: 12_346_000.0,
            unit: Some("Wh".into()),
            whole: true
        }
    );
    let flow = t.find(&What::Record("flow temperature".into())).unwrap();
    assert_eq!(
        flow.value,
        Val::Number {
            value: 70.15,
            unit: Some("°C".into()),
            whole: false
        }
    );
    assert_eq!(
        t.find(&What::Record("date and time".into())).unwrap().value,
        Val::Text("2026-12-28T14:30".into())
    );
    assert_eq!(
        t.find(&What::Index(11)).unwrap().value,
        Val::Text("2026-12-01".into())
    );
}

#[test]
fn values_in_one_unit_per_quantity_or_the_point_s() {
    let d = driver(json!([
        {"name": "energy", "source": "1 energy"},
        {"name": "energy_mwh", "source": "1 energy", "unit": "MWh"},
        {"name": "volume", "source": "1 volume"},
        {"name": "volume_l", "source": "1 volume", "unit": "l"},
        {"name": "power", "source": "1 power"},
        {"name": "flow", "source": "1 flow"},
        {"name": "flow_temp", "source": "1 flow_temperature"},
        {"name": "dt", "source": "1 temperature difference"},
        {"name": "hours", "source": "1 operating time"},
        {"name": "clock", "source": "1 date and time"},
        {"name": "last_month", "source": "1 energy storage 1"},
        {"name": "peak", "source": "1 power max"},
        {"name": "fab", "source": "1 fabrication number"},
        {"name": "flags", "source": "1 error flags"},
        {"name": "by_place", "source": "1 record 1"},
        {"name": "by_place_kwh", "source": "1 record 1", "unit": "kWh"},
        {"name": "status", "source": "1 status"},
        {"name": "who", "source": "1 meter"},
    ]));
    let read = complete(heat().readout());
    let got: HashMap<usize, Reading> = d
        .readings(Meter::Primary(1), &read, &(0..18).collect::<Vec<_>>())
        .into_iter()
        .collect();
    let good = |i: usize| match &got[&i] {
        Reading::Good(v) => v.clone(),
        other => panic!("point {i}: {other:?}"),
    };
    assert_eq!(good(0), Value::Float(12_346.0));
    assert_eq!(good(1), Value::Float(12.346));
    assert_eq!(good(2), Value::Float(456.799));
    assert_eq!(good(3), Value::Float(456_799.0));
    assert_eq!(good(4), Value::Float(12.5));
    assert_eq!(good(5), Value::Float(0.85));
    assert_eq!(good(6), Value::Float(70.15));
    assert_eq!(good(7), Value::Float(24.95));
    assert_eq!(good(8), Value::Float(8760.0));
    assert_eq!(good(9), Value::String("2026-12-28T14:30".into()));
    assert_eq!(good(10), Value::Float(12_000.0));
    assert_eq!(good(11), Value::Float(18.0));
    assert_eq!(good(12), Value::Int(12_345_679));
    assert_eq!(good(13), Value::Int(0));
    // By its place, in the meter's own unit unless the point names one.
    assert_eq!(good(14), Value::Int(12_346_000));
    assert_eq!(good(15), Value::Float(12_346.0));
    let Value::Map(status) = good(16) else {
        panic!()
    };
    assert_eq!(status["application"], Value::String("ok".into()));
    assert_eq!(status["permanent_error"], Value::Bool(false));
    let Value::Map(who) = good(17) else { panic!() };
    assert_eq!(who["id"], Value::String("12345678".into()));
    assert_eq!(who["manufacturer"], Value::String("KAM".into()));
    assert_eq!(who["medium"], Value::String("heat (outlet)".into()));
    assert_eq!(who["address"], Value::Int(1));
}

#[test]
fn gigajoules_become_kilowatt_hours() {
    let d = driver(json!([{"name": "e", "source": "55667788 energy"}]));
    let mut meter = sim::Meter::new(0, 55_667_788, b"SEN", 0x04, sim::Model::Gigajoules);
    let got = d.readings(
        Meter::Secondary(55_667_788),
        &complete(meter.readout()),
        &[0],
    );
    let Reading::Good(Value::Float(kwh)) = got[0].1 else {
        panic!("{got:?}")
    };
    assert!((kwh - 1000.0).abs() < 1e-9, "{kwh}");
}

#[test]
fn a_meter_in_trouble_and_records_that_are_not_values() {
    let d = driver(json!([
        {"name": "volume", "source": "3 volume"},
        {"name": "energy", "source": "3 energy"},
        {"name": "flow_temp", "source": "3 flow temperature"},
        {"name": "power", "source": "3 power"},
        {"name": "status", "source": "3 status"},
    ]));
    let mut meter = sim::Meter::new(3, 11_223_344, b"ELS", 0x03, sim::Model::Faulty);
    let got = d.readings(
        Meter::Primary(3),
        &complete(meter.readout()),
        &[0, 1, 2, 3, 4],
    );
    assert_eq!(
        got[0].1,
        Reading::Uncertain(
            Value::Float(99.0),
            "the meter reports a temporary error".into()
        )
    );
    assert!(
        matches!(&got[1].1, Reading::Bad(why) if why.contains("error code")),
        "{:?}",
        got[1]
    );
    assert_eq!(
        got[2].1,
        Reading::Bad("the meter flags the record: data error".into())
    );
    assert_eq!(
        got[3].1,
        Reading::Bad("meter 3 sends no power record".into())
    );
    // The status is what the meter says: never in doubt.
    let Reading::Good(Value::Map(status)) = &got[4].1 else {
        panic!("{:?}", got[4])
    };
    assert_eq!(status["temporary_error"], Value::Bool(true));
}

#[test]
fn a_meter_that_does_not_answer() {
    let d = driver(json!([
        {"name": "a", "source": "9 energy"},
        {"name": "b", "source": "9 volume"},
    ]));
    let read = ReadOut {
        frames: Vec::new(),
        outcome: Outcome::NoReply {
            heard: Heard::Nothing,
        },
    };
    let got = d.readings(Meter::Primary(9), &read, &[0, 1]);
    for (_, reading) in got {
        assert_eq!(
            reading,
            Reading::Bad("meter 9 does not answer: heard nothing".into())
        );
    }
}

#[test]
fn a_second_telegram_and_a_limit() {
    let d = driver(json!([
        {"name": "now", "source": "2 volume"},
        {"name": "then", "source": "2 volume storage 1"},
    ]));
    let mut water = sim::Meter::new(2, 87_654_321, b"ZRI", 0x07, sim::Model::Water);
    let frames = water.readout();
    assert_eq!(frames.len(), 2);
    let got = d.readings(Meter::Primary(2), &complete(frames.clone()), &[0, 1]);
    assert_eq!(got[0].1, Reading::Good(Value::Float(123.457)));
    assert_eq!(got[1].1, Reading::Good(Value::Float(120.0)));
    let first = ReadOut {
        frames: frames[..1].to_vec(),
        outcome: Outcome::LimitReached,
    };
    let got = d.readings(Meter::Primary(2), &first, &[1]);
    assert_eq!(
        got[0].1,
        Reading::Bad(
            "meter 2 sent no volume storage 1 record: telegram limit reached, the meter has more records"
                .into()
        )
    );
}

#[test]
fn points_grouped_by_meter_and_poll_group() {
    let options = with_defaults(&json!({
        "groups": {"slow": 600000},
        "points": [
            {"name": "a", "source": "1 energy"},
            {"name": "b", "source": "2 volume"},
            {"name": "c", "source": "1 volume"},
            {"name": "d", "source": "1 status", "group": "slow"},
        ]
    }));
    let device = Device::build(&options, &MbusSources, OPTIONS, "/mbus").unwrap();
    assert_eq!(device.groups[0].interval.as_millis(), 60_000);
    let settings = Settings::from_options("/dev/null", &json!({})).unwrap();
    let d = MbusDriver::new(settings, &device).unwrap();
    assert_eq!(
        d.groups,
        vec![
            vec![
                (Meter::Primary(1), vec![0, 2]),
                (Meter::Primary(2), vec![1])
            ],
            vec![(Meter::Primary(1), vec![3])],
        ]
    );
    // An interval given stays.
    let options = with_defaults(&json!({"interval_ms": 5000}));
    assert_eq!(options["interval_ms"], 5000);
}

#[test]
fn what_a_point_may_not_be() {
    let refuse = |point: serde_json::Value| {
        Device::build(
            &json!({ "points": [point] }),
            &MbusSources,
            OPTIONS,
            "/mbus",
        )
        .err()
        .unwrap_or_default()
    };
    assert!(
        refuse(json!({"name": "e", "source": "1 energy", "access": "readwrite"}))
            .contains("read only")
    );
    assert!(
        refuse(json!({"name": "e", "source": "1 energy", "unit": "m3"}))
            .contains("not a unit of energy")
    );
    assert!(
        refuse(json!({"name": "e", "source": "1 status", "type": "int32"}))
            .contains("takes no type")
    );
    assert!(
        refuse(json!({"name": "e", "source": "1 energy", "order": "CDAB"})).contains("no order")
    );
    assert!(
        refuse(json!({"name": "e", "source": "1 energy", "type": "bcd32"})).contains("number type")
    );
    assert!(refuse(json!({"name": "e", "source": "1 enrgy"})).contains("not an M-Bus record"));
    assert!(refuse(json!({"name": "e", "source": "300 energy"})).contains("1 to 250"));
    // A unit of the quantity, and a type, are taken.
    let d = device(json!([
        {"name": "e", "source": "1 energy", "unit": "GJ"},
        {"name": "t", "source": "1 flow temperature", "type": "int16"},
        {"name": "x", "source": "1 date and time"},
    ]));
    assert_eq!(d.points[0].unit.as_deref(), Some("GJ"));
    assert_eq!(d.points[0].kind, Some(Kind::Float64));
    assert_eq!(d.points[1].unit.as_deref(), Some("°C"));
    assert_eq!(d.points[1].kind, Some(Kind::Int16));
    assert_eq!(d.points[2].unit, None);
    assert_eq!(d.points[2].kind, None);
}

#[test]
fn an_int_type_rounds() {
    let d = driver(json!([{"name": "t", "source": "1 flow temperature", "type": "int16"}]));
    let got = d.readings(Meter::Primary(1), &complete(heat().readout()), &[0]);
    assert_eq!(got[0].1, Reading::Good(Value::Int(70)));
}
