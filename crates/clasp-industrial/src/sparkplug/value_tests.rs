use super::*;
use srad_types::payload::data_set::{DataSetValue, Row};
use srad_types::payload::Template;

fn back(datatype: DataType, value: &Value) -> Value {
    to_clasp(datatype, Some(to_metric(datatype, value).unwrap()))
        .unwrap()
        .unwrap()
}

#[test]
fn numbers_come_through_as_clasp_numbers() {
    assert_eq!(back(DataType::Int16, &Value::Int(-7)), Value::Int(-7));
    assert_eq!(
        back(DataType::UInt32, &Value::Int(4_000_000_000)),
        Value::Int(4_000_000_000)
    );
    assert_eq!(back(DataType::Float, &Value::Float(0.1)), Value::Float(0.1));
    assert_eq!(back(DataType::Double, &Value::Int(3)), Value::Float(3.0));
    assert_eq!(back(DataType::Boolean, &Value::Int(1)), Value::Bool(true));
    assert_eq!(
        back(DataType::Text, &Value::String("hi".into())),
        Value::String("hi".into())
    );
    let big = to_clasp(DataType::UInt64, Some(MetricValue::from(u64::MAX))).unwrap();
    assert_eq!(big, Some(Value::Float(u64::MAX as f64)));
    assert_eq!(to_clasp(DataType::Int32, None).unwrap(), None);
}

#[test]
fn a_write_that_does_not_fit_is_refused() {
    let refused = |datatype, value: Value| to_metric(datatype, &value).unwrap_err();
    assert_eq!(
        refused(DataType::UInt8, Value::Int(300)),
        "expects a number from 0 to 255"
    );
    assert_eq!(
        refused(DataType::Int32, Value::Float(1.5)),
        "expects a whole number, not a number"
    );
    assert_eq!(
        refused(DataType::Boolean, Value::Int(2)),
        "expects true or false, not a whole number"
    );
    assert_eq!(
        refused(DataType::String, Value::Int(2)),
        "expects text, not a whole number"
    );
    assert!(refused(DataType::DataSet, Value::Null).contains("does not write"));
}

#[test]
fn times_are_rfc3339() {
    assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(rfc3339(1_735_689_600_000), "2025-01-01T00:00:00.000Z");
    assert_eq!(rfc3339(951_825_600_123), "2000-02-29T12:00:00.123Z");
    let t = srad_types::DateTime::new(1_735_689_600_000);
    let value = to_clasp(DataType::DateTime, Some(MetricValue::from(t))).unwrap();
    assert_eq!(
        value,
        Some(Value::String("2025-01-01T00:00:00.000Z".into()))
    );
}

#[test]
fn a_template_is_a_map_of_its_members() {
    let member = |name: &str, datatype: DataType, value: metric::Value| Metric {
        name: Some(name.into()),
        datatype: Some(datatype as u32),
        value: Some(value),
        ..Default::default()
    };
    let template = Template {
        metrics: vec![
            member("Speed", DataType::Float, metric::Value::FloatValue(12.5)),
            member(
                "Running",
                DataType::Boolean,
                metric::Value::BooleanValue(true),
            ),
        ],
        template_ref: Some("Motor".into()),
        ..Default::default()
    };
    let value = to_clasp(
        DataType::Template,
        Some(MetricValue::new(metric::Value::TemplateValue(template))),
    )
    .unwrap()
    .unwrap();
    let Value::Map(map) = value else { panic!() };
    assert_eq!(map["Speed"], Value::Float(12.5));
    assert_eq!(map["Running"], Value::Bool(true));
}

#[test]
fn a_data_set_is_columns_and_rows() {
    let cell = |v| DataSetValue { value: Some(v) };
    let set = DataSet {
        num_of_columns: Some(2),
        columns: vec!["batch".into(), "delta".into()],
        types: vec![DataType::String as u32, DataType::Int16 as u32],
        rows: vec![Row {
            elements: vec![
                cell(data_set_value::Value::StringValue("A1".into())),
                cell(data_set_value::Value::IntValue((-3i16) as u16 as u32)),
            ],
        }],
    };
    let value = to_clasp(
        DataType::DataSet,
        Some(MetricValue::new(metric::Value::DatasetValue(set))),
    )
    .unwrap()
    .unwrap();
    let Value::Map(map) = value else { panic!() };
    assert_eq!(
        map["columns"],
        Value::Array(vec![
            Value::String("batch".into()),
            Value::String("delta".into())
        ])
    );
    assert_eq!(
        map["rows"],
        Value::Array(vec![Value::Array(vec![
            Value::String("A1".into()),
            Value::Int(-3)
        ])])
    );
}

#[test]
fn types_are_announced() {
    assert_eq!(announced(DataType::UInt16), "i64");
    assert_eq!(announced(DataType::Double), "f64");
    assert_eq!(announced(DataType::DateTime), "string");
    assert_eq!(announced(DataType::Template), "map");
    assert_eq!(announced(DataType::BooleanArray), "array");
}
