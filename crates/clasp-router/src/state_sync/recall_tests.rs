//! A pod publishes a beat while it serves and says when it leaves. When
//! another pod is taken as gone, this pod asks again for the subjects it
//! requested since that pod was last heard from: the others left that pod's
//! values to it, and it never answered.

use super::liveness::DEAD_AFTER;
use super::*;
use async_trait::async_trait;
use clasp_bus::{BusResult, POD_BEAT_SUBJECT};

/// A cross-pod bus that records what is published on the state-sync
/// subjects: the pattern of each request, and each beat.
#[derive(Default)]
struct SyncBus {
    requested: parking_lot::Mutex<Vec<String>>,
    beats: parking_lot::Mutex<Vec<PodBeat>>,
}

#[async_trait]
impl SignalBus for SyncBus {
    async fn publish(&self, subject: &str, payload: Bytes) -> BusResult<()> {
        if subject == STATE_REQUEST_SUBJECT {
            let request = StateRequest::decode(&payload).unwrap();
            self.requested.lock().push(request.pattern);
        } else if subject == POD_BEAT_SUBJECT {
            self.beats.lock().push(PodBeat::decode(&payload).unwrap());
        }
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

async fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[test]
fn sent_since_lists_each_later_subject_once() {
    let requests = StateRequests::new(
        Arc::new(clasp_bus::LocalSignalBus::new()),
        "clasp".to_string(),
    );
    let t0 = Instant::now();
    let s = Duration::from_secs;
    requests.remember("clasp.a", t0);
    requests.remember("clasp.b", t0 + s(1));
    requests.remember("clasp.c", t0 + s(2));
    requests.remember("clasp.b", t0 + s(3));
    let mut since = requests.sent_since(t0 + s(1));
    since.sort();
    assert_eq!(since, vec!["clasp.b", "clasp.c"]);
}

#[test]
fn requests_older_than_the_recall_window_are_forgotten() {
    let requests = StateRequests::new(
        Arc::new(clasp_bus::LocalSignalBus::new()),
        "clasp".to_string(),
    );
    let t0 = Instant::now();
    requests.remember("clasp.a", t0);
    requests.remember("clasp.b", t0 + RECALL + Duration::from_secs(1));
    assert_eq!(requests.sent_since(t0), vec!["clasp.b"]);
}

#[tokio::test]
async fn a_gone_pod_makes_the_held_subjects_requested_since_its_last_beat_go_out_again() {
    let bus = Arc::new(SyncBus::default());
    let interest = BusInterest::new(bus.clone());
    assert!(interest.ensure_state_sync("pod-a").await);
    let session = "s1".to_string();

    interest.add(&session, 1, "/early/**").await;
    interest.settled().await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    let last_beat = Instant::now();
    interest.liveness().heard("pod-b", last_beat);
    interest.add(&session, 2, "/late/**").await;
    interest.add(&session, 3, "/dropped/**").await;
    interest.settled().await;
    interest.remove(&session, 3).await;
    interest.settled().await;
    let first = bus.requested.lock().clone();
    assert_eq!(first.len(), 3, "{first:?}");

    interest.expire_pods(last_beat + DEAD_AFTER);
    // Requested under a second ago, so the request waits for its interval.
    wait_until("the late subject again", || bus.requested.lock().len() == 4).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let all = bus.requested.lock().clone();
    assert_eq!(
        all[3..],
        first[1..2],
        "only the held subject requested after the last beat: {all:?}"
    );
}

#[tokio::test]
async fn a_pod_beats_once_ready_and_says_when_it_leaves() {
    let bus = Arc::new(SyncBus::default());
    let interest = Arc::new(BusInterest::new(bus.clone()));
    interest.publish_beat(PodBeat::Alive).await;
    assert!(
        bus.beats.lock().is_empty(),
        "no beat before state sync is ready"
    );

    assert!(interest.ensure_state_sync("pod-a").await);
    assert_eq!(*bus.beats.lock(), vec![PodBeat::Alive]);

    let (stop, shutdown) = tokio::sync::watch::channel(false);
    crate::bus_interest::spawn_resync(Arc::clone(&interest), shutdown, ());
    stop.send(true).unwrap();
    wait_until("the leaving beat", || {
        bus.beats.lock().last() == Some(&PodBeat::Leaving)
    })
    .await;
}
