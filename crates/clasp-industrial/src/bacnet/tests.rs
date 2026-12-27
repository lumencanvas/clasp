use super::*;
use serde_json::json;

fn point(source: &str, order: Option<&str>) -> PointConfig {
    PointConfig {
        name: "p".into(),
        source: source.into(),
        order: order.map(String::from),
        ..Default::default()
    }
}

#[test]
fn the_object_types_its_present_value() {
    let s = BacnetSources;
    assert_eq!(
        s.resolve(&point("AV3", None), None, Access::Read),
        Ok(Some(Kind::Float32))
    );
    assert_eq!(
        s.resolve(&point("binary-output:1", None), None, Access::ReadWrite),
        Ok(Some(Kind::Bool))
    );
    assert_eq!(
        s.resolve(&point("AI1.units", None), None, Access::Read),
        Ok(None)
    );
    assert_eq!(
        s.resolve(&point("AV3", None), Some(Kind::Float64), Access::Read),
        Ok(Some(Kind::Float64))
    );
    for (source, order, kind, says) in [
        ("BO1", None, Some(Kind::Int32), "a bool"),
        ("AV1", Some("CDAB"), None, "no order"),
        ("AV1", None, Some(Kind::Bcd16), "register devices"),
        ("XY1", None, None, "not an object type"),
    ] {
        let e = s
            .resolve(&point(source, order), kind, Access::Read)
            .unwrap_err();
        assert!(e.contains(says), "{source}: {e}");
    }
}

#[test]
fn with_cov_on_every_point_is_a_present_value() {
    let device = |points: serde_json::Value| {
        Device::build(
            &json!({"points": points}),
            &BacnetSources,
            OPTIONS,
            "/bacnet",
        )
        .unwrap()
    };
    let cov = Settings::from_options("x", &json!({"cov": true})).unwrap();
    let ok = device(json!([{"name": "t", "source": "AV1"}, {"name": "b", "source": "BI2"}]));
    let driver = BacnetDriver::new(cov.clone(), &ok).unwrap();
    assert_eq!(driver.by_object.len(), 2);
    let units = device(json!([{"name": "u", "source": "AI1.units"}]));
    let e = BacnetDriver::new(cov, &units).err().unwrap();
    assert!(e.contains("present value"), "{e}");
    let poll = Settings::from_options("x", &json!({})).unwrap();
    assert!(BacnetDriver::new(poll, &units).is_ok());
}

#[test]
fn status_flags_read_beside_each_present_value() {
    let d = Device::build(
        &json!({"points": [
            {"name": "a", "source": "AV1"},
            {"name": "u", "source": "AV1.units"},
            {"name": "s", "source": "schedule:1"},
        ]}),
        &BacnetSources,
        OPTIONS,
        "/bacnet",
    )
    .unwrap();
    let settings = Settings::from_options("x", &json!({})).unwrap();
    let driver = BacnetDriver::new(settings, &d).unwrap();
    let specs = driver.specs(&[0, 1, 2]);
    assert_eq!(specs.len(), 2, "one request entry per object");
    let av: Vec<_> = specs[0]
        .list_of_property_references
        .iter()
        .map(|r| r.property_identifier)
        .collect();
    assert_eq!(
        av,
        [
            PropertyIdentifier::PRESENT_VALUE,
            PropertyIdentifier::STATUS_FLAGS,
            PropertyIdentifier::UNITS
        ]
    );
    // A schedule has no Status_Flags worth judging a value by.
    assert_eq!(specs[1].list_of_property_references.len(), 1);
}

#[test]
fn processes_differ_between_drivers() {
    let d = Device::build(
        &json!({"points": [{"name": "a", "source": "AV1"}]}),
        &BacnetSources,
        OPTIONS,
        "/bacnet",
    )
    .unwrap();
    let s = Settings::from_options("x", &json!({})).unwrap();
    let a = BacnetDriver::new(s.clone(), &d).unwrap();
    let b = BacnetDriver::new(s, &d).unwrap();
    assert_ne!(a.process_id, b.process_id);
}
