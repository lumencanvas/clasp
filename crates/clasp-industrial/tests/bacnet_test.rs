//! The BACnet gateway against a BACnet/IP device in this process: reads
//! by object type, quality from Status_Flags, writes at the gateway's
//! priority and relinquishing them, refusals, changes of value, browsing,
//! and a device that goes away and comes back.

#![cfg(feature = "bacnet")]

mod bacnet_support;

use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use clasp_core::{Message, PublishMessage, SignalType, Value};
use serde_json::json;
use std::time::Duration;

use bacnet_support::*;

fn points() -> serde_json::Value {
    json!([
        {"name": "supply", "source": "AI1"},
        {"name": "units", "source": "AI1.units"},
        {"name": "spare", "source": "AI3"},
        {"name": "outdoor", "source": "AI4"},
        {"name": "setpoint", "source": "analog-value:1", "access": "rw"},
        {"name": "fan", "source": "BO1", "access": "rw"},
        {"name": "occupied", "source": "BV1", "access": "rw"},
        {"name": "mode", "source": "MV1", "access": "rw"},
        {"name": "supply_w", "source": "AI1", "access": "write"},
        {"name": "gone", "source": "AV99"}
    ])
}

#[tokio::test]
async fn a_bacnet_device_reads_writes_and_comes_back() {
    let (device, port) = serve(0).await;
    let (mut bridge, mut seen) = start(
        port,
        json!({
            "namespace": "/ahu",
            "interval_ms": 50,
            "writes": true,
            "timeout_ms": 300,
            "retries": 0,
            "priority": 8,
            "points": points(),
        }),
    )
    .await;
    assert!(
        seen.until(|s| s.at("/ahu/supply").is_some()
            && s.at("/ahu/_quality/gone").is_some()
            && s.at("/ahu/_quality/outdoor").is_some()
            && s.at("/ahu/_quality/spare").is_some()
            && s.state() == Some("up"))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert_eq!(seen.at("/ahu/supply"), Some(&Value::Float(13.5)));
    assert_eq!(seen.at("/ahu/units"), Some(&Value::Int(62)));
    assert_eq!(seen.at("/ahu/setpoint"), Some(&Value::Float(21.5)));
    assert_eq!(seen.at("/ahu/fan"), Some(&Value::Bool(false)));
    assert_eq!(seen.at("/ahu/mode"), Some(&Value::Int(1)));
    assert!(
        seen.quality("gone").contains("no such object"),
        "{}",
        seen.quality("gone")
    );
    assert!(
        seen.quality("outdoor").contains("fault"),
        "{}",
        seen.quality("outdoor")
    );
    // Out of service: the value is published, and its doubt.
    assert_eq!(seen.at("/ahu/spare"), Some(&Value::Float(1.0)));
    assert_eq!(seen.quality("spare"), "out of service");
    // Counted apart from the points not read.
    let Some(Value::Map(status)) = seen.at("/ahu/_status") else {
        panic!("no status")
    };
    assert_eq!(status.get("bad"), Some(&Value::Int(2)), "{status:?}");
    assert_eq!(status.get("uncertain"), Some(&Value::Int(1)));
    assert_eq!(
        status.get("doubtful"),
        Some(&Value::Array(vec![Value::String("spare".into())]))
    );
    assert!(seen.at("/ahu/_quality/supply").is_none());

    for (address, value) in [
        ("/ahu/setpoint", Value::Int(23)),
        ("/ahu/fan", Value::Bool(true)),
        ("/ahu/occupied", Value::Int(1)),
        ("/ahu/mode", Value::Int(3)),
    ] {
        bridge.send(set(address, value)).await.unwrap();
    }
    assert!(
        seen.until(|s| s.at("/ahu/setpoint") == Some(&Value::Float(23.0))
            && s.at("/ahu/fan") == Some(&Value::Bool(true))
            && s.at("/ahu/occupied") == Some(&Value::Bool(true))
            && s.at("/ahu/mode") == Some(&Value::Int(3)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert!(seen.errors.is_empty(), "{:?}", seen.errors);
    let setpoint = oid(ObjectType::ANALOG_VALUE, 1);
    assert_eq!(value(&device, setpoint).await, PropertyValue::Real(23.0));
    // At the gateway's priority, 8.
    let slot = device
        .read_local(&setpoint, PropertyIdentifier::PRIORITY_ARRAY, Some(8))
        .await
        .unwrap();
    assert_eq!(slot, PropertyValue::Real(23.0));

    // An event or stream with no value, or a null one, writes nothing:
    // only a SET of null relinquishes.
    for value in [None, Some(Value::Null)] {
        bridge
            .send(Message::Publish(PublishMessage {
                address: "/ahu/setpoint".into(),
                signal: Some(SignalType::Event),
                value,
                payload: None,
                samples: None,
                rate: None,
                id: None,
                phase: None,
                timestamp: None,
                timeline: None,
            }))
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let slot = device
        .read_local(&setpoint, PropertyIdentifier::PRIORITY_ARRAY, Some(8))
        .await
        .unwrap();
    assert_eq!(slot, PropertyValue::Real(23.0));

    // Null relinquishes: the relinquish default comes back.
    bridge
        .send(set("/ahu/setpoint", Value::Null))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/ahu/setpoint") == Some(&Value::Float(21.5)))
            .await,
        "{:?}",
        seen.values
    );

    // An input is the field's: the device refuses, and the value stays.
    bridge
        .send(set("/ahu/supply_w", Value::Float(99.0)))
        .await
        .unwrap();
    assert!(seen.until(|s| !s.errors.is_empty()).await);
    assert!(
        seen.errors[0].contains("does not let it be written"),
        "{:?}",
        seen.errors
    );
    assert_eq!(
        value(&device, oid(ObjectType::ANALOG_INPUT, 1)).await,
        PropertyValue::Real(13.5)
    );
    // A state past the last is refused by the device.
    bridge.send(set("/ahu/mode", Value::Int(4))).await.unwrap();
    assert!(seen.until(|s| s.errors.len() > 1).await);
    assert!(seen.errors[1].contains("out of range"), "{:?}", seen.errors);

    // The device goes away: down, then up again when it is back.
    let mut device = device;
    device.stop().await.unwrap();
    drop(device);
    assert!(
        seen.until(|s| s.state() == Some("down")).await,
        "{:?}",
        seen.values
    );
    let (device, _) = serve(port).await;
    device
        .set_present_value_local(&oid(ObjectType::ANALOG_INPUT, 1), PropertyValue::Real(14.0))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.state() == Some("up") && s.at("/ahu/supply") == Some(&Value::Float(14.0)))
            .await,
        "{:?}",
        seen.values
    );
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn changes_of_value_come_without_polling() {
    let (device, port) = serve(0).await;
    let (mut bridge, mut seen) = start(
        port,
        json!({
            "namespace": "/ahu",
            // Long enough that only notifications could bring a change.
            "interval_ms": 60_000,
            "writes": true,
            "cov": true,
            "timeout_ms": 500,
            "points": [
                {"name": "supply", "source": "AI1"},
                {"name": "outdoor", "source": "AI4"},
                {"name": "setpoint", "source": "AV1", "access": "rw"},
                {"name": "gone", "source": "AV99"}
            ],
        }),
    )
    .await;
    assert!(
        seen.until(|s| s.at("/ahu/supply") == Some(&Value::Float(13.5))
            && s.at("/ahu/_quality/gone").is_some()
            && s.at("/ahu/_quality/outdoor").is_some())
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert!(
        seen.quality("gone").contains("COV"),
        "{}",
        seen.quality("gone")
    );
    device
        .set_present_value_local(&oid(ObjectType::ANALOG_INPUT, 1), PropertyValue::Real(15.0))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/ahu/supply") == Some(&Value::Float(15.0)))
            .await,
        "{:?}",
        seen.values
    );
    bridge
        .send(set("/ahu/setpoint", Value::Int(24)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/ahu/setpoint") == Some(&Value::Float(24.0)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_device_is_looked_through() {
    let (_device, port) = serve(0).await;
    let spec = spec(port, json!({}));
    let top = clasp_industrial::browse::browse(&spec, None).await.unwrap();
    let by = |source: &str| {
        top.found
            .iter()
            .find(|f| f.source == source)
            .unwrap_or_else(|| panic!("{source}: {:?}", top.found))
    };
    let supply = by("AI1");
    assert_eq!(supply.name, "supply-temp");
    assert_eq!(supply.unit.as_deref(), Some("°C"));
    assert_eq!(supply.value, Some(Value::Float(13.5)));
    assert_eq!(supply.data_type.as_deref(), Some("Real"));
    assert!(
        supply.readable && !supply.writable,
        "an input is the field's"
    );
    let setpoint = by("AV1");
    assert!(setpoint.writable);
    assert_eq!(setpoint.range, Some([10.0, 30.0]));
    assert_eq!(by("BO1").value, Some(Value::Bool(false)));
    assert_eq!(by("MV1").class, "variable");
    assert!(top.found.iter().all(|f| !f.source.starts_with("device")));
    // One object's properties.
    let props = clasp_industrial::browse::browse(&spec, Some("AV1"))
        .await
        .unwrap();
    assert!(
        props
            .found
            .iter()
            .any(|f| f.source == "AV1.units" && f.value == Some(Value::Int(62))),
        "{:?}",
        props.found
    );
}
