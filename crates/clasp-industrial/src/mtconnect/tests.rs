use super::*;
use mtconnect::{Condition, Level};
use serde_json::json;

fn item(category: Category, kind: &str) -> DataItem {
    DataItem::new("x", category, kind)
}

#[test]
fn observations_become_values_by_what_they_are() {
    use mtconnect::Value as M;
    let sample = item(Category::Sample, "POSITION");
    assert_eq!(
        values::value(&sample, &M::Number(1.5)),
        Some(Value::Float(1.5))
    );
    assert_eq!(
        values::value(&sample, &M::Numbers(vec![1.0, 2.0])),
        Some(Value::Array(vec![Value::Float(1.0), Value::Float(2.0)]))
    );
    assert_eq!(values::value(&sample, &M::Unavailable), None);
    let exec = item(Category::Event, "EXECUTION");
    assert_eq!(
        values::value(&exec, &M::Text("ACTIVE".into())),
        Some(Value::String("ACTIVE".into()))
    );
    // A program called 123 stays text; a part count is a number.
    let program = item(Category::Event, "PROGRAM");
    assert_eq!(
        values::value(&program, &M::Text("123".into())),
        Some(Value::String("123".into()))
    );
    let parts = item(Category::Event, "PART_COUNT");
    assert_eq!(
        values::value(&parts, &M::Text("42".into())),
        Some(Value::Int(42))
    );
    let ovr = item(Category::Event, "PATH_FEEDRATE_OVERRIDE");
    assert_eq!(
        values::value(&ovr, &M::Text("100".into())),
        Some(Value::Int(100))
    );
    let set = values::value(
        &item(Category::Event, "VARIABLE"),
        &M::Entries(vec![("a".into(), "1.5".into()), ("b".into(), "ON".into())]),
    );
    assert_eq!(
        set,
        Some(Value::Map(HashMap::from([
            ("a".to_string(), Value::Float(1.5)),
            ("b".to_string(), Value::String("ON".into()))
        ])))
    );
}

fn condition(level: Level, code: Option<&str>, text: &str) -> Condition {
    Condition {
        level,
        native_code: code.map(str::to_string),
        native_severity: None,
        qualifier: None,
        text: (!text.is_empty()).then(|| text.to_string()),
    }
}

fn level(c: &Conditions) -> (String, Value, i64) {
    let Value::Map(map) = c.value() else { panic!() };
    let Some(Value::String(level)) = map.get("level") else {
        panic!()
    };
    let Some(Value::Int(active)) = map.get("active") else {
        panic!()
    };
    (level.clone(), map["text"].clone(), *active)
}

#[test]
fn conditions_keep_what_is_active_and_say_the_worst() {
    let mut c = Conditions::default();
    assert_eq!(level(&c).0, "UNAVAILABLE");
    assert!(!c.unavailable(), "not said yet");
    c.take(&condition(Level::Unavailable, None, ""));
    assert!(c.unavailable());
    c.take(&condition(Level::Normal, None, ""));
    assert_eq!(level(&c), ("NORMAL".into(), Value::Null, 0));
    c.take(&condition(Level::Warning, Some("10"), "Low oil"));
    c.take(&condition(Level::Fault, Some("20"), "Overload"));
    c.take(&condition(Level::Warning, Some("30"), "Hot"));
    assert_eq!(
        level(&c),
        ("FAULT".into(), Value::String("Overload".into()), 3)
    );
    // The fault clears by its code: the newest warning is the worst left.
    c.take(&condition(Level::Normal, Some("20"), ""));
    assert_eq!(
        level(&c),
        ("WARNING".into(), Value::String("Hot".into()), 2)
    );
    // A normal with no code clears everything.
    c.take(&condition(Level::Normal, None, ""));
    assert_eq!(level(&c).2, 0);
}

#[test]
fn announce_says_types_units_and_where_an_item_is() {
    let x = DataItem::new("Xabs", Category::Sample, "POSITION")
        .sub_type("ACTUAL")
        .units("MILLIMETER")
        .at(&["base", "X"]);
    assert_eq!(values::datatype(&x), "f64");
    assert_eq!(values::unit("MILLIMETER"), "mm");
    assert_eq!(values::unit("REVOLUTION/MINUTE"), "rpm");
    assert_eq!(values::unit("SOMETHING_NEW"), "something_new");
    assert_eq!(
        values::description(&x),
        "sample POSITION (ACTUAL) in base/X, id Xabs"
    );
    assert_eq!(
        values::datatype(&item(Category::Condition, "SYSTEM")),
        "map"
    );
    assert_eq!(
        values::datatype(&item(Category::Event, "PART_COUNT")),
        "i64"
    );
    assert_eq!(
        values::datatype(&item(Category::Sample, "PATH_POSITION")),
        "array"
    );
}

#[test]
fn settings_take_a_url_or_a_host() {
    let s = Settings::from_options("10.0.0.20", &json!(null)).unwrap();
    assert_eq!(s.url, "http://10.0.0.20:5000");
    assert_eq!(s.namespace, "/mtconnect");
    let s = Settings::from_options("agent:5001/VMC", &json!({})).unwrap();
    assert_eq!(s.url, "http://agent:5001/VMC");
    let s = Settings::from_options(
        "https://agent.plant/",
        &json!({"devices": ["VMC", "Lathe"], "paths": true, "interval_ms": 500,
                "namespace": "/shop/"}),
    )
    .unwrap();
    assert_eq!(s.url, "https://agent.plant");
    assert_eq!(s.devices, ["VMC", "Lathe"]);
    assert!(s.paths);
    assert_eq!(s.namespace, "/shop");
    assert!(Settings::from_options("ftp://agent", &json!({})).is_err());
    assert!(Settings::from_options("agent", &json!({"interval_ms": 10})).is_err());
    assert!(Settings::from_options("agent", &json!({"writes": false})).is_ok());
    assert!(Settings::from_options("agent", &json!({"writes": true})).is_err());
    let e = Settings::from_options("agent", &json!({"points": []})).unwrap_err();
    assert!(e.contains("points"), "{e}");
}
