//! A pod answers a state request with the values it minted and those of pods
//! it takes as gone. A value minted by a pod that is alive is that pod's to
//! answer, so with many pods holding a subject a request gets each value
//! about once, not once per pod.

use super::liveness::PodLiveness;
use super::*;
use clasp_core::Value;

/// Pod a holds a value it minted, one minted by pod b and one by pod c.
fn held_by_pod_a() -> RouterState {
    let state = RouterState::new();
    state.enable_cluster_revisions("pod-a");
    for (address, origin) in [
        ("/room/own", "pod-a"),
        ("/room/live", "pod-b"),
        ("/room/gone", "pod-c"),
    ] {
        state.apply_remote(address, Value::Int(1), 10, Some(origin), "w", None);
    }
    state
}

fn addresses(chunks: &[Bytes]) -> Vec<String> {
    let mut out = Vec::new();
    for chunk in chunks {
        for entry in StateReply::decode(chunk).unwrap().entries {
            let Ok((Message::Set(set), _)) = codec::decode(&entry.frame) else {
                panic!("not a SET");
            };
            out.push(set.address);
        }
    }
    out.sort();
    out
}

#[test]
fn an_answer_leaves_out_values_a_live_pod_minted() {
    let state = held_by_pod_a();
    let pods = PodLiveness::default();
    let now = Instant::now();
    pods.heard("pod-b", now);
    let chunks = answer_chunks(&state, &pods, "/room/**", now);
    assert_eq!(addresses(&chunks), vec!["/room/gone", "/room/own"]);
}

#[test]
fn values_of_a_pod_not_heard_from_lately_are_answered() {
    let state = held_by_pod_a();
    let pods = PodLiveness::default();
    let then = Instant::now();
    pods.heard("pod-b", then);
    let later = then + liveness::DEAD_AFTER;
    let chunks = answer_chunks(&state, &pods, "/room/**", later);
    assert_eq!(
        addresses(&chunks),
        vec!["/room/gone", "/room/live", "/room/own"]
    );
}

#[tokio::test]
async fn a_request_is_a_sign_of_life() {
    let state = Arc::new(held_by_pod_a());
    let interest = Arc::new(BusInterest::new(Arc::new(clasp_bus::LocalSignalBus::new())));
    let deliverer = crate::delivery::Deliverer::new(
        Default::default(),
        Default::default(),
        Arc::clone(&state),
        None,
    );
    let request = InboundSignal {
        subject: STATE_REQUEST_SUBJECT.to_string(),
        origin: "pod-b".to_string(),
        payload: StateRequest {
            pattern: "/nothing/**".to_string(),
        }
        .encode()
        .to_vec(),
    };
    inbound(&request, &state, &interest, &deliverer);
    assert!(interest.liveness().alive(Instant::now()).contains("pod-b"));
}

#[test]
fn a_leaving_beat_makes_the_pod_gone_at_once() {
    let interest = Arc::new(BusInterest::new(Arc::new(clasp_bus::LocalSignalBus::new())));
    let state = Arc::new(RouterState::new());
    let deliverer = crate::delivery::Deliverer::new(
        Default::default(),
        Default::default(),
        Arc::clone(&state),
        None,
    );
    let beat = |kind: clasp_bus::PodBeat| InboundSignal {
        subject: clasp_bus::POD_BEAT_SUBJECT.to_string(),
        origin: "pod-b".to_string(),
        payload: kind.encode().to_vec(),
    };
    inbound(
        &beat(clasp_bus::PodBeat::Alive),
        &state,
        &interest,
        &deliverer,
    );
    assert!(interest.liveness().alive(Instant::now()).contains("pod-b"));
    inbound(
        &beat(clasp_bus::PodBeat::Leaving),
        &state,
        &interest,
        &deliverer,
    );
    assert!(!interest.liveness().alive(Instant::now()).contains("pod-b"));
}
