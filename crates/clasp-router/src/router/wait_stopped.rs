//! Waiting for a stopped router's background tasks to finish.

use std::sync::atomic::Ordering;
use std::time::Duration;

use super::Router;

/// How often [`Router::wait_stopped`] looks at the running tasks.
const POLL: Duration = Duration::from_millis(10);

impl Router {
    /// After [`stop`](Self::stop), wait until the background tasks have
    /// finished, at most `timeout`. True if they all did.
    ///
    /// Some do work on their way out: the param buckets' write-back flushes
    /// what is still queued, and a pod on a cluster bus tells the others it
    /// is leaving. A process that exits as soon as its sessions are gone
    /// cuts that short; one that waits here does not.
    pub async fn wait_stopped(&self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if self.background.alive.load(Ordering::SeqCst) == 0 {
                return true;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return false;
            }
            tokio::time::sleep(POLL.min(deadline - now)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::BackgroundTaskGuard;
    use super::*;

    #[tokio::test]
    async fn waits_for_every_background_task_to_end() {
        let router = Router::default();
        assert!(router.wait_stopped(Duration::ZERO).await, "none running");

        let task = BackgroundTaskGuard::new(&router.background);
        assert!(
            !router.wait_stopped(Duration::from_millis(30)).await,
            "a task still running holds it to the timeout"
        );
        let finishing = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(task);
        });
        assert!(router.wait_stopped(Duration::from_secs(5)).await);
        finishing.await.unwrap();
    }
}
