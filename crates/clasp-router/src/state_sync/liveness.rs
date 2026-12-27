//! Which other pods are alive, so a pod answers a state request only with
//! the values it minted itself and those whose minting pod is gone.
//!
//! Every pod publishes a beat on [`clasp_bus::POD_BEAT_SUBJECT`] every
//! [`BEAT_INTERVAL`], and a last one marked leaving when it shuts down. A pod
//! not heard from for [`DEAD_AFTER`] is taken as gone, and so is a pod never
//! heard from. The errors lean toward answering: a value answered by two
//! pods is applied once, but a value nobody answers is missing on the
//! requesting pod until it is next written.
//!
//! A pod that dies takes up to [`DEAD_AFTER`] to be taken as gone. A
//! request sent in that time gets none of its values, so when a pod is
//! taken as gone, each pod asks again for the subjects it requested since
//! that pod's last beat (see [`super::StateRequests::again_since`]).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// How often a pod publishes its beat.
pub(crate) const BEAT_INTERVAL: Duration = Duration::from_secs(3);

/// A pod not heard from for this long is taken as gone.
pub(crate) const DEAD_AFTER: Duration = Duration::from_secs(10);

/// When each other pod was last heard from.
#[derive(Default)]
pub(crate) struct PodLiveness {
    last_heard: parking_lot::Mutex<HashMap<String, Instant>>,
}

impl PodLiveness {
    /// `pod` was heard from at `now`.
    pub(crate) fn heard(&self, pod: &str, now: Instant) {
        let mut heard = self.last_heard.lock();
        match heard.get_mut(pod) {
            Some(last) => *last = (*last).max(now),
            None => {
                heard.insert(pod.to_string(), now);
            }
        }
    }

    /// `pod` said it is leaving. Returns when it was last heard from before,
    /// if it was taken as alive.
    pub(crate) fn left(&self, pod: &str) -> Option<Instant> {
        self.last_heard.lock().remove(pod)
    }

    /// The pods heard from less than [`DEAD_AFTER`] before `now`.
    pub(crate) fn alive(&self, now: Instant) -> HashSet<String> {
        self.last_heard
            .lock()
            .iter()
            .filter(|(_, last)| is_recent(**last, now))
            .map(|(pod, _)| pod.clone())
            .collect()
    }

    /// Forget the pods not heard from for [`DEAD_AFTER`] before `now`, and
    /// return each with when it was last heard from.
    pub(crate) fn expire(&self, now: Instant) -> Vec<(String, Instant)> {
        let mut gone = Vec::new();
        self.last_heard.lock().retain(|pod, last| {
            let alive = is_recent(*last, now);
            if !alive {
                gone.push((pod.clone(), *last));
            }
            alive
        });
        gone
    }

    /// How many other pods are taken as alive at `now`.
    #[cfg(any(feature = "metrics", test))]
    pub(crate) fn count(&self, now: Instant) -> usize {
        self.last_heard
            .lock()
            .values()
            .filter(|last| is_recent(**last, now))
            .count()
    }
}

impl PodLiveness {
    /// Every pod still remembered, with how long ago it was last heard
    /// from and whether that is recent enough to take it as alive. A pod
    /// taken as gone is forgotten at the next sweep.
    pub(crate) fn seen(&self, now: Instant) -> Vec<(String, Duration, bool)> {
        let mut seen: Vec<_> = self
            .last_heard
            .lock()
            .iter()
            .map(|(pod, last)| {
                (
                    pod.clone(),
                    now.saturating_duration_since(*last),
                    is_recent(*last, now),
                )
            })
            .collect();
        seen.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        seen
    }
}

fn is_recent(last: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last) < DEAD_AFTER
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pod_is_alive_until_dead_after_without_a_beat() {
        let pods = PodLiveness::default();
        let t0 = Instant::now();
        pods.heard("pod-b", t0);
        assert!(pods.alive(t0).contains("pod-b"));
        assert!(pods
            .alive(t0 + DEAD_AFTER - Duration::from_millis(1))
            .contains("pod-b"));
        assert!(!pods.alive(t0 + DEAD_AFTER).contains("pod-b"));
        assert!(
            !pods.alive(t0).contains("pod-c"),
            "never heard is not alive"
        );
    }

    #[test]
    fn a_late_beat_does_not_move_the_last_heard_back() {
        let pods = PodLiveness::default();
        let t0 = Instant::now();
        pods.heard("pod-b", t0 + Duration::from_secs(5));
        pods.heard("pod-b", t0);
        assert!(pods.alive(t0 + DEAD_AFTER).contains("pod-b"));
    }

    #[test]
    fn expire_returns_each_gone_pod_once_with_its_last_beat() {
        let pods = PodLiveness::default();
        let t0 = Instant::now();
        pods.heard("pod-b", t0);
        pods.heard("pod-c", t0 + Duration::from_secs(4));
        let later = t0 + DEAD_AFTER + Duration::from_secs(1);
        assert_eq!(pods.expire(later), vec![("pod-b".to_string(), t0)]);
        assert!(pods.expire(later).is_empty(), "forgotten once expired");
        assert_eq!(pods.count(later), 1);
    }

    #[test]
    fn a_leaving_pod_is_gone_at_once() {
        let pods = PodLiveness::default();
        let t0 = Instant::now();
        pods.heard("pod-b", t0);
        assert_eq!(pods.left("pod-b"), Some(t0));
        assert!(!pods.alive(t0).contains("pod-b"));
        assert_eq!(pods.left("pod-b"), None, "already gone");
    }
}
