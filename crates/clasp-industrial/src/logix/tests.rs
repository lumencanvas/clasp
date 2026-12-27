use super::*;

fn point(source: &str, order: Option<&str>) -> PointConfig {
    PointConfig {
        name: "p".into(),
        source: source.into(),
        order: order.map(String::from),
        ..Default::default()
    }
}

#[test]
fn a_tag_needs_no_type_and_a_bit_is_a_bool() {
    let s = LogixSources;
    assert_eq!(
        s.resolve(&point("Speed", None), None, Access::Read),
        Ok(None)
    );
    assert_eq!(
        s.resolve(&point("Speed", None), Some(Kind::Float32), Access::Read),
        Ok(Some(Kind::Float32))
    );
    assert_eq!(
        s.resolve(&point("Flags.3", None), None, Access::ReadWrite),
        Ok(Some(Kind::Bool))
    );
    assert_eq!(
        s.resolve(
            &point("Program:Main.Step", None),
            Some(Kind::Int16),
            Access::Read
        ),
        Ok(Some(Kind::Int16))
    );
    let err = s
        .resolve(&point("Flags.3", None), Some(Kind::Int32), Access::Read)
        .unwrap_err();
    assert!(err.contains("one bit"), "{err}");
    assert!(s
        .resolve(&point("Speed", Some("CDAB")), None, Access::Read)
        .is_err());
    assert!(s
        .resolve(&point("Speed", None), Some(Kind::Bcd32), Access::Read)
        .is_err());
    assert!(s
        .resolve(&point("Sp eed", None), None, Access::Read)
        .is_err());
}

#[test]
fn the_status_says_where_the_controller_is() {
    let settings = Settings::from_options("10.0.0.5", &serde_json::json!({"slot": 2})).unwrap();
    let device = Device {
        namespace: "/logix".into(),
        groups: Vec::new(),
        points: Vec::new(),
        writes: false,
    };
    let driver = LogixDriver::new(settings, &device).unwrap();
    assert_eq!(driver.describe(), "logix 10.0.0.5:44818 slot 2");
}
