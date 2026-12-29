//! A bridge driven by a test: `input` is what it "receives" from its
//! protocol, `output` records what it is asked to send, and it can be made
//! to fail its first starts.

use async_trait::async_trait;
use clasp_bridge::{Bridge, BridgeConfig, BridgeEvent};
use clasp_core::{Message, SetMessage, Value};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

/// What a test holds of its fake bridges.
#[derive(Clone, Default)]
pub(crate) struct Fake {
    /// Sends to the running bridge's event stream; dropping it ends the
    /// bridge, as a protocol that stopped.
    pub input: Arc<Mutex<Option<mpsc::Sender<BridgeEvent>>>>,
    pub output: Arc<Mutex<Vec<(String, Value)>>>,
    /// It keeps its own state, as a PLC: held values come apart, into
    /// `held`.
    pub keeps_state: Arc<AtomicBool>,
    pub held: Arc<Mutex<Vec<(String, Value)>>>,
    /// Starts that fail before one works.
    pub fail_starts: Arc<AtomicU32>,
    pub starts: Arc<AtomicU32>,
    pub stops: Arc<AtomicU32>,
}

impl Fake {
    pub(crate) fn bridge(&self) -> Box<dyn Bridge> {
        Box::new(FakeBridge {
            config: BridgeConfig::default(),
            fake: self.clone(),
        })
    }

    pub(crate) async fn send(&self, event: BridgeEvent) {
        let input = self.input.lock().clone().expect("the bridge is running");
        input.send(event).await.unwrap();
    }

    /// End the running bridge's event stream.
    pub(crate) fn end(&self) {
        self.input.lock().take();
    }
}

struct FakeBridge {
    config: BridgeConfig,
    fake: Fake,
}

#[async_trait]
impl Bridge for FakeBridge {
    fn config(&self) -> &BridgeConfig {
        &self.config
    }
    async fn start(&mut self) -> clasp_bridge::Result<mpsc::Receiver<BridgeEvent>> {
        self.fake.starts.fetch_add(1, Ordering::SeqCst);
        let failing = self.fake.fail_starts.load(Ordering::SeqCst);
        if failing > 0 {
            self.fake.fail_starts.store(failing - 1, Ordering::SeqCst);
            return Err(clasp_bridge::BridgeError::ConnectionFailed(
                "the port is in use".into(),
            ));
        }
        let (tx, rx) = mpsc::channel(16);
        *self.fake.input.lock() = Some(tx);
        Ok(rx)
    }
    async fn stop(&mut self) -> clasp_bridge::Result<()> {
        self.fake.stops.fetch_add(1, Ordering::SeqCst);
        self.fake.input.lock().take();
        Ok(())
    }
    async fn send(&self, message: Message) -> clasp_bridge::Result<()> {
        match message {
            Message::Set(set) => self.fake.output.lock().push((set.address, set.value)),
            Message::Snapshot(snapshot) => {
                let mut held = self.fake.held.lock();
                held.extend(snapshot.params.into_iter().map(|p| (p.address, p.value)));
            }
            _ => {}
        }
        Ok(())
    }
    fn is_running(&self) -> bool {
        true
    }
    fn namespace(&self) -> &str {
        "/fake"
    }
    fn sends_held_values(&self) -> bool {
        !self.fake.keeps_state.load(Ordering::SeqCst)
    }
}

pub(crate) fn set(address: &str, value: Value) -> BridgeEvent {
    BridgeEvent::ToClasp(Box::new(Message::Set(SetMessage {
        address: address.into(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })))
}

/// Wait until `check` holds, up to 5 s.
pub(crate) async fn until(check: impl Fn() -> bool) -> bool {
    for _ in 0..500 {
        if check() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    false
}
