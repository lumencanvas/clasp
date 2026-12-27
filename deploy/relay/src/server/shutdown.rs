//! Serving until SIGINT or SIGTERM, then a graceful drain.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use clasp_router::{MultiProtocolConfig, Router};
use tokio::signal;

use crate::health::HealthState;

/// How often the drain loop checks whether the sessions are gone.
const DRAIN_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Time given to the transport writers to flush queued frames and the close
/// after the last session left the table.
const CLOSE_FLUSH_GRACE: Duration = Duration::from_millis(100);

/// Longest the relay waits for the router's background tasks to finish
/// after the drain.
const BACKGROUND_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// What the drain needs besides the router.
pub(super) struct Drain {
    pub health: Arc<HealthState>,
    pub drain_timeout: Duration,
    /// Where the final snapshot goes, with `--persist`.
    pub persist: Option<PathBuf>,
    #[cfg(feature = "nats")]
    pub nats_bus: super::cluster::NatsBus,
    /// The relay's bridges, stopped first so they give back their ports
    /// and devices while the router still delivers.
    #[cfg(feature = "bridges")]
    pub bridges: Option<Arc<crate::bridges::Hosting>>,
}

/// Serve `multi_config` until it fails or a shutdown signal arrives. On a
/// signal: report not ready, stop the router, wait for the sessions to
/// close (at most the drain timeout) and for the background tasks, then
/// write the final snapshot.
pub(super) async fn serve_until_shutdown(
    router: &Router,
    multi_config: MultiProtocolConfig,
    drain: Drain,
) -> Result<()> {
    let serve = router.serve_all(multi_config);
    tokio::pin!(serve);

    tokio::select! {
        result = &mut serve => {
            result?;
        }
        _ = shutdown_signal() => {
            tracing::info!("Shutdown signal received, starting graceful drain...");
            graceful_drain(router, drain).await;
        }
    }
    Ok(())
}

async fn graceful_drain(router: &Router, drain: Drain) {
    let drain_timeout = drain.drain_timeout;

    // Mark as not ready so load balancers stop sending traffic
    drain.health.ready.store(false, Ordering::Relaxed);

    #[cfg(feature = "bridges")]
    if let Some(ref bridges) = drain.bridges {
        bridges.shutdown().await;
    }

    // Stop the router: the accept loops stop accepting and every connection
    // task closes its transport and tears its session down (subscriptions,
    // bus interest). Without this the process would exit with sessions
    // still registered.
    let open = router.session_count();
    tracing::info!(
        "Closing {} session(s) (drain timeout: {:?})...",
        open,
        drain_timeout
    );
    let drain_started = tokio::time::Instant::now();
    router.stop();

    // The drain timeout is an upper bound, not a fixed wait: leave as soon
    // as every session is gone.
    let remaining = wait_for_drain(|| router.session_count(), drain_timeout).await;
    if remaining == 0 {
        if open > 0 {
            // A session leaves the table once its close is queued. Give the
            // transport writers a moment to put the queued frames and the
            // close on the wire before the runtime goes away.
            let left = drain_timeout.saturating_sub(drain_started.elapsed());
            tokio::time::sleep(CLOSE_FLUSH_GRACE.min(left)).await;
        }
        tracing::info!(
            "Drained {} session(s) in {:?}",
            open,
            drain_started.elapsed()
        );
    } else {
        tracing::warn!(
            "Drain timeout ({:?}) reached with {} session(s) still open; exiting anyway",
            drain_timeout,
            remaining
        );
    }

    // Some background tasks work on their way out: the param write-back
    // flushes what is still queued, and a cluster pod tells the others it
    // is leaving. Give them a bounded moment.
    if !router.wait_stopped(BACKGROUND_STOP_TIMEOUT).await {
        tracing::warn!(
            "Background tasks still running after {:?}; exiting anyway",
            BACKGROUND_STOP_TIMEOUT
        );
    }

    #[cfg(feature = "nats")]
    if let Some(ref bus) = drain.nats_bus {
        tracing::info!(
            "Signal bus: {} slow-consumer event(s) over this run",
            bus.slow_consumer_events()
        );
    }

    if let Some(ref path) = drain.persist {
        tracing::info!("Writing final snapshot before exit...");
        super::persist::write_snapshot(&router.shared_state(), path);
    }

    tracing::info!("Shutdown complete");
}

/// Wait until `open_sessions` reports zero or `timeout` has passed, whichever
/// comes first. Returns the number of sessions still open.
async fn wait_for_drain(open_sessions: impl Fn() -> usize, timeout: Duration) -> usize {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let open = open_sessions();
        let now = tokio::time::Instant::now();
        if open == 0 || now >= deadline {
            return open;
        }
        tokio::time::sleep(DRAIN_POLL_INTERVAL.min(deadline - now)).await;
    }
}

/// Wait for SIGINT or SIGTERM.
async fn shutdown_signal() {
    let ctrl_c = signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut sigterm = signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("Failed to register SIGTERM handler");
        tokio::select! {
            _ = ctrl_c => {}
            _ = sigterm.recv() => {}
            _ = restart_requested() => {}
        }
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            _ = ctrl_c => {}
            _ = restart_requested() => {}
        }
    }
}

/// A restart asked for from the console drains as a signal does.
async fn restart_requested() {
    #[cfg(feature = "console")]
    crate::managed::restart::wait().await;
    #[cfg(not(feature = "console"))]
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[tokio::test(start_paused = true)]
    async fn drain_returns_at_once_when_idle() {
        let started = tokio::time::Instant::now();
        let remaining = wait_for_drain(|| 0, Duration::from_secs(30)).await;
        assert_eq!(remaining, 0);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn drain_returns_as_soon_as_sessions_are_gone() {
        let open = Arc::new(AtomicUsize::new(3));
        let closer = Arc::clone(&open);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            closer.store(0, Ordering::SeqCst);
        });

        let started = tokio::time::Instant::now();
        let remaining =
            wait_for_drain(|| open.load(Ordering::SeqCst), Duration::from_secs(30)).await;
        assert_eq!(remaining, 0);
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(250), "{waited:?}");
        assert!(waited < Duration::from_secs(1), "{waited:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn drain_gives_up_at_the_timeout() {
        let started = tokio::time::Instant::now();
        let remaining = wait_for_drain(|| 2, Duration::from_secs(5)).await;
        assert_eq!(remaining, 2);
        assert_eq!(started.elapsed(), Duration::from_secs(5));
    }
}
