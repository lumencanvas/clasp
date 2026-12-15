//! Tests for settled snapshots.

use super::*;
use crate::session::SessionId;
use crate::state::RouterState;
use crate::subscription::{Subscription, SubscriptionManager};
use bytes::Bytes;
use clasp_core::{SubscribeOptions, Value};
use clasp_transport::{DropPolicy, PushOutcome, TransportSender};
use dashmap::DashMap;
use std::collections::HashMap;
use std::sync::Mutex;

/// Records every frame, reliable or not, in the order it was queued.
struct Recorder(Arc<Mutex<Vec<Bytes>>>);

#[async_trait::async_trait]
impl TransportSender for Recorder {
    async fn send(&self, data: Bytes) -> clasp_transport::Result<()> {
        self.0.lock().unwrap().push(data);
        Ok(())
    }
    fn try_send(&self, data: Bytes) -> clasp_transport::Result<()> {
        self.0.lock().unwrap().push(data);
        Ok(())
    }
    fn try_send_classified(
        &self,
        data: Bytes,
        _policy: DropPolicy,
        _key: Option<Arc<str>>,
    ) -> clasp_transport::Result<PushOutcome> {
        self.0.lock().unwrap().push(data);
        Ok(PushOutcome::Queued)
    }
    fn is_connected(&self) -> bool {
        true
    }
    async fn close(&self) -> clasp_transport::Result<()> {
        Ok(())
    }
}

struct Rig {
    deliverer: Deliverer,
    state: Arc<RouterState>,
    session: Arc<Session>,
    frames: Arc<Mutex<Vec<Bytes>>>,
}

/// A deliverer with one session subscribed to `/a/**`.
fn rig() -> Rig {
    let frames = Arc::new(Mutex::new(Vec::new()));
    let session = Arc::new(Session::new(
        Arc::new(Recorder(Arc::clone(&frames))),
        "rec".to_string(),
        vec![],
    ));
    let sessions: Arc<DashMap<SessionId, Arc<Session>>> = Arc::new(DashMap::new());
    sessions.insert(session.id.clone(), Arc::clone(&session));
    let subscriptions = Arc::new(SubscriptionManager::new());
    subscriptions.add(
        Subscription::new(
            1,
            session.id.clone(),
            "/a/**",
            vec![],
            SubscribeOptions::default(),
        )
        .unwrap(),
    );
    let state = Arc::new(RouterState::new());
    let deliverer = Deliverer::new(sessions, subscriptions, Arc::clone(&state), None);
    Rig {
        deliverer,
        state,
        session,
        frames,
    }
}

/// What a client holds after applying every frame in order.
fn client_view(frames: &[Bytes]) -> HashMap<String, Value> {
    let mut view = HashMap::new();
    for frame in frames {
        match codec::decode(frame).unwrap().0 {
            Message::Set(set) => {
                view.insert(set.address, set.value);
            }
            Message::Snapshot(snapshot) => {
                for param in snapshot.params {
                    view.insert(param.address, param.value);
                }
            }
            _ => {}
        }
    }
    view
}

#[tokio::test]
async fn a_write_between_reading_and_queueing_a_snapshot_is_sent_again() {
    let rig = rig();
    rig.deliverer
        .write("/a/x", Value::Int(5), "writer", None)
        .unwrap();
    rig.deliverer
        .write("/a/y", Value::Int(1), "writer", None)
        .unwrap();
    rig.frames.lock().unwrap().clear();

    // The subscribe handler reads the snapshot; a write lands and is
    // queued before the snapshot is.
    let snapshot = rig.state.snapshot("/a/**").params;
    rig.deliverer
        .write("/a/x", Value::Int(6), "writer", None)
        .unwrap();
    rig.deliverer
        .send_live_snapshot(&rig.session, snapshot, false)
        .await;

    let frames = rig.frames.lock().unwrap().clone();
    let view = client_view(&frames);
    assert_eq!(view.get("/a/x"), Some(&Value::Int(6)));
    assert_eq!(view.get("/a/y"), Some(&Value::Int(1)));
    // SET 6, SNAPSHOT, SET 6: nothing for the param that did not move.
    assert_eq!(frames.len(), 3);
}

#[tokio::test]
async fn an_unmoved_snapshot_is_sent_alone() {
    let rig = rig();
    rig.deliverer
        .write("/a/x", Value::Int(5), "writer", None)
        .unwrap();
    rig.frames.lock().unwrap().clear();
    let snapshot = rig.state.snapshot("/a/**").params;
    rig.deliverer
        .send_live_snapshot(&rig.session, snapshot, false)
        .await;
    assert_eq!(rig.frames.lock().unwrap().len(), 1);
}
