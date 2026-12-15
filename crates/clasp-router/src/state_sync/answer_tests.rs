//! Answers to state requests wait for a permit, so a burst of requests
//! cannot put every runtime worker on state scans at once.

use super::*;
use async_trait::async_trait;
use clasp_bus::BusResult;
use clasp_core::Value;

/// A cross-pod bus that records the subjects published to.
#[derive(Default)]
struct PublishBus {
    published: parking_lot::Mutex<Vec<String>>,
}

#[async_trait]
impl SignalBus for PublishBus {
    async fn publish(&self, subject: &str, _payload: Bytes) -> BusResult<()> {
        self.published.lock().push(subject.to_string());
        Ok(())
    }
    async fn subscribe(&self, _subject: &str) -> BusResult<()> {
        Ok(())
    }
    async fn unsubscribe(&self, _subject: &str) -> BusResult<()> {
        Ok(())
    }
    fn is_local(&self) -> bool {
        false
    }
}

fn request_from(origin: &str, pattern: &str) -> InboundSignal {
    InboundSignal {
        subject: STATE_REQUEST_SUBJECT.to_string(),
        origin: origin.to_string(),
        payload: StateRequest {
            pattern: pattern.to_string(),
        }
        .encode()
        .to_vec(),
    }
}

#[tokio::test]
async fn an_answer_waits_for_a_permit() {
    let bus = Arc::new(PublishBus::default());
    let interest = Arc::new(BusInterest::new(bus.clone()));
    let state = Arc::new(RouterState::new());
    state.enable_cluster_revisions("pod-a");
    state.apply_remote("/room/a", Value::Int(1), 10, Some("pod-a"), "w", None);
    let reply = state_reply_subject("pod-b");
    let replied = || bus.published.lock().contains(&reply);

    let held = Arc::clone(interest.answer_permits())
        .acquire_many_owned(MAX_CONCURRENT_ANSWERS as u32)
        .await
        .unwrap();
    respond(&request_from("pod-b", "/room/**"), &state, &interest);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!replied(), "answered with every permit taken");

    drop(held);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !replied() {
        assert!(
            Instant::now() < deadline,
            "no answer once a permit was free"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
