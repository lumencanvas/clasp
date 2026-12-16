//! The router's background tasks: bus inbound, event log consumer, gesture
//! flush, session and state cleanup, started once per serve run.

use super::*;

/// Bookkeeping for the router's background maintenance tasks (session
/// cleanup, gesture flush, state cleanup).
///
/// One instance is shared by a router and every internal clone of it, so the
/// tasks are started once per logical router no matter how many transports
/// serve it.
#[derive(Default)]
pub(super) struct BackgroundTasks {
    /// Set while the current run's tasks have been started. Cleared by
    /// `stop()` so a later serve starts a fresh set.
    pub(super) started: std::sync::atomic::AtomicBool,
    /// Number of background tasks currently running.
    pub(super) alive: std::sync::atomic::AtomicUsize,
}

/// Held by a background task for its whole life so `BackgroundTasks::alive`
/// tracks it however the task ends.
pub(super) struct BackgroundTaskGuard(Arc<BackgroundTasks>);

impl BackgroundTaskGuard {
    pub(super) fn new(tasks: &Arc<BackgroundTasks>) -> Self {
        tasks
            .alive
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(Arc::clone(tasks))
    }
}

impl Drop for BackgroundTaskGuard {
    fn drop(&mut self) {
        self.0
            .alive
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The inbound half of a cross-pod signal bus, shared by a router and its
/// internal clones.
pub(super) type BusInbound =
    Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<clasp_bus::InboundSignal>>>;

/// Reports how the bus inbound task ended.
///
/// The task marks a clean end itself (the router stopped or was dropped). Any
/// other end leaves the pod deaf to the bus, so it is logged as an error: a
/// panic that escaped the per-signal guard, or the bus closing the channel.
/// A task dropped unfinished without a panic was cancelled by its runtime
/// shutting down, which is not a fault.
pub(super) struct InboundExitGuard {
    clean: bool,
}

impl Drop for InboundExitGuard {
    fn drop(&mut self) {
        if self.clean {
            debug!("Signal bus inbound task stopped");
        } else if std::thread::panicking() {
            error!(
                "Signal bus inbound task panicked outside signal delivery; this pod no longer \
                 receives cross-pod signals until it is served again"
            );
        } else {
            debug!("Signal bus inbound task cancelled");
        }
    }
}

impl Router {
    /// Start the background maintenance tasks for this router, unless they
    /// are already running.
    ///
    /// Every serve entry point calls this after setting `running`. The guard
    /// is shared with every internal clone, so however many transports serve
    /// one logical router (`serve_all`, `serve_multi`, or several direct serve
    /// calls) exactly one of each task runs. `stop()` ends the tasks and
    /// clears the guard, so serving again starts a fresh set.
    pub(super) fn ensure_background_tasks(&self) {
        if self
            .background
            .started
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }

        // Cluster revisions, if a cross-pod signal bus is configured: local
        // Param writes then mint wall-clock revisions stamped with this pod's
        // id, so pods can order each other's writes. Resolved here, at serve
        // time, so it reaches the state and the pod id the router ends up
        // with, whatever order the builders ran in. A mode already set for
        // this pod id is kept.
        if self.bus_interest.is_active()
            && self.state.cluster_origin().as_deref() != Some(self.pod_id.as_str())
        {
            self.state.enable_cluster_revisions(&self.pod_id);
        }

        // Session cleanup, if a timeout is configured.
        if self.config.session_timeout > 0 {
            self.start_session_cleanup_task();
        }

        // Queue depth and bus health gauges.
        #[cfg(feature = "metrics")]
        crate::telemetry::watch(
            &self.sessions,
            &self.bus_interest,
            self.shutdown.subscribe(),
        );

        // Gesture flush, if coalescing is enabled.
        if let Some(ref registry) = self.gesture_registry {
            self.start_gesture_flush_task(Arc::clone(registry));
        }

        // State cleanup (removes stale params and signals).
        self.start_state_cleanup_task();

        // The param buckets, before any subject is subscribed.
        #[cfg(feature = "nats")]
        self.start_param_store();

        // Cross-pod inbound fan-out, if a signal bus is configured.
        if let Some(ref inbound) = self.bus_inbound {
            self.start_bus_inbound_task(Arc::clone(inbound));
            crate::bus_interest::spawn_resync(
                Arc::clone(&self.bus_interest),
                self.shutdown.subscribe(),
                BackgroundTaskGuard::new(&self.background),
            );
        }

        // Delivery from a shared event log.
        #[cfg(feature = "nats")]
        if self.event_log.as_ref().is_some_and(|log| log.is_shared()) {
            self.start_event_log_task();
        }

        // Presence heartbeat, if a presence store is configured.
        if self.presence.is_enabled() {
            self.start_presence_heartbeat_task();
        }

        // Token recheck, if sessions are authenticated.
        if self.config.security_mode == SecurityMode::Authenticated && !self.token_recheck.is_zero()
        {
            if let Some(ref validator) = self.token_validator {
                self.start_token_recheck_task(Arc::clone(validator));
            }
        }
    }

    /// Start the background task that fans signals received from the
    /// cross-pod bus out to local subscribers.
    ///
    /// Started here, at serve time, and not by `with_signal_bus`, so it holds
    /// the state the router actually serves: a builder that replaces
    /// `self.state` after the bus was configured cannot leave this task
    /// applying remote SETs to an orphaned state.
    pub(super) fn start_bus_inbound_task(&self, inbound: BusInbound) {
        let state = Arc::clone(&self.state);
        let deliverer = self.deliverer();
        let presence = Arc::clone(&self.presence);
        let bus_interest = Arc::clone(&self.bus_interest);
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let mut exit = InboundExitGuard { clean: false };

            // The task of a previous run (ended by `stop()`) may still be
            // letting go of the receiver; wait for it rather than give up.
            let mut inbound = tokio::select! {
                biased;
                _ = shutdown_rx.changed() => {
                    exit.clean = true;
                    return;
                }
                guard = inbound.lock() => guard,
            };

            loop {
                let signal = tokio::select! {
                    biased;
                    // Router stopped (signalled) or dropped (sender gone and
                    // `changed` errors): end and release the receiver.
                    _ = shutdown_rx.changed() => {
                        exit.clean = true;
                        break;
                    }
                    signal = inbound.recv() => signal,
                };
                let Some(signal) = signal else {
                    // Every sender is gone, so the bus dropped its side while
                    // the router is still serving. Nothing more can arrive.
                    error!(
                        "Signal bus inbound channel closed while the router is serving; this \
                         pod no longer receives cross-pod signals"
                    );
                    exit.clean = true;
                    break;
                };

                // A panic while delivering one signal must cost that signal
                // only. Left to unwind it would end this task and leave the
                // pod deaf to the bus until restart. Delivery is synchronous
                // and the state it touches (DashMap, parking_lot locks) does
                // not poison, so carrying on after a caught panic is sound.
                // This needs an unwinding build: with `panic = "abort"` the
                // process ends at the panic instead.
                //
                // A mailbox subject carries a frame for one session and goes
                // to that session only. It never reaches the address fan-out.
                // State requests, replies and pod beats are pod-to-pod
                // traffic for late-joiner state (see `state_sync`).
                let delivered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if clasp_bus::is_delivery_subject(&signal.subject) {
                        deliverer.deliver_direct(&signal, &presence)
                    } else if clasp_bus::is_state_sync_subject(&signal.subject) {
                        crate::state_sync::inbound(&signal, &state, &bus_interest, &deliverer)
                    } else {
                        deliverer.deliver_inbound(&signal)
                    }
                }));
                if let Err(panic) = delivered {
                    let reason = panic
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| panic.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "non-string panic payload".to_string());
                    error!(
                        subject = %signal.subject,
                        origin = %signal.origin,
                        "Panic while delivering a cross-pod signal; the signal is dropped and \
                         the inbound task continues: {}",
                        reason
                    );
                }
            }
        });
    }

    /// Start the task that delivers what this pod's consumer reads from the
    /// shared event log to the pod's subscribers. If the consumer fails it is
    /// opened again after the last event delivered, so none is skipped.
    #[cfg(feature = "nats")]
    pub(super) fn start_event_log_task(&self) {
        use futures::StreamExt;

        let Some(log) = self.event_log.clone() else {
            return;
        };
        let deliverer = self.deliverer();
        let alive = BackgroundTaskGuard::new(&self.background);
        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let Some(shared) = log.as_shared() else {
                return;
            };
            loop {
                // Where the stream was when the router was first served, if
                // no serve path noted it yet, so the consumer starts there
                // and not at the first event. Does nothing once noted.
                let opened = tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => return,
                    opened = async {
                        shared.open().await?;
                        shared.live().await
                    } => opened,
                };
                match opened {
                    Ok(stream) => {
                        let mut stream = std::pin::pin!(stream);
                        loop {
                            let entry = tokio::select! {
                                biased;
                                _ = shutdown_rx.changed() => return,
                                entry = stream.next() => entry,
                            };
                            match entry {
                                Some(Ok(entry)) => deliverer.deliver_shared(shared, &entry),
                                Some(Err(e)) => {
                                    warn!("Event log consumer error: {}", e);
                                    break;
                                }
                                None => break,
                            }
                        }
                    }
                    Err(e) => error!("Could not open the event log consumer: {}", e),
                }
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => return,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
        });
    }

    /// Start background task to flush stale gesture moves
    pub(super) fn start_gesture_flush_task(&self, registry: Arc<GestureRegistry>) {
        // Skip gesture flush task if coalescing is disabled (interval is 0)
        if self.config.gesture_coalesce_interval_ms == 0 {
            return;
        }

        let deliverer = self.deliverer();
        let bus_interest = Arc::clone(&self.bus_interest);
        let running = Arc::clone(&self.running);
        let sessions = Arc::clone(&self.sessions);
        let flush_interval = Duration::from_millis(self.config.gesture_coalesce_interval_ms);
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let mut ticker = tokio::time::interval(flush_interval);

            loop {
                // Exit as soon as the router stops or is dropped (the sender
                // is gone and `changed` errors), not at the next tick.
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = ticker.tick() => {}
                }

                if !*running.read() {
                    break;
                }

                // Flush any stale buffered moves
                let to_flush = registry.flush_stale();
                for (sender, pub_msg) in to_flush {
                    let msg = Message::Publish(pub_msg.clone());
                    let subscribers = deliverer
                        .subscriptions
                        .find_subscribers(&pub_msg.address, Some(SignalType::Gesture));

                    if let Ok(bytes) = codec::encode(&msg) {
                        deliverer.fanout(&msg, &bytes, &subscribers, Some(&sender));

                        // Cross-pod: forward the coalesced move to interested
                        // pods, matching the inline Forward path in publish.rs.
                        // Skipped on the default in-process bus.
                        if bus_interest.is_active() {
                            bus_interest.publish(&pub_msg.address, bytes).await;
                        }
                    }
                }

                // Drop very old gestures (> 5 minutes with no end) and
                // those of closed sessions
                registry.retain(Duration::from_secs(300), |session| {
                    sessions.contains_key(session)
                });
            }

            debug!("Gesture flush task stopped");
        });
    }

    /// Start background task to clean up timed-out sessions
    pub(super) fn start_session_cleanup_task(&self) {
        let sessions = Arc::clone(&self.sessions);
        let subscriptions = Arc::clone(&self.subscriptions);
        let bus_interest = Arc::clone(&self.bus_interest);
        let p2p_capabilities = Arc::clone(&self.p2p_capabilities);
        let presence = Arc::clone(&self.presence);
        let running = Arc::clone(&self.running);
        let timeout_secs = self.config.session_timeout;
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            let check_interval = std::time::Duration::from_secs(timeout_secs / 4)
                .max(std::time::Duration::from_secs(10));
            let timeout = std::time::Duration::from_secs(timeout_secs);

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = tokio::time::sleep(check_interval) => {}
                }

                if !*running.read() {
                    break;
                }

                evict_idle_sessions(
                    timeout,
                    &sessions,
                    &subscriptions,
                    &bus_interest,
                    &p2p_capabilities,
                    &presence,
                )
                .await;
            }

            debug!("Session cleanup task stopped");
        });
    }

    /// Start background task to clean up stale state entries
    pub(super) fn start_state_cleanup_task(&self) {
        let state = Arc::clone(&self.state);
        let running = Arc::clone(&self.running);
        #[cfg(feature = "metrics")]
        let sessions = Arc::clone(&self.sessions);
        #[cfg(feature = "metrics")]
        let subscriptions = Arc::clone(&self.subscriptions);
        let alive = BackgroundTaskGuard::new(&self.background);

        let mut shutdown_rx = self.shutdown.subscribe();

        tokio::spawn(async move {
            let _alive = alive;
            // Clean up every 60 seconds
            let cleanup_interval = std::time::Duration::from_secs(60);

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => break,
                    _ = tokio::time::sleep(cleanup_interval) => {}
                }

                if !*running.read() {
                    break;
                }

                // Run cleanup on state store
                let (params_removed, signals_removed) = state.cleanup_stale();

                if params_removed > 0 || signals_removed > 0 {
                    debug!(
                        "State cleanup: removed {} stale params, {} stale signals",
                        params_removed, signals_removed
                    );
                }

                // Update absolute gauge values periodically
                #[cfg(feature = "metrics")]
                {
                    metrics::gauge!("clasp_state_params_active").set(state.len() as f64);
                    metrics::gauge!("clasp_sessions_active").set(sessions.len() as f64);
                    metrics::gauge!("clasp_subscriptions_active").set(subscriptions.len() as f64);
                }
            }

            debug!("State cleanup task stopped");
        });
    }
}
