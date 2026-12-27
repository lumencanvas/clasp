//! The server keeps a point's deadband: a change smaller than it is not
//! even sent to the gateway. Text with a deadband still reads (this test
//! server keeps a deadband on text; one that refuses it is asked again
//! without, which this test does not reach).

#![cfg(feature = "opcua")]

mod support;

use clasp_core::Value;
use clasp_industrial::opcua::{OpcUaDriver, OpcUaSources, Settings, OPTIONS};
use clasp_industrial::{Device, Driver, Reading};
use serde_json::json;
use std::time::Duration;
use support::{free_port, listening, Plant, NS};
use ua::types::DataValue;

/// The changes the server sends within `wait`, by point index.
async fn changes(driver: &mut OpcUaDriver, wait: Duration) -> Vec<(usize, Reading)> {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(result) = tokio::time::timeout_at(deadline, driver.changes(&mut out)).await {
        result.unwrap();
    }
    out
}

#[tokio::test]
async fn the_server_keeps_the_deadband() {
    let pki = tempfile::tempdir().unwrap();
    let port = free_port();
    let plant = Plant::start(port, pki.path(), false);
    listening(port).await;
    let options = json!({
        "interval_ms": 100,
        "points": [
            {"name": "temp", "source": format!("nsu={NS};s=Temp"), "deadband": 1.0},
            {"name": "name", "source": format!("nsu={NS};s=Name"), "deadband": 1.0},
        ],
    });
    let device = Device::build(&options, &OpcUaSources, OPTIONS, "/opcua").unwrap();
    let settings = Settings::from_options(&format!("127.0.0.1:{port}"), &options).unwrap();
    let mut driver = OpcUaDriver::new(settings, &device).unwrap();
    driver.connect().await.unwrap();

    let first = changes(&mut driver, Duration::from_millis(800)).await;
    let good = |out: &[(usize, Reading)], index: usize| {
        out.iter().rev().find_map(|(i, r)| match r {
            Reading::Good(v) if *i == index => Some(v.clone()),
            _ => None,
        })
    };
    assert_eq!(good(&first, 0), Some(Value::Float(21.5)), "{first:?}");
    // Text with a deadband still reads.
    assert_eq!(
        good(&first, 1),
        Some(Value::String("press-1".into())),
        "{first:?}"
    );

    plant.set("Temp", DataValue::new_now(21.9f32));
    let small = changes(&mut driver, Duration::from_millis(800)).await;
    assert!(
        small.is_empty(),
        "a change under the deadband was sent: {small:?}"
    );
    plant.set("Temp", DataValue::new_now(23.0f32));
    plant.set("Name", DataValue::new_now("press-2"));
    let big = changes(&mut driver, Duration::from_millis(800)).await;
    assert_eq!(good(&big, 0), Some(Value::Float(23.0)), "{big:?}");
    assert_eq!(
        good(&big, 1),
        Some(Value::String("press-2".into())),
        "{big:?}"
    );

    driver.disconnect().await;
    plant.stop().await;
}
