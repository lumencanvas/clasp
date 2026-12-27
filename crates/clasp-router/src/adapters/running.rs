//! Whether an adapter runs: its own flag, and the router it serves.

use parking_lot::RwLock;
use std::sync::Arc;
use tokio::sync::watch;

/// An adapter's running flag, which can also follow the router's stop
/// signal: when the router stops, the adapter's loops and connections end
/// as the router's own WebSocket and QUIC ones do, so a graceful shutdown
/// is not held up by sessions nothing will close.
#[derive(Clone, Default)]
pub(crate) struct Running {
    flag: Arc<RwLock<bool>>,
    router: Option<watch::Receiver<bool>>,
}

impl Running {
    /// Follow the router's stop signal too. Like the router's accept loop,
    /// this waits for the next stop after now, so a router stopped once and
    /// served again does not stop its new adapters at once.
    pub(crate) fn follow(&mut self, router: watch::Receiver<bool>) {
        self.router = Some(router);
    }

    pub(crate) fn set(&self, running: bool) {
        *self.flag.write() = running;
    }

    pub(crate) fn is_running(&self) -> bool {
        *self.flag.read()
    }

    /// Resolves when the router stops or is gone; never without a router.
    pub(crate) async fn stopped(&mut self) {
        match self.router.as_mut() {
            Some(router) => {
                let _ = router.changed().await;
            }
            None => std::future::pending().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_router_stop_after_following_ends_the_wait_and_one_before_does_not() {
        let (stop, _) = watch::channel(false);
        // Stopped before: a router served again starts its adapters anew.
        stop.send_replace(true);
        let mut running = Running::default();
        running.follow(stop.subscribe());
        let early = tokio::time::timeout(Duration::from_millis(50), running.stopped()).await;
        assert!(early.is_err(), "an old stop must not end a new adapter");

        let mut connection = running.clone();
        stop.send_replace(true);
        tokio::time::timeout(Duration::from_secs(1), connection.stopped())
            .await
            .expect("a stop after following ends the wait");

        let mut alone = Running::default();
        let never = tokio::time::timeout(Duration::from_millis(50), alone.stopped()).await;
        assert!(never.is_err(), "without a router nothing ends the wait");
    }
}
