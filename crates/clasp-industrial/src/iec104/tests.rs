use super::*;
use clasp_core::Value;
use iec60870::station::Value as Info;
use iec60870::types::{DoublePoint, DoublePointValue, MeasuredFloat, MeasuredScaled, SinglePoint};
use iec60870::Quality;

#[test]
fn sources_name_a_station_an_object_and_a_command() {
    let s = Source::parse("4001").unwrap();
    assert_eq!(
        (s.station, s.ioa, s.command, s.sbo),
        (None, 4001, None, false)
    );
    let s = Source::parse("2/5001 single sbo").unwrap();
    assert_eq!(
        (s.station, s.ioa, s.command, s.sbo),
        (Some(2), 5001, Some(CommandKind::Single), true)
    );
    assert_eq!(s.to_string(), "2/5001 single sbo");
    assert_eq!(
        Source::parse("6001 C_SE_NC_1").unwrap().command,
        Some(CommandKind::Float)
    );
    assert!(Source::parse("16777216").is_err());
    assert!(Source::parse("4001 sbo")
        .unwrap_err()
        .contains("needs the command"));
    assert!(Source::parse("4001 open")
        .unwrap_err()
        .contains("not a command"));
    assert!(Source::parse("4001 single double").is_err());
}

#[test]
fn information_and_its_quality() {
    let good = |r: Reading| match r {
        Reading::Good(v) => v,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        good(value::reading(&Info::Single(SinglePoint::new(true)))),
        Value::Bool(true)
    );
    assert_eq!(
        good(value::reading(&Info::Double(DoublePoint::new(
            DoublePointValue::Off
        )))),
        Value::Bool(false)
    );
    assert!(matches!(
        value::reading(&Info::Double(DoublePoint::new(DoublePointValue::Intermediate))),
        Reading::Bad(why) if why.contains("between")
    ));
    assert_eq!(
        good(value::reading(&Info::Float(MeasuredFloat::new(21.5)))),
        Value::Float(21.5)
    );
    assert_eq!(
        good(value::reading(&Info::Float(MeasuredFloat::new(11.02)))),
        Value::Float(11.02)
    );
    assert_eq!(
        good(value::reading(&Info::Scaled(MeasuredScaled::new(-40)))),
        Value::Int(-40)
    );
    let stale = MeasuredFloat::new(1.0).with_quality(Quality::NOT_TOPICAL);
    assert!(
        matches!(value::reading(&Info::Float(stale)), Reading::Uncertain(_, why) if why.contains("NT"))
    );
    let invalid = MeasuredFloat::new(1.0).with_quality(Quality::INVALID);
    assert!(
        matches!(value::reading(&Info::Float(invalid)), Reading::Bad(why) if why.contains("IV"))
    );
}

#[test]
fn values_as_commands() {
    use iec60870::station::Command;
    assert_eq!(
        value::command(CommandKind::Single, &Value::Bool(true)).unwrap(),
        Command::single(true)
    );
    assert_eq!(
        value::command(CommandKind::Double, &Value::String("open".into())).unwrap(),
        Command::double(DoublePointValue::Off)
    );
    assert_eq!(
        value::command(CommandKind::Float, &Value::Float(2.5)).unwrap(),
        Command::setpoint_float(2.5)
    );
    assert_eq!(
        value::command(CommandKind::Scaled, &Value::Int(-7)).unwrap(),
        Command::setpoint_scaled(-7)
    );
    assert!(value::command(CommandKind::Scaled, &Value::Float(1.5)).is_err());
    assert!(value::command(CommandKind::Normalized, &Value::Float(1.0)).is_err());
    assert!(value::command(CommandKind::Step, &Value::Int(0)).is_err());
    assert!(value::command(CommandKind::Single, &Value::String("maybe".into())).is_err());
}

#[test]
fn settings_and_written_points() {
    let s = Settings::from_options("10.0.0.30", &serde_json::json!({})).unwrap();
    assert_eq!(
        (s.addr.as_str(), s.common_address, s.interrogate),
        ("10.0.0.30:2404", 1, true)
    );
    let s = Settings::from_options(
        "rtu:2405",
        &serde_json::json!({"common_address": 7, "interrogation_s": 60}),
    )
    .unwrap();
    assert_eq!((s.addr.as_str(), s.common_address), ("rtu:2405", 7));
    assert_eq!(s.interrogation, Some(std::time::Duration::from_secs(60)));
    assert!(Settings::from_options("", &serde_json::json!({})).is_err());
    assert!(Settings::from_options("x", &serde_json::json!({"common_address": 0})).is_err());
    let point = |source: &str| PointConfig {
        name: "p".into(),
        source: source.into(),
        ..Default::default()
    };
    assert!(Iec104Sources
        .resolve(&point("5001"), None, Access::Write)
        .is_err());
    assert_eq!(
        Iec104Sources
            .resolve(&point("5001 float"), None, Access::Write)
            .unwrap(),
        Some(Kind::Float32)
    );
    assert_eq!(
        Iec104Sources
            .resolve(&point("4001"), None, Access::Read)
            .unwrap(),
        None
    );
}
