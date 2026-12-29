//! The gateway loop against a device in memory.

use clasp_bridge::{Bridge, BridgeEvent};
use clasp_core::{AnnounceMessage, Message, ParamValue, SetMessage, SnapshotMessage, Value};
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

use crate::bridge::IndustrialBridge;
use crate::config::Device;
use crate::fake::FakeDevice;
use crate::memory::{self, MemoryDriver, Planning};

pub(super) struct Run {
    pub(super) bridge: IndustrialBridge,
    events: mpsc::Receiver<BridgeEvent>,
    /// The last value published at each address.
    seen: HashMap<String, Value>,
    /// Every SET, in order.
    pub(super) sets: Vec<(String, Value)>,
    announce: Option<AnnounceMessage>,
    pub(super) errors: Vec<String>,
    pub(super) links: Vec<bool>,
}

pub(super) async fn start(options: serde_json::Value, device: Arc<FakeDevice>) -> Run {
    let built = Device::build(&options, &device.memory(), memory::OPTIONS, "/dev").unwrap();
    let planning = Planning::from_options(&options).unwrap();
    let maker = Arc::clone(&device);
    let make: crate::bridge::MakeDriver = Box::new(move |device| {
        Ok(Box::new(MemoryDriver::new(
            maker.memory(),
            device,
            planning,
        )?))
    });
    run(IndustrialBridge::new("test", "fake", built, make)).await
}

/// Start `bridge` and watch what it sends.
pub(super) async fn run(mut bridge: IndustrialBridge) -> Run {
    let events = bridge.start().await.unwrap();
    Run {
        bridge,
        events,
        seen: HashMap::new(),
        sets: Vec::new(),
        announce: None,
        errors: Vec::new(),
        links: Vec::new(),
    }
}

fn set(address: &str, value: Value) -> Message {
    Message::Set(SetMessage {
        address: address.into(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

impl Run {
    fn take(&mut self, event: BridgeEvent) {
        match event {
            BridgeEvent::ToClasp(message) => match *message {
                Message::Set(set) => self.note(set),
                Message::Bundle(bundle) => {
                    for message in bundle.messages {
                        if let Message::Set(set) = message {
                            self.note(set);
                        }
                    }
                }
                Message::Announce(announce) => self.announce = Some(announce),
                _ => {}
            },
            BridgeEvent::Connected => self.links.push(true),
            BridgeEvent::Disconnected { .. } => self.links.push(false),
            BridgeEvent::Error(e) => self.errors.push(e),
        }
    }

    fn note(&mut self, set: SetMessage) {
        self.sets.push((set.address.clone(), set.value.clone()));
        self.seen.insert(set.address, set.value);
    }

    /// Take events until `check` holds, up to 5 s.
    pub(super) async fn until(&mut self, check: impl Fn(&Run) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !check(self) {
            match tokio::time::timeout_at(deadline, self.events.recv()).await {
                Ok(Some(event)) => self.take(event),
                _ => return false,
            }
        }
        true
    }

    /// Take events for `ms`.
    pub(super) async fn settle(&mut self, ms: u64) {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
        while let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.recv()).await {
            self.take(event);
        }
    }

    pub(super) fn at(&self, address: &str) -> Option<&Value> {
        self.seen.get(address)
    }

    pub(super) fn state(&self) -> Option<String> {
        match self.at("/dev/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    pub(super) async fn write(&mut self, address: &str, value: Value) {
        self.bridge.send(set(address, value)).await.unwrap();
    }
}

#[tokio::test]
async fn points_are_announced_published_and_the_status_is_up() {
    let device = Arc::new(FakeDevice::default());
    device.word(4, 0, 7);
    let pi = std::f32::consts::PI.to_be_bytes();
    device.word(3, 2, u16::from_be_bytes([pi[0], pi[1]]));
    device.word(3, 3, u16::from_be_bytes([pi[2], pi[3]]));
    let mut run = start(
        json!({"interval_ms": 20, "points": [
            {"name": "speed", "source": "w:0"},
            {"name": "pi", "source": "r:2", "type": "real", "unit": "rad", "range": [0, 4]}
        ]}),
        device,
    )
    .await;
    assert!(
        run.until(|r| r.at("/dev/speed").is_some() && r.state().as_deref() == Some("up"))
            .await
    );
    assert_eq!(run.at("/dev/speed"), Some(&Value::Int(7)));
    let Some(Value::Float(pi)) = run.at("/dev/pi") else {
        panic!("pi is a float");
    };
    assert!((pi - std::f64::consts::PI).abs() < 1e-6);
    let announce = run.announce.clone().expect("announced first");
    assert_eq!(announce.signals.len(), 2);
    let meta = announce.signals[1].meta.clone().unwrap();
    assert_eq!(
        (meta.unit.as_deref(), meta.range),
        (Some("rad"), Some((0.0, 4.0)))
    );
    assert_eq!(run.links, vec![true]);
    run.bridge.stop().await.unwrap();
    assert!(!run.bridge.is_running());
}

#[tokio::test]
async fn a_change_inside_the_deadband_waits_for_a_bigger_one() {
    let device = Arc::new(FakeDevice::default());
    device.word(4, 0, 100);
    let mut run = start(
        json!({"interval_ms": 10, "points": [{"name": "level", "source": "w:0", "deadband": 5}]}),
        Arc::clone(&device),
    )
    .await;
    assert!(run.until(|r| r.at("/dev/level").is_some()).await);
    device.word(4, 0, 103);
    let reads = device.reads.load(Ordering::SeqCst);
    run.settle(150).await;
    assert!(device.reads.load(Ordering::SeqCst) > reads + 3);
    assert_eq!(run.at("/dev/level"), Some(&Value::Int(100)));
    device.word(4, 0, 106);
    assert!(
        run.until(|r| r.at("/dev/level") == Some(&Value::Int(106)))
            .await
    );
}

#[tokio::test]
async fn a_refused_read_splits_its_block_and_marks_only_its_point() {
    let device = Arc::new(FakeDevice::default());
    device.word(4, 0, 1);
    device.word(4, 2, 3);
    device.missing.lock().unwrap().insert((4, 1));
    let mut run = start(
        json!({"interval_ms": 10, "points": [
            {"name": "a", "source": "w:0"},
            {"name": "b", "source": "w:1"},
            {"name": "c", "source": "w:2"}
        ]}),
        Arc::clone(&device),
    )
    .await;
    assert!(
        run.until(|r| r.at("/dev/a").is_some()
            && r.at("/dev/c").is_some()
            && r.at("/dev/_quality/b").is_some())
            .await
    );
    assert_eq!(
        run.at("/dev/_quality/b"),
        Some(&Value::String("exception 2: illegal data address".into()))
    );
    assert!(run.at("/dev/b").is_none());
    assert!(
        run.at("/dev/_quality/a").is_none(),
        "good points cost nothing"
    );
    device.missing.lock().unwrap().clear();
    assert!(
        run.until(|r| r.at("/dev/_quality/b") == Some(&Value::Null))
            .await
    );
    assert_eq!(run.at("/dev/b"), Some(&Value::Int(0)));
}

#[tokio::test]
async fn writes_are_off_until_turned_on_and_a_refusal_puts_the_value_back() {
    let device = Arc::new(FakeDevice::default());
    device.word(4, 0, 40);
    let mut run = start(
        json!({"interval_ms": 10, "points": [{"name": "sp", "source": "w:0", "access": "rw"}]}),
        Arc::clone(&device),
    )
    .await;
    assert!(run.until(|r| r.at("/dev/sp").is_some()).await);
    run.write("/dev/sp", Value::Int(55)).await;
    assert!(run.until(|r| !r.errors.is_empty()).await);
    assert!(run.errors[0].contains("writes are off"), "{:?}", run.errors);
    assert!(device.writes.lock().unwrap().is_empty());
    // Read once, then put back where the refused write landed.
    let put = ("/dev/sp".to_string(), Value::Int(40));
    assert_eq!(run.sets.iter().filter(|s| **s == put).count(), 2);
    run.bridge.stop().await.unwrap();

    let mut run = start(
        json!({"interval_ms": 1000, "writes": true, "points": [
            {"name": "sp", "source": "w:0", "access": "rw", "range": [0, 100]},
            {"name": "pv", "source": "r:0"}
        ]}),
        Arc::clone(&device),
    )
    .await;
    assert!(run.until(|r| r.at("/dev/sp").is_some()).await);
    run.write("/dev/sp", Value::Int(55)).await;
    // Read back at once, not a second later.
    assert!(
        run.until(|r| r.at("/dev/sp") == Some(&Value::Int(55)))
            .await
    );
    assert_eq!(device.words.lock().unwrap()[&(4, 0)], 55);
    run.write("/dev/sp", Value::Int(500)).await;
    run.write("/dev/pv", Value::Int(1)).await;
    assert!(run.until(|r| r.errors.len() == 2).await);
    assert!(run.errors[0].contains("from 0 to 100"), "{:?}", run.errors);
    assert!(run.errors[1].contains("read only"), "{:?}", run.errors);
    assert_eq!(device.writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_armed_point_takes_one_write_after_arming() {
    let device = Arc::new(FakeDevice::default());
    let mut run = start(
        json!({"interval_ms": 10, "writes": true, "points": [
            {"name": "start", "source": "b:0", "access": "write", "arm": 2}
        ]}),
        Arc::clone(&device),
    )
    .await;
    assert!(run.until(|r| r.state().as_deref() == Some("up")).await);
    run.write("/dev/start", Value::Bool(true)).await;
    assert!(run.until(|r| !r.errors.is_empty()).await);
    assert!(
        run.errors[0].contains("/dev/_arm/start"),
        "{:?}",
        run.errors
    );
    run.write("/dev/_arm/start", Value::Bool(true)).await;
    run.write("/dev/start", Value::Bool(true)).await;
    assert!(
        run.until(|_| !device.writes.lock().unwrap().is_empty())
            .await
    );
    // One write per arming.
    run.write("/dev/start", Value::Bool(false)).await;
    assert!(run.until(|r| r.errors.len() == 2).await);
    assert_eq!(device.writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn held_values_are_compared_never_written() {
    let device = Arc::new(FakeDevice::default());
    device.word(4, 0, 40);
    let mut run = start(
        json!({"interval_ms": 10, "writes": true, "points": [
            {"name": "sp", "source": "w:0", "access": "rw"}
        ]}),
        Arc::clone(&device),
    )
    .await;
    assert!(run.until(|r| r.at("/dev/sp").is_some()).await);
    let held = |address: &str, value: Value| {
        Message::Snapshot(SnapshotMessage {
            params: vec![ParamValue {
                address: address.into(),
                value,
                revision: 0,
                writer: None,
                timestamp: None,
            }],
            correlation_id: None,
        })
    };
    let before = run.sets.len();
    run.bridge
        .send(held("/dev/sp", Value::Int(99)))
        .await
        .unwrap();
    run.bridge
        .send(held("/dev/_quality/sp", Value::String("old reason".into())))
        .await
        .unwrap();
    assert!(
        run.until(
            |r| r.sets[before..].contains(&("/dev/sp".into(), Value::Int(40)))
                && r.sets[before..].contains(&("/dev/_quality/sp".into(), Value::Null))
        )
        .await
    );
    assert!(device.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_lost_link_is_down_refuses_writes_and_comes_back() {
    let device = Arc::new(FakeDevice::default());
    device.word(4, 0, 1);
    let mut run = start(
        json!({"interval_ms": 10, "writes": true, "points": [
            {"name": "sp", "source": "w:0", "access": "rw"}
        ]}),
        Arc::clone(&device),
    )
    .await;
    assert!(run.until(|r| r.state().as_deref() == Some("up")).await);
    device.down.store(true, Ordering::SeqCst);
    assert!(run.until(|r| r.state().as_deref() == Some("down")).await);
    assert_eq!(run.links, vec![true, false]);
    run.write("/dev/sp", Value::Int(5)).await;
    assert!(run.until(|r| !r.errors.is_empty()).await);
    assert!(run.errors[0].contains("not connected"), "{:?}", run.errors);
    device.down.store(false, Ordering::SeqCst);
    assert!(run.until(|r| r.state().as_deref() == Some("up")).await);
    assert_eq!(run.links, vec![true, false, true]);
    assert!(device.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_nan_or_a_value_outside_the_range_is_never_written() {
    let device = Arc::new(FakeDevice::default());
    device.word(4, 0, 40);
    let mut run = start(
        json!({"interval_ms": 1000, "writes": true, "points": [
            {"name": "sp", "source": "w:0", "access": "rw", "range": [20, 80]},
            {"name": "arm_me", "source": "w:1", "access": "rw", "arm": 5}
        ]}),
        Arc::clone(&device),
    )
    .await;
    assert!(run.until(|r| r.at("/dev/sp").is_some()).await);
    for bad in [
        Value::Float(f64::NAN),
        Value::Float(f64::INFINITY),
        Value::Bool(false),
        Value::String("95".into()),
        Value::String("hot".into()),
    ] {
        run.write("/dev/sp", bad).await;
    }
    // A NaN does not arm.
    run.write("/dev/_arm/arm_me", Value::Float(f64::NAN)).await;
    run.write("/dev/arm_me", Value::Int(3)).await;
    // Refusals of one point close together are said once, then counted.
    let said = |r: &Run, what: &str| r.errors.iter().any(|e| e.contains(what));
    assert!(
        run.until(|r| said(r, "NaN") && said(r, "4 more times") && said(r, "arm it first"))
            .await,
        "{:?}",
        run.errors
    );
    assert!(said(&run, "from 20 to 80"), "{:?}", run.errors);
    assert!(device.writes.lock().unwrap().is_empty());
    // A number in range goes.
    run.write("/dev/sp", Value::Int(60)).await;
    assert!(
        run.until(|_| !device.writes.lock().unwrap().is_empty())
            .await
    );
    run.bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_write_that_waited_too_long_for_the_device_is_refused() {
    let device = Arc::new(FakeDevice::default());
    device.word(4, 0, 40);
    device.connect_ms.store(
        super::writes::LATE.as_millis() as u32 + 1500,
        Ordering::SeqCst,
    );
    let mut run = start(
        json!({"interval_ms": 1000, "writes": true, "points": [
            {"name": "sp", "source": "w:0", "access": "rw"}
        ]}),
        Arc::clone(&device),
    )
    .await;
    // Sent while the device is still connecting.
    run.write("/dev/sp", Value::Int(55)).await;
    // The connect takes longer than one wait of `until`.
    let mut refused = false;
    for _ in 0..3 {
        if run.until(|r| !r.errors.is_empty()).await {
            refused = true;
            break;
        }
    }
    assert!(refused);
    assert!(run.errors[0].contains("not sent late"), "{:?}", run.errors);
    assert!(device.writes.lock().unwrap().is_empty());
    run.bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_bit_of_a_word_with_swapped_bytes_is_written_where_it_is_read() {
    let device = Arc::new(FakeDevice::default());
    // Bit 11 of the register is bit 3 of the word read byte swapped.
    device.word(4, 0, 1 << 11);
    let mut run = start(
        json!({"interval_ms": 50, "writes": true, "points": [
            {"name": "flag", "source": "w:0.3", "access": "rw", "order": "BADC"}
        ]}),
        Arc::clone(&device),
    )
    .await;
    assert!(
        run.until(|r| r.at("/dev/flag") == Some(&Value::Bool(true)))
            .await
    );
    run.write("/dev/flag", Value::Bool(false)).await;
    assert!(
        run.until(|_| !device.writes.lock().unwrap().is_empty())
            .await
    );
    assert_eq!(device.words.lock().unwrap()[&(4, 0)], 0);
    assert!(
        run.until(|r| r.at("/dev/flag") == Some(&Value::Bool(false)))
            .await
    );
    run.bridge.stop().await.unwrap();
}
