//! Delivery of logged events to resumable and plain subscribers when their
//! queues are full, moved here from the router's lifecycle tests.

use super::*;
use crate::event_log::{EventLog, LoggedEvent, ReplayConfig, MAX_PENDING_DURING_CATCH_UP};
use bytes::Bytes;
use clasp_core::{PublishMessage, SignalType};
use clasp_transport::TransportSender;

/// A sender whose queue is always full.
struct FullSender;

#[async_trait::async_trait]
impl TransportSender for FullSender {
    async fn send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        Ok(())
    }
    fn try_send(&self, _data: Bytes) -> clasp_transport::Result<()> {
        Err(clasp_transport::TransportError::BufferFull)
    }
    fn is_connected(&self) -> bool {
        true
    }
    async fn close(&self) -> clasp_transport::Result<()> {
        Ok(())
    }
}

fn resumable_session(sender: Arc<dyn TransportSender>) -> Arc<Session> {
    let session = Arc::new(Session::new(sender, "s".into(), vec![]));
    session.resume_state().subscriptions.push(
        crate::subscription::Subscription::new(
            1,
            session.id.clone(),
            "/**",
            vec![],
            clasp_core::SubscribeOptions::default(),
        )
        .unwrap(),
    );
    session
}

fn logged_to(session: &Arc<Session>, event: &LoggedEvent) {
    let deliverer = Deliverer::new(
        Default::default(),
        Default::default(),
        Default::default(),
        None,
    );
    deliverer.deliver_logged(session, event, &Bytes::new());
}

fn publish_msg(address: &str) -> PublishMessage {
    PublishMessage {
        address: address.to_string(),
        signal: Some(SignalType::Event),
        value: None,
        payload: Some(clasp_core::Value::Int(1)),
        samples: None,
        rate: None,
        id: None,
        phase: None,
        timestamp: None,
        timeline: None,
    }
}

/// A resumable subscriber whose queue is full is disconnected rather
/// than losing a logged event; a plain one only counts a drop.
#[tokio::test]
async fn a_lagging_resumable_subscriber_is_disconnected() {
    let log = EventLog::new(ReplayConfig {
        patterns: vec!["/**".into()],
        ..Default::default()
    })
    .unwrap();
    let event = log
        .memory()
        .unwrap()
        .append(&publish_msg("/a"), &"w".to_string(), |e| e.clone())
        .unwrap();

    let lagging = resumable_session(Arc::new(FullSender));
    logged_to(&lagging, &event);
    assert!(!lagging.begin_disconnect(), "already disconnecting");

    let plain = Arc::new(Session::new(Arc::new(FullSender), "p".into(), vec![]));
    logged_to(&plain, &event);
    assert!(plain.begin_disconnect(), "one drop does not disconnect");
}

/// Holding more events than allowed during a catch-up ends the session.
#[tokio::test]
async fn a_catch_up_that_holds_too_much_overflows() {
    let log = EventLog::new(ReplayConfig {
        patterns: vec!["/**".into()],
        ..Default::default()
    })
    .unwrap();
    let event = log
        .memory()
        .unwrap()
        .append(&publish_msg("/a"), &"w".to_string(), |e| e.clone())
        .unwrap();
    let session = resumable_session(Arc::new(FullSender));
    session.resume_state().pending = Some(Vec::new());
    for _ in 0..MAX_PENDING_DURING_CATCH_UP {
        logged_to(&session, &event);
    }
    assert!(!session.resume_state().overflowed);
    logged_to(&session, &event);
    assert!(session.resume_state().overflowed);
}
