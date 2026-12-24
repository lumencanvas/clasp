//! What else rides on the bus beside the interest counts: late-joiner
//! state sync, pod liveness, and the param buckets' write-back.

use super::*;

impl BusInterest {
    /// Use the param buckets through `store` from now on, in place of the
    /// store of an earlier serve run. Called at serve time, before any
    /// subject is subscribed.
    #[cfg(feature = "nats")]
    pub(crate) fn set_param_store(&self, store: Arc<crate::param_store::ParamStore>) {
        *self.param_store.write() = Some(store);
    }

    /// The param buckets, if the router serves with them.
    #[cfg(feature = "nats")]
    pub(crate) fn param_store(&self) -> Option<Arc<crate::param_store::ParamStore>> {
        self.param_store.read().clone()
    }

    /// Turn late-joiner state requests on or off (on by default).
    pub(crate) fn set_state_sync(&self, enabled: bool) {
        self.state_sync.store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn state_sync_enabled(&self) -> bool {
        self.state_sync.load(Ordering::Relaxed)
    }

    /// Subscribe the state request subject, this pod's reply subject and the
    /// pod beat subject, unless done already, then say this pod is alive.
    /// Like the mailbox, they belong to the pod and are kept for the life of
    /// the router. Returns whether state sync is ready.
    pub(crate) async fn ensure_state_sync(&self, pod_id: &str) -> bool {
        if !self.is_active() || !self.state_sync_enabled() {
            return false;
        }
        let _setup = self.state_sync_setup.lock().await;
        if self.state_sync_ready.load(Ordering::Acquire) {
            return true;
        }
        let reply = clasp_bus::state_reply_subject(pod_id);
        for subject in [
            clasp_bus::STATE_REQUEST_SUBJECT,
            reply.as_str(),
            POD_BEAT_SUBJECT,
        ] {
            if let Err(e) = self.bus.subscribe(subject).await {
                warn!(
                    "Signal bus subscribe to {} failed: {}. Pods that start to need a subject \
                     will not fetch its values from this pod, or this pod from them",
                    subject, e
                );
                return false;
            }
        }
        self.state_sync_ready.store(true, Ordering::Release);
        self.publish_beat(PodBeat::Alive).await;
        true
    }

    /// Which other pods are alive.
    pub(crate) fn liveness(&self) -> &crate::state_sync::liveness::PodLiveness {
        &self.liveness
    }

    /// Tell the other pods this pod is alive, or leaving. Only once state
    /// sync is ready: a pod that answers no requests must not claim values.
    pub(crate) async fn publish_beat(&self, beat: PodBeat) {
        if !self.state_sync_ready.load(Ordering::Acquire) {
            return;
        }
        if let Err(e) = self.publish_subject(POD_BEAT_SUBJECT, beat.encode()).await {
            debug!("Pod beat failed: {}", e);
        }
    }

    /// Take the pods not heard from lately as gone, and ask again for what
    /// they may have held.
    pub(crate) fn expire_pods(&self, now: Instant) {
        for (pod, last) in self.liveness.expire(now) {
            debug!("Pod {} not heard from since {:?}; taken as gone", pod, last);
            self.refetch_since(last);
        }
    }

    /// Ask the other pods again for each subject this pod still holds that
    /// it requested at or after `since`. Used when a pod is taken as gone:
    /// the others left its values to it, and it never answered.
    pub(crate) fn refetch_since(&self, since: Instant) {
        let subjects = self.state_requests.sent_since(since);
        let interest = self.interest.lock();
        for subject in subjects {
            if interest.counts.contains_key(&subject) {
                self.queue(BusOp::Subscribe {
                    subject,
                    fetch: true,
                });
            }
        }
    }

    /// Permits for answering other pods' state requests (see
    /// [`crate::state_sync::MAX_CONCURRENT_ANSWERS`]).
    pub(crate) fn answer_permits(&self) -> &Arc<tokio::sync::Semaphore> {
        &self.answer_permits
    }
}
