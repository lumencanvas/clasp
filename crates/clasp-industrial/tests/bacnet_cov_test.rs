//! The BACnet gateway with `cov` on: more subscriptions than a client
//! keeps notifications for by default, and a write a higher priority
//! overrides, which the device sends no change for.

#![cfg(feature = "bacnet")]

mod bacnet_support;

use bacnet_client::client::{BACnetClient, ClientConfig};
use bacnet_encoding::primitives::encode_property_value;
use bacnet_transport::bip::BipTransport;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use bytes::BytesMut;
use clasp_core::Value;
use serde_json::json;
use std::net::Ipv4Addr;
use std::time::Duration;

use bacnet_support::*;

fn since(seen: &Seen) -> Option<Value> {
    match seen.at("/ahu/_status") {
        Some(Value::Map(map)) => map.get("since").cloned(),
        _ => None,
    }
}

#[tokio::test]
async fn a_hundred_subscriptions_stay_up() {
    let (_device, port) = serve_many(100).await;
    let points: Vec<_> = (1..=100)
        .map(|i| json!({"name": format!("v{i}"), "source": format!("AV{i}")}))
        .collect();
    let (mut bridge, mut seen) = start(
        port,
        json!({"namespace": "/ahu", "cov": true, "interval_ms": 60_000, "points": points}),
    )
    .await;
    // Every subscription brings a notification at once: a hundred of them
    // before the gateway reads one.
    assert!(
        seen.until(
            |s| (1..=100).all(|i| s.at(&format!("/ahu/v{i}")) == Some(&Value::Float(i as f64)))
        )
        .await,
        "{:?} {:?} {:?}",
        seen.values.len(),
        (1..=100)
            .filter_map(|i| {
                let v = seen.at(&format!("/ahu/v{i}"));
                (v != Some(&Value::Float(i as f64))).then(|| {
                    (
                        i,
                        v.cloned(),
                        seen.at(&format!("/ahu/_quality/v{i}")).cloned(),
                    )
                })
            })
            .take(5)
            .collect::<Vec<_>>(),
        seen.errors
    );
    assert_eq!(seen.state(), Some("up"));
    let up_since = since(&seen);
    // Still the same connection a while later: falling behind is no reason
    // to connect again.
    let quiet =
        tokio::time::timeout(Duration::from_secs(2), seen.until(|s| since(s) != up_since)).await;
    assert!(!matches!(quiet, Ok(true)), "{:?}", seen.at("/ahu/_status"));
    assert_eq!(seen.state(), Some("up"));
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_write_a_higher_priority_overrides_is_read_back() {
    let (device, port) = serve_many(1).await;
    let av1 = bacnet_types::primitives::ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap();
    // The building's own controller holds it at priority 8.
    let mut other = BACnetClient::start(
        ClientConfig::default(),
        BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST),
    )
    .await
    .unwrap();
    let mut bytes = BytesMut::new();
    encode_property_value(&mut bytes, &PropertyValue::Real(50.0)).unwrap();
    let to = {
        let p = port.to_be_bytes();
        [127, 0, 0, 1, p[0], p[1]]
    };
    other
        .write_property(
            &to,
            av1,
            PropertyIdentifier::PRESENT_VALUE,
            None,
            bytes.to_vec(),
            Some(8),
        )
        .await
        .unwrap();
    let (mut bridge, mut seen) = start(
        port,
        json!({
            "namespace": "/ahu",
            "cov": true,
            "writes": true,
            "interval_ms": 60_000,
            "points": [{"name": "sp", "source": "AV1", "access": "rw"}],
        }),
    )
    .await;
    assert!(
        seen.until(|s| s.at("/ahu/sp") == Some(&Value::Float(50.0)))
            .await,
        "{:?}",
        seen.values
    );
    // Written at 16, under the controller's 8: the device keeps 50 and
    // sends no change, so the gateway reads it back to say so.
    seen.values.remove("/ahu/sp");
    bridge.send(set("/ahu/sp", Value::Int(23))).await.unwrap();
    assert!(
        seen.until(|s| s.at("/ahu/sp") == Some(&Value::Float(50.0)))
            .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    assert!(seen.errors.is_empty(), "{:?}", seen.errors);
    assert_eq!(value(&device, av1).await, PropertyValue::Real(50.0));
    bridge.stop().await.unwrap();
    let _ = other.stop().await;
}
