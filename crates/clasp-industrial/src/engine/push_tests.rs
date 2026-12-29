//! The gateway loop against a device that sends its changes (a
//! subscription), as OPC UA does.

use async_trait::async_trait;
use clasp_bridge::Bridge;
use clasp_core::Value;
use serde_json::json;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

use super::tests::{run, Run};
use crate::bridge::{IndustrialBridge, MakeDriver};
use crate::config::Device;
use crate::datatype::Kind;
use crate::driver::{Driver, DriverError, Reading, Sources};
use crate::point::{Access, PointConfig};

/// What the test makes the device do.
enum Feed {
    Change(usize, Reading),
    /// The link drops.
    Drop(String),
}

struct Typed;

impl Sources for Typed {
    fn resolve(
        &self,
        _: &PointConfig,
        kind: Option<Kind>,
        _: Access,
    ) -> Result<Option<Kind>, String> {
        Ok(kind)
    }
}

#[derive(Default)]
struct Seen {
    writes: Mutex<Vec<(usize, Value)>>,
    connects: AtomicU32,
    polls: AtomicU32,
}

struct Pusher {
    feed: mpsc::Receiver<Feed>,
    seen: Arc<Seen>,
}

#[async_trait]
impl Driver for Pusher {
    fn describe(&self) -> String {
        "pushing device".into()
    }

    async fn connect(&mut self) -> Result<(), DriverError> {
        self.seen.connects.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn disconnect(&mut self) {}

    fn pushes(&self) -> bool {
        true
    }

    async fn poll(&mut self, _: usize, _: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        self.seen.polls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn changes(&mut self, out: &mut Vec<(usize, Reading)>) -> Result<(), DriverError> {
        match self.feed.recv().await {
            Some(Feed::Change(index, reading)) => {
                out.push((index, reading));
                Ok(())
            }
            Some(Feed::Drop(why)) => Err(DriverError::Link(why)),
            None => std::future::pending().await,
        }
    }

    async fn write(&mut self, index: usize, raw: &Value) -> Result<(), DriverError> {
        if raw == &Value::Int(13) {
            return Err(DriverError::Device("BadOutOfRange".into()));
        }
        self.seen.writes.lock().unwrap().push((index, raw.clone()));
        Ok(())
    }
}

async fn start(options: serde_json::Value) -> (Run, mpsc::Sender<Feed>, Arc<Seen>) {
    let device = Device::build(&options, &Typed, &[], "/dev").unwrap();
    let (feed, inbox) = mpsc::channel(16);
    let inbox = Mutex::new(Some(inbox));
    let seen = Arc::new(Seen::default());
    let shared = Arc::clone(&seen);
    let make: MakeDriver = Box::new(move |_| {
        let feed = inbox.lock().unwrap().take().ok_or("made twice")?;
        Ok(Box::new(Pusher {
            feed,
            seen: Arc::clone(&shared),
        }))
    });
    let run = run(IndustrialBridge::new("test", "push", device, make)).await;
    (run, feed, seen)
}

#[tokio::test]
async fn a_pushing_device_publishes_what_it_sends_with_its_quality() {
    let (mut run, feed, seen) = start(json!({"interval_ms": 10, "points": [
        {"name": "a", "source": "ns=2;s=A"},
        {"name": "b", "source": "ns=2;s=B", "scale": {"gain": 10}}
    ]}))
    .await;
    assert!(run.until(|r| r.state().as_deref() == Some("up")).await);
    let send = |index, reading| feed.send(Feed::Change(index, reading));
    send(0, Reading::Good(Value::Int(5))).await.unwrap();
    send(
        1,
        Reading::Uncertain(Value::Float(1.5), "UncertainLastUsableValue".into()),
    )
    .await
    .unwrap();
    assert!(
        run.until(|r| r.at("/dev/b").is_some() && r.at("/dev/_quality/b").is_some())
            .await
    );
    assert_eq!(run.at("/dev/a"), Some(&Value::Int(5)));
    assert_eq!(run.at("/dev/b"), Some(&Value::Float(15.0)), "scaled");
    assert_eq!(
        run.at("/dev/_quality/b"),
        Some(&Value::String("UncertainLastUsableValue".into()))
    );
    send(1, Reading::Good(Value::Float(1.5))).await.unwrap();
    send(0, Reading::Bad("BadNodeIdUnknown".into()))
        .await
        .unwrap();
    assert!(
        run.until(|r| r.at("/dev/_quality/b") == Some(&Value::Null)
            && r.at("/dev/_quality/a") == Some(&Value::String("BadNodeIdUnknown".into())))
            .await
    );
    assert_eq!(
        run.at("/dev/a"),
        Some(&Value::Int(5)),
        "a bad reading keeps the value"
    );
    assert_eq!(
        seen.polls.load(Ordering::SeqCst),
        0,
        "a pushing device is not polled"
    );
    run.bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_pushing_device_takes_writes_and_comes_back_after_a_drop() {
    let (mut run, feed, seen) = start(json!({"writes": true, "points": [
        {"name": "sp", "source": "ns=2;s=SP", "access": "readwrite", "scale": {"gain": 0.5}},
        {"name": "cmd", "source": "ns=2;s=Cmd", "access": "write"}
    ]}))
    .await;
    assert!(run.until(|r| r.state().as_deref() == Some("up")).await);
    feed.send(Feed::Change(0, Reading::Good(Value::Int(20))))
        .await
        .unwrap();
    assert!(run.until(|r| r.at("/dev/sp").is_some()).await);
    run.write("/dev/sp", Value::Float(12.0)).await;
    run.write("/dev/cmd", Value::Int(13)).await;
    assert!(run.until(|r| !r.errors.is_empty()).await);
    assert!(run.errors[0].contains("BadOutOfRange"), "{:?}", run.errors);
    assert_eq!(
        *seen.writes.lock().unwrap(),
        vec![(0, Value::Float(24.0))],
        "the raw value, unscaled"
    );
    assert_eq!(
        run.at("/dev/cmd"),
        Some(&Value::Null),
        "refused: nothing to put back"
    );

    feed.send(Feed::Drop("the session closed".into()))
        .await
        .unwrap();
    assert!(
        run.until(|r| r.links == [true, false, true] && r.state().as_deref() == Some("up"))
            .await
    );
    assert_eq!(seen.connects.load(Ordering::SeqCst), 2);
    run.bridge.stop().await.unwrap();
}
