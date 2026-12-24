//! The one task that makes the bus calls, in the order the interest counts
//! changed, and the resync after the bus reconnects.

use super::*;

/// How often the pod checks whether the bus has reconnected.
pub(super) const RESYNC_CHECK: Duration = Duration::from_secs(1);

/// A bus call for the worker, in the order the counts changed.
pub(super) enum BusOp {
    /// Subscribe `subject`; then, if `fetch`, ask the other pods for its
    /// values.
    Subscribe {
        subject: String,
        fetch: bool,
    },
    Unsubscribe(String),
    /// Answered once every call queued before it is made.
    #[cfg(test)]
    Settled(tokio::sync::oneshot::Sender<()>),
}

/// Watch `interest`'s bus for reconnects and resync after each, publish this
/// pod's beat and take silent pods as gone, until `shutdown` changes; then
/// say this pod is leaving. `alive` is held for the life of the task.
pub(crate) fn spawn_resync<G: Send + 'static>(
    interest: Arc<BusInterest>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
    alive: G,
) {
    let mut seen = interest.bus.reconnects();
    tokio::spawn(async move {
        let _alive = alive;
        let mut tick = tokio::time::interval(RESYNC_CHECK);
        let mut next_beat = Instant::now() + crate::state_sync::liveness::BEAT_INTERVAL;
        loop {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                _ = tick.tick() => {}
            }
            let now = interest.bus.reconnects();
            if now != seen {
                seen = now;
                warn!("Signal bus reconnected; fetching held subjects again");
                interest.resync();
            }
            let now = Instant::now();
            if now >= next_beat {
                next_beat = now + crate::state_sync::liveness::BEAT_INTERVAL;
                interest.publish_beat(PodBeat::Alive).await;
            }
            interest.expire_pods(now);
        }
        interest.publish_beat(PodBeat::Leaving).await;
    });
}

impl BusInterest {
    /// Hand `op` to the worker, starting it on first use.
    pub(super) fn queue(&self, op: BusOp) {
        self.worker.get_or_init(|| self.start_worker());
        let _ = self.ops.send(op);
    }

    pub(super) fn start_worker(&self) {
        let Some(mut ops) = self.ops_rx.lock().take() else {
            return;
        };
        let bus = Arc::clone(&self.bus);
        let requests = Arc::clone(&self.state_requests);
        let ready = Arc::clone(&self.state_sync_ready);
        #[cfg(feature = "nats")]
        let param_store = Arc::clone(&self.param_store);
        tokio::spawn(async move {
            while let Some(op) = ops.recv().await {
                match op {
                    BusOp::Subscribe { subject, fetch } => {
                        if let Err(e) = bus.subscribe(&subject).await {
                            warn!("Signal bus subscribe to {} failed: {}", subject, e);
                            continue;
                        }
                        // The request follows the SUBSCRIBE on the same
                        // connection, so the bus has the subscription before
                        // any pod answers and no live write in between is
                        // missed.
                        #[cfg(feature = "nats")]
                        {
                            let store = param_store.read().clone().filter(|_| fetch);
                            if let Some(store) = store {
                                // The buckets hold every value, so there is
                                // no one to ask. The fetch runs off the
                                // worker: a scan can take a while and other
                                // subscribes should not wait.
                                store.fetch(subject);
                                continue;
                            }
                        }
                        if fetch && ready.load(Ordering::Acquire) {
                            requests.request(&subject).await;
                        }
                    }
                    BusOp::Unsubscribe(subject) => {
                        if let Err(e) = bus.unsubscribe(&subject).await {
                            warn!("Signal bus unsubscribe from {} failed: {}", subject, e);
                        }
                    }
                    #[cfg(test)]
                    BusOp::Settled(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
    }
}
