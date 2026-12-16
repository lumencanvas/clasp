//! The task that runs a pod's consumer of the shared event log: it reads
//! the namespaces this pod's subscriptions can match, restarts on more when
//! a subscription needs one it does not read, and on fewer when it reads
//! some no subscription has needed for a while.

use futures::StreamExt;
use std::time::Duration;
use tokio::sync::watch;
use tracing::{error, warn};

use super::shared::{LiveEntries, SharedLog};
use crate::delivery::Deliverer;
use crate::subscription::{NamespaceSet, SubscriptionManager};

/// How often the consumer checks for namespaces it reads that no
/// subscription needs any more.
const NARROW_EVERY: Duration = Duration::from_secs(30);

/// Pause after a failure before the consumer is started again.
const RETRY_AFTER: Duration = Duration::from_secs(1);

/// Deliver what the shared log holds for this pod's subscriptions until
/// `shutdown` changes or its sender goes away.
pub(crate) async fn consume(
    shared: &SharedLog,
    subscriptions: &SubscriptionManager,
    deliverer: &Deliverer,
    shutdown: &mut watch::Receiver<bool>,
) {
    let mut reading = NamespaceSet::none();
    loop {
        let restarted = tokio::select! {
            biased;
            _ = shutdown.changed() => return,
            restarted = shared.restart(
                &reading,
                || subscriptions.namespaces(),
                |entry| deliverer.deliver_shared(shared, entry),
            ) => restarted,
        };
        let mut entries = match restarted {
            Ok((now, entries)) => {
                reading = now;
                entries
            }
            Err(e) => {
                error!("Could not start the event log consumer: {}", e);
                if paused(shutdown).await {
                    return;
                }
                continue;
            }
        };
        let start = tokio::time::Instant::now() + NARROW_EVERY;
        let mut narrow = tokio::time::interval_at(start, NARROW_EVERY);
        loop {
            tokio::select! {
                biased;
                _ = shutdown.changed() => return,
                _ = subscriptions.namespace_taken().notified() => {
                    let wanted = shared.wanted(&subscriptions.namespaces());
                    if !reading.covers(&wanted) {
                        break;
                    }
                }
                _ = narrow.tick() => {
                    if shared.wanted(&subscriptions.namespaces()) != reading {
                        break;
                    }
                }
                entry = next(&mut entries) => match entry {
                    Some(Ok(entry)) => deliverer.deliver_shared(shared, &entry),
                    Some(Err(e)) => {
                        warn!("Event log consumer error: {}", e);
                        if paused(shutdown).await {
                            return;
                        }
                        break;
                    }
                    None => {
                        warn!("Event log consumer ended");
                        if paused(shutdown).await {
                            return;
                        }
                        break;
                    }
                },
            }
        }
    }
}

/// The next entry, or never when no consumer runs.
async fn next(
    entries: &mut Option<LiveEntries>,
) -> Option<clasp_bus::BusResult<clasp_bus::LogEntry>> {
    match entries {
        Some(entries) => entries.next().await,
        None => std::future::pending().await,
    }
}

/// Wait out [`RETRY_AFTER`]. True if the router shut down meanwhile.
async fn paused(shutdown: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        biased;
        _ = shutdown.changed() => true,
        _ = tokio::time::sleep(RETRY_AFTER) => false,
    }
}
