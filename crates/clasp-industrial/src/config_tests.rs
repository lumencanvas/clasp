use super::*;
use crate::fake;
use serde_json::json;

fn build(options: serde_json::Value) -> Result<Device, String> {
    Device::build(
        &options,
        &fake::driver(),
        &["unit", "max_gap", "max_block"],
        "/dev",
    )
}

#[test]
fn a_point_gets_its_address_type_and_defaults() {
    let device = build(json!({
        "namespace": "plant/press1/",
        "points": [
            {"name": "speed", "source": "w:0"},
            {"name": "temp", "address": "tank/temp", "source": "r:2", "type": "float32",
             "order": "CDAB", "scale": {"gain": 0.1}, "unit": "C", "range": [0, 150],
             "deadband": "2%"},
            {"name": "run", "source": "b:1", "access": "rw", "arm": 5}
        ]
    }))
    .unwrap();
    assert_eq!(device.namespace, "/plant/press1");
    let [speed, temp, run] = &device.points[..] else {
        panic!("three points")
    };
    assert_eq!(speed.address, "/plant/press1/speed");
    assert_eq!(speed.kind, Some(Kind::Uint16));
    assert_eq!(speed.access, Access::Read);
    assert_eq!(temp.address, "/plant/press1/tank/temp");
    assert_eq!(temp.order, Order::parse("CDAB").unwrap());
    assert!((temp.deadband - 3.0).abs() < 1e-9, "2% of 0..150");
    assert_eq!(run.kind, Some(Kind::Bool));
    assert_eq!(run.arm, Some(Duration::from_secs(5)));
    assert!(!device.writes, "writes are off unless turned on");
    assert_eq!(device.groups[0].interval, Duration::from_secs(1));
    assert_eq!(device.status_address(), "/plant/press1/_status");
}

#[test]
fn poll_groups_and_csv_points_join() {
    let device = build(json!({
        "interval_ms": 500,
        "groups": {"fast": 50},
        "points": [{"name": "a", "source": "w:0", "group": "fast"}],
        "points_csv": "name,source,group\nb,w:1,\n"
    }))
    .unwrap();
    assert_eq!(device.groups.len(), 2);
    assert_eq!(device.groups[0].interval, Duration::from_millis(500));
    assert_eq!(device.points[0].group, 1);
    assert_eq!(device.points[1].group, 0);
    assert_eq!(device.namespace, "/dev");
}

#[test]
fn mistakes_are_refused_with_the_point_named() {
    let refused = |options: serde_json::Value| build(options).unwrap_err();
    assert!(
        refused(json!({"write": true, "points": [{"name": "a", "source": "w:0"}]}))
            .contains("\"write\" is not an option")
    );
    assert!(refused(json!({"points": []})).contains("at least one point"));
    assert!(
        refused(json!({"points": [{"name": "a", "source": "r:0", "access": "rw"}]}))
            .contains("input words cannot be written")
    );
    assert!(
        refused(json!({"points": [{"name": "a", "source": "b:0", "type": "int16"}]}))
            .contains("holds a bool")
    );
    assert!(refused(json!({"points": [
        {"name": "a", "source": "w:0"}, {"name": "a", "source": "w:1"}]}))
    .contains("two points are named"));
    assert!(refused(json!({"points": [
        {"name": "a", "source": "w:0"}, {"name": "b", "address": "a", "source": "w:1"}]}))
    .contains("two points are at"));
    assert!(
        refused(json!({"points": [{"name": "a", "source": "w:0", "deadband": "5%"}]}))
            .contains("needs the point's range")
    );
    assert!(
        refused(json!({"points": [{"name": "a", "source": "w:0", "group": "slow"}]}))
            .contains("no poll group")
    );
    assert!(
        refused(json!({"points": [{"name": "a", "source": "w:0", "arm": 3}]}))
            .contains("only a point that is written")
    );
    assert!(refused(json!({"points": [{"name": "a/b", "source": "w:0"}]})).contains("a name is"));
    assert!(
        refused(json!({"points": [{"name": "a", "address": "_status", "source": "w:0"}]}))
            .contains("the gateway's own")
    );
    assert!(
        refused(json!({"interval_ms": 1, "points": [{"name": "a", "source": "w:0"}]}))
            .contains("10 ms")
    );
    assert!(refused(
        json!({"points": [{"name": "a", "source": "w:0", "type": "string", "length": 40}]})
    )
    .contains("more than one read"));
    assert!(
        refused(json!({"points": [{"name": "a", "source": "w:0", "type": "string"}]}))
            .contains("needs a length")
    );
    assert!(
        refused(json!({"namespace": "/a/*", "points": [{"name": "a", "source": "w:0"}]}))
            .contains("namespace")
    );
}
