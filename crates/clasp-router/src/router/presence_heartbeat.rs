//! The presence heartbeat: this pod refreshes its sessions in the presence
//! store and evicts those another pod has taken over.

use super::*;

impl Router {
    /// Start the one task that keeps this pod's presence entries alive.
    ///
    /// Each tick it refreshes every HELLO session in a single store call. The
    /// store answers with the sessions another pod has since registered, and
    /// those are evicted here: the newest registration wins. A failed
    /// heartbeat is logged once per failure streak and retried on the next
    /// tick; the task only ends with the router.
    pub(super) fn start_presence_heartbeat_task(&self) {
        let sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let bus_interest = Arc::clone(&self.bus_interest);
        let p2p_capabilities = Arc::clone(&self.p2p_capabilities);
        let presence = Arc::clone(&self.presence);
        let running = Arc::clone(&self.running);
        let period = self.presence_heartbeat;
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            // Sessions are registered as they connect, so the first refresh
            // is due one period from now.
            let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut failing = false;

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = ticker.tick() => {}
                }

                if !*running.read() {
                    break;
                }

                // A store call that hangs must not hold the task past a
                // shutdown, so the pass is abandoned when the router stops.
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = presence_heartbeat_pass(
                        &presence,
                        &sessions,
                        &subscriptions,
                        &bus_interest,
                        &p2p_capabilities,
                        &mut failing,
                    ) => {}
                }
            }

            debug!("Presence heartbeat task stopped");
        });
    }
}

/// One presence heartbeat: refresh every recorded session in a single store
/// call and act on the answer.
///
/// `failing` carries the failure streak across passes so an unreachable store
/// produces one warning, not one per tick.
pub(super) async fn presence_heartbeat_pass(
    presence: &SessionPresence,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    failing: &mut bool,
) {
    // The mailbox is subscribed at serve time. If that failed, keep trying
    // here so the pod becomes reachable once the bus recovers. With the
    // mailbox in place this is one uncontended lock.
    presence.ensure_mailbox(bus_interest).await;

    let session_ids: Vec<SessionId> = sessions
        .iter()
        .filter(|entry| entry.value().is_presence_tracked())
        .map(|entry| entry.key().clone())
        .collect();
    if session_ids.is_empty() {
        return;
    }

    let lost = match presence.heartbeat(&session_ids).await {
        Ok(lost) => {
            if *failing {
                info!("Presence heartbeat recovered");
                *failing = false;
            }
            lost
        }
        Err(e) => {
            if *failing {
                debug!("Presence heartbeat still failing: {}", e);
            } else {
                warn!(
                    "Presence heartbeat for {} sessions failed, retrying every tick: {}",
                    session_ids.len(),
                    e
                );
                *failing = true;
            }
            // No ownership answer, so evict nothing. The store may still have
            // applied part or all of the call (a reply that missed its
            // deadline, or a later chunk that failed), so the cleanup below
            // runs anyway.
            Vec::new()
        }
    };

    for session_id in &lost {
        evict_lost_session(
            session_id,
            sessions,
            subscriptions,
            bus_interest,
            p2p_capabilities,
            presence,
        )
        .await;
    }

    // A session that ended after the snapshot was taken unregistered itself,
    // and then this heartbeat put its entry back (an absent entry is
    // re-created). Left alone that entry would point senders at this pod
    // until the TTL ran out. The teardown removes the session from the map
    // before it unregisters, so any snapshot id no longer in the map is such
    // a candidate. The removal is fenced, so it cannot hurt another owner.
    for session_id in &session_ids {
        if !sessions.contains_key(session_id) && !lost.contains(session_id) {
            presence.unregister(session_id).await;
        }
    }
}

/// Evict a session the presence store says another pod now owns. Returns
/// whether a local session was evicted.
///
/// The teardown is the one the idle sweep uses. The presence entry belongs to
/// the other pod now, so it is not unregistered.
pub(super) async fn evict_lost_session(
    session_id: &SessionId,
    sessions: &DashMap<SessionId, Arc<Session>>,
    subscriptions: &SubscriptionManager,
    bus_interest: &crate::bus_interest::BusInterest,
    p2p_capabilities: &P2PCapabilities,
    presence: &SessionPresence,
) -> bool {
    let Some((_, session)) = sessions.remove(session_id) else {
        // Already gone: it disconnected while the heartbeat was in flight.
        return false;
    };
    warn!(
        "Session {} is registered to another pod; evicting it from pod {}",
        session_id,
        presence.pod_id()
    );
    // Not ours to remove any more.
    session.take_presence_tracked();
    teardown_session(
        session_id,
        sessions,
        subscriptions,
        bus_interest,
        p2p_capabilities,
        presence,
    )
    .await;
    close_evicted(
        &session,
        501,
        "Session is now registered on another node. Reconnect to resume.".to_string(),
    )
    .await;
    true
}
