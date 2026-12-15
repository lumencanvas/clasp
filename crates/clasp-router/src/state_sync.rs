//! Late-joiner Param state between pods.
//!
//! The bus follows interest, so with in-memory state a pod holds a Param only
//! if one of its clients was subscribed when it was written. A client that
//! subscribes later on that pod would get an incomplete snapshot. So when a
//! pod starts to need a bus subject, [`BusInterest`] asks the other pods for
//! the values under it (see [`clasp_bus::state_sync`]); this module answers
//! such requests and applies the replies.
//!
//! A pod answers with the values it minted, and with those minted by pods
//! it takes as gone (see [`liveness`]). A value minted by a live pod is
//! that pod's to answer, so a request gets each value about once however
//! many pods hold it.
//!
//! A reply value goes through [`deliver_remote_set`], the path of a live SET
//! from another pod: it applies only if its `(revision, origin)` is greater
//! than what this pod holds, and only then reaches local subscribers. A
//! client that subscribed before the reply arrived therefore gets the
//! missing values as SETs right after its snapshot, and a value this pod
//! already has, or has newer, is not delivered again.
//!
//! What it does not do: values with no origin (written before cluster
//! revisions were on, for example restored with `--persist`) cannot be
//! ordered against other pods' and are not sent. A value's TTL travels as
//! its setting, so an absolute TTL starts again on the requesting pod. A
//! pod that is unreachable when the request goes out contributes nothing. A
//! value its live minting pod no longer holds (evicted under a state limit)
//! is not answered by the pods that still hold it.
//!
//! Each request makes every other pod scan its state, so requests for one
//! subject are paced (see [`REQUEST_INTERVAL`]): a client that subscribes and
//! unsubscribes in a loop costs the cluster one request per interval, not one
//! per SUBSCRIBE. A request that comes too soon is put off, not dropped, so
//! a value written while the pod had no interest still arrives.
//!
//! [`BusInterest`]: crate::bus_interest::BusInterest

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use clasp_bus::{
    state_reply_subject, subject_pattern, InboundSignal, PodBeat, SignalBus, StateEntry,
    StateReply, StateRequest, STATE_REQUEST_SUBJECT,
};
use clasp_core::{codec, Message, SetMessage};
use tracing::{debug, warn};

use crate::bus_interest::BusInterest;
use crate::state::RouterState;

pub(crate) mod liveness;
use liveness::PodLiveness;

/// Least time between two state requests for one subject.
pub(crate) const REQUEST_INTERVAL: Duration = Duration::from_secs(1);

/// Past this many remembered subjects, the ones whose interval is over are
/// forgotten.
const PACE_PRUNE_AT: usize = 4096;

/// How long a sent request is remembered, so it can be sent again if a pod
/// is taken as gone (see [`StateRequests::sent_since`]). Longer than a pod
/// takes to be taken as gone, plus a check interval.
const RECALL: Duration = Duration::from_secs(20);

/// Sends this pod's state requests, paced per subject.
pub(crate) struct StateRequests {
    bus: Arc<dyn SignalBus>,
    root: String,
    recent: parking_lot::Mutex<HashMap<String, Paced>>,
    /// The subjects requested in the last [`RECALL`], oldest first.
    sent: parking_lot::Mutex<VecDeque<(Instant, String)>>,
}

/// When a subject was last requested, and whether a later request for it is
/// already waiting for the interval to end.
struct Paced {
    sent: Instant,
    deferred: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Pace {
    Now,
    After(Duration),
    AlreadyDeferred,
}

impl StateRequests {
    pub(crate) fn new(bus: Arc<dyn SignalBus>, root: String) -> Arc<Self> {
        Arc::new(Self {
            bus,
            root,
            recent: parking_lot::Mutex::new(HashMap::new()),
            sent: parking_lot::Mutex::new(VecDeque::new()),
        })
    }

    /// Ask the other pods for the values under `subject`, now or, if it was
    /// asked for less than [`REQUEST_INTERVAL`] ago, once that interval ends.
    pub(crate) async fn request(self: &Arc<Self>, subject: &str) {
        let Some(pattern) = subject_pattern(&self.root, subject) else {
            return;
        };
        match self.pace(subject, Instant::now()) {
            Pace::Now => self.send(subject, pattern).await,
            Pace::After(delay) => {
                let this = Arc::clone(self);
                let subject = subject.to_string();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    this.recent.lock().insert(
                        subject.clone(),
                        Paced {
                            sent: Instant::now(),
                            deferred: false,
                        },
                    );
                    this.send(&subject, pattern).await;
                });
            }
            Pace::AlreadyDeferred => {}
        }
    }

    fn pace(&self, subject: &str, now: Instant) -> Pace {
        let mut recent = self.recent.lock();
        if recent.len() >= PACE_PRUNE_AT {
            recent.retain(|_, p| p.deferred || now.duration_since(p.sent) < REQUEST_INTERVAL);
        }
        match recent.get_mut(subject) {
            Some(p) if now.duration_since(p.sent) < REQUEST_INTERVAL => {
                if p.deferred {
                    Pace::AlreadyDeferred
                } else {
                    p.deferred = true;
                    Pace::After(REQUEST_INTERVAL - now.duration_since(p.sent))
                }
            }
            _ => {
                recent.insert(
                    subject.to_string(),
                    Paced {
                        sent: now,
                        deferred: false,
                    },
                );
                Pace::Now
            }
        }
    }

    /// The subjects requested at or after `since`, each once. A pod taken
    /// as gone may have held values nobody else answered to them.
    pub(crate) fn sent_since(&self, since: Instant) -> Vec<String> {
        let sent = self.sent.lock();
        let mut seen = HashSet::new();
        sent.iter()
            .rev()
            .take_while(|(at, _)| *at >= since)
            .filter(|(_, subject)| seen.insert(subject.as_str()))
            .map(|(_, subject)| subject.clone())
            .collect()
    }

    fn remember(&self, subject: &str, now: Instant) {
        let mut sent = self.sent.lock();
        while sent
            .front()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) > RECALL)
        {
            sent.pop_front();
        }
        sent.push_back((now, subject.to_string()));
    }

    async fn send(&self, subject: &str, pattern: String) {
        self.remember(subject, Instant::now());
        let request = StateRequest { pattern };
        crate::telemetry::state_sync_request("sent");
        if let Err(e) = self
            .bus
            .publish(STATE_REQUEST_SUBJECT, request.encode())
            .await
        {
            warn!("State request for {} failed: {}", subject, e);
        }
    }
}

/// Most state requests this pod answers at once. Each answer scans and
/// encodes the matching state on a runtime worker; more requests wait, so a
/// burst of them (a pod restarting with many subscriptions) leaves the other
/// workers to client traffic.
pub(crate) const MAX_CONCURRENT_ANSWERS: usize = 2;

/// Most bytes in one reply chunk. A large answer goes out as several
/// chunks, each well under the NATS default payload limit (1 MB).
pub(crate) const REPLY_CHUNK_BYTES: usize = 256 * 1024;

/// Handle a state-sync signal from another pod: a request, a reply or a
/// beat. Every one of them shows its sender is alive, except a beat that
/// says it is leaving.
pub(crate) fn inbound(
    signal: &InboundSignal,
    state: &Arc<RouterState>,
    bus: &Arc<BusInterest>,
    deliverer: &crate::delivery::Deliverer,
) {
    if clasp_bus::is_pod_beat_subject(&signal.subject) {
        if PodBeat::decode(&signal.payload) == Ok(PodBeat::Leaving) {
            if let Some(last) = bus.liveness().left(&signal.origin) {
                debug!("Pod {} is leaving", signal.origin);
                bus.refetch_since(last);
            }
            return;
        }
        bus.liveness().heard(&signal.origin, Instant::now());
    } else if clasp_bus::is_state_request_subject(&signal.subject) {
        bus.liveness().heard(&signal.origin, Instant::now());
        respond(signal, state, bus);
    } else if clasp_bus::is_state_reply_subject(&signal.subject) {
        bus.liveness().heard(&signal.origin, Instant::now());
        apply(signal, deliverer);
    }
}

/// Answer a state request from another pod with the values this pod holds
/// under the requested pattern that are its to answer (see
/// [`answer_chunks`]). The work runs on its own task, so a large answer does
/// not hold up the inbound bus.
pub(crate) fn respond(signal: &InboundSignal, state: &Arc<RouterState>, bus: &Arc<BusInterest>) {
    let request = match StateRequest::decode(&signal.payload) {
        Ok(request) => request,
        Err(e) => {
            warn!("Dropped a state request from {}: {}", signal.origin, e);
            return;
        }
    };
    crate::telemetry::state_sync_request("answered");
    let reply_subject = state_reply_subject(&signal.origin);
    let requester = signal.origin.clone();
    let state = Arc::clone(state);
    let bus = Arc::clone(bus);
    let permits = Arc::clone(bus.answer_permits());
    tokio::spawn(async move {
        let Ok(_permit) = permits.acquire_owned().await else {
            return;
        };
        let chunks = answer_chunks(&state, bus.liveness(), &request.pattern, Instant::now());
        debug!(
            "Answering {}'s state request for {} with {} chunk(s)",
            requester,
            request.pattern,
            chunks.len()
        );
        for chunk in chunks {
            if let Err(e) = bus.publish_subject(&reply_subject, chunk).await {
                warn!(
                    "State reply to {} for {} failed: {}",
                    requester, request.pattern, e
                );
                return;
            }
        }
    });
}

/// The values under `pattern` this pod answers for at `now`: those it
/// minted, and those minted by a pod it does not take as alive.
pub(crate) fn answer_chunks(
    state: &RouterState,
    pods: &PodLiveness,
    pattern: &str,
    now: Instant,
) -> Vec<Bytes> {
    let own = state.cluster_origin();
    let alive = pods.alive(now);
    reply_chunks(state, pattern, REPLY_CHUNK_BYTES, |origin| {
        own.as_deref() == Some(origin) || !alive.contains(origin)
    })
}

/// The values under `pattern` whose origin `keep` accepts, as encoded reply
/// chunks of at most `chunk_bytes` each (a single value larger than that
/// gets a chunk of its own). Values with no origin are left out.
pub(crate) fn reply_chunks(
    state: &RouterState,
    pattern: &str,
    chunk_bytes: usize,
    keep: impl Fn(&str) -> bool,
) -> Vec<Bytes> {
    let mut chunks = Vec::new();
    let mut reply = StateReply::default();
    let mut size = 1;
    let mut params = 0;
    for (address, param) in state.get_matching(pattern) {
        let Some(origin) = param.origin.filter(|origin| keep(origin)) else {
            continue;
        };
        let set = Message::Set(SetMessage {
            address,
            value: param.value,
            revision: Some(param.revision),
            lock: false,
            unlock: false,
            ttl: param.ttl,
        });
        let Ok(frame) = codec::encode(&set) else {
            continue;
        };
        let entry = StateEntry { origin, frame };
        let len = StateReply::entry_len(&entry);
        if !reply.entries.is_empty() && size + len > chunk_bytes {
            chunks.push(std::mem::take(&mut reply).encode());
            size = 1;
        }
        size += len;
        params += 1;
        reply.entries.push(entry);
    }
    if !reply.entries.is_empty() {
        chunks.push(reply.encode());
    }
    crate::telemetry::state_sync_params("sent", params);
    chunks
}

/// Apply a state reply: every value goes through the path of a live SET from
/// its origin pod. Anything in the reply that is not a SET is dropped.
pub(crate) fn apply(signal: &InboundSignal, deliverer: &crate::delivery::Deliverer) {
    let reply = match StateReply::decode(&signal.payload) {
        Ok(reply) => reply,
        Err(e) => {
            warn!("Dropped a state reply from {}: {}", signal.origin, e);
            return;
        }
    };
    let mut params = 0;
    for entry in &reply.entries {
        let Ok((message @ Message::Set(_), _)) = codec::decode(&entry.frame) else {
            continue;
        };
        params += 1;
        deliverer.deliver_remote_set(&message, &entry.frame, &entry.origin);
    }
    crate::telemetry::state_sync_params("received", params);
}

#[cfg(test)]
mod answer_tests;

#[cfg(test)]
mod minted_tests;

#[cfg(test)]
mod recall_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::Value;

    fn state_with(values: &[(&str, i64)]) -> RouterState {
        let state = RouterState::new();
        state.enable_cluster_revisions("pod-a");
        for (address, value) in values {
            state.apply_remote(address, Value::Int(*value), 10, Some("pod-a"), "w", None);
        }
        state
    }

    fn decoded(chunks: &[Bytes]) -> Vec<(String, String, Value, u64)> {
        let mut out = Vec::new();
        for chunk in chunks {
            for entry in StateReply::decode(chunk).unwrap().entries {
                let Ok((Message::Set(set), _)) = codec::decode(&entry.frame) else {
                    panic!("not a SET");
                };
                out.push((entry.origin, set.address, set.value, set.revision.unwrap()));
            }
        }
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    #[test]
    fn a_reply_carries_the_matching_values_with_origin_and_revision() {
        let state = state_with(&[("/room/a", 1), ("/room/b", 2), ("/lights/1", 3)]);
        let chunks = reply_chunks(&state, "/room/**", REPLY_CHUNK_BYTES, |_| true);
        assert_eq!(chunks.len(), 1);
        assert_eq!(
            decoded(&chunks),
            vec![
                ("pod-a".into(), "/room/a".into(), Value::Int(1), 10),
                ("pod-a".into(), "/room/b".into(), Value::Int(2), 10),
            ]
        );
        assert!(reply_chunks(&state, "/audio/**", REPLY_CHUNK_BYTES, |_| true).is_empty());
    }

    /// A value keeps the origin that minted it, whichever pod relays it, so
    /// every pod orders it the same way.
    #[test]
    fn a_reply_value_keeps_its_minting_origin() {
        let source = state_with(&[("/room/a", 1)]);
        let chunks = reply_chunks(&source, "/room/**", REPLY_CHUNK_BYTES, |_| true);
        let state = Arc::new(RouterState::new());
        let signal = InboundSignal {
            subject: state_reply_subject("pod-b"),
            origin: "pod-c".to_string(),
            payload: chunks[0].to_vec(),
        };
        let deliverer = crate::delivery::Deliverer::new(
            Default::default(),
            Default::default(),
            Arc::clone(&state),
            None,
        );
        apply(&signal, &deliverer);
        let held = state.get_state("/room/a").expect("applied");
        assert_eq!(held.value, Value::Int(1));
        assert_eq!(held.revision, 10);
        assert_eq!(held.origin.as_deref(), Some("pod-a"));
    }

    #[test]
    fn requests_for_one_subject_are_paced_not_dropped() {
        let requests = StateRequests::new(
            Arc::new(clasp_bus::LocalSignalBus::new()),
            "clasp".to_string(),
        );
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(requests.pace("clasp.a", t0), Pace::Now);
        assert_eq!(requests.pace("clasp.b", t0), Pace::Now, "per subject");
        assert_eq!(
            requests.pace("clasp.a", t0 + ms(300)),
            Pace::After(ms(700)),
            "too soon: put off to the end of the interval"
        );
        assert_eq!(
            requests.pace("clasp.a", t0 + ms(600)),
            Pace::AlreadyDeferred,
            "one deferred request covers every re-acquire before it"
        );
        assert_eq!(requests.pace("clasp.b", t0 + REQUEST_INTERVAL), Pace::Now);
    }

    #[test]
    fn a_large_answer_is_split_into_chunks() {
        let values: Vec<(String, i64)> = (0..50).map(|i| (format!("/room/{i}"), i)).collect();
        let refs: Vec<(&str, i64)> = values.iter().map(|(a, v)| (a.as_str(), *v)).collect();
        let state = state_with(&refs);
        let chunks = reply_chunks(&state, "/room/**", 200, |_| true);
        assert!(chunks.len() > 1, "{} chunk(s)", chunks.len());
        assert!(chunks.iter().all(|c| c.len() <= 200));
        assert_eq!(decoded(&chunks).len(), 50);
    }
}
