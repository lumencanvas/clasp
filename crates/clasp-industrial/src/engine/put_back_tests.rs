//! A point written over and over gets its value back once a second.

use clasp_bridge::Bridge;
use clasp_core::Value;
use serde_json::json;
use std::sync::Arc;
use std::time::Instant;

use super::put_back::GAP;
use super::tests::start;
use crate::fake::FakeDevice;

#[tokio::test]
async fn refusals_in_a_burst_put_the_value_back_once_then_once_more() {
    let device = Arc::new(FakeDevice::default());
    device.word(3, 0, 40);
    let mut run = start(
        json!({"interval_ms": 60000, "writes": true, "points": [{"name": "pv", "source": "r:0"}]}),
        Arc::clone(&device),
    )
    .await;
    assert!(run.until(|r| r.at("/dev/pv").is_some()).await);
    let started = Instant::now();
    for n in 0..20 {
        run.write("/dev/pv", Value::Int(100 + n)).await;
    }
    let back = ("/dev/pv".to_string(), Value::Int(40));
    let backs = |r: &super::tests::Run| r.sets.iter().filter(|s| **s == back).count();
    // Read once, then put back once at once.
    assert!(run.until(|r| backs(r) == 2).await);
    run.settle(300).await;
    assert_eq!(backs(&run), 2, "only one put back within the gap");
    assert_eq!(run.errors.len(), 1, "{:?}", run.errors);
    // The rest go back together when the gap is over, said once.
    assert!(run.until(|r| backs(r) == 3).await);
    assert!(started.elapsed() >= GAP);
    assert!(run.until(|r| r.errors.len() == 2).await);
    assert!(
        run.errors[1].contains("refused 19 more times") && run.errors[1].contains("/dev/pv"),
        "{:?}",
        run.errors
    );
    run.settle(1200).await;
    assert_eq!(backs(&run), 3, "nothing more once they stop");
    run.bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_refused_write_of_the_value_the_device_has_puts_nothing_back() {
    let device = Arc::new(FakeDevice::default());
    device.word(3, 0, 40);
    let mut run = start(
        json!({"interval_ms": 60000, "points": [{"name": "pv", "source": "r:0"}]}),
        Arc::clone(&device),
    )
    .await;
    assert!(run.until(|r| r.at("/dev/pv").is_some()).await);
    run.write("/dev/pv", Value::Int(40)).await;
    assert!(run.until(|r| !r.errors.is_empty()).await);
    assert!(run.errors[0].contains("read only"), "{:?}", run.errors);
    let pv = run.sets.iter().filter(|(a, _)| a == "/dev/pv").count();
    assert_eq!(pv, 1, "{:?}", run.sets);
    run.bridge.stop().await.unwrap();
}
