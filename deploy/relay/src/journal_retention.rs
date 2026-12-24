//! Keeps the journal within --journal-max-entries.

use clasp_router::RouterState;
use std::sync::Arc;
use std::time::Duration;

/// How often the journal's length is checked.
const INTERVAL: Duration = Duration::from_secs(5);

/// Compact `state`'s journal to `keep` entries every [`INTERVAL`].
pub fn spawn(state: Arc<RouterState>, keep: u64) {
    tracing::info!("Journal: keeping the newest {} entries", keep);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            match state.compact_journal(keep).await {
                Ok(0) => {}
                Ok(removed) => tracing::debug!("Journal: removed {} old entries", removed),
                Err(e) => tracing::warn!("Journal compaction failed: {}", e),
            }
        }
    });
}
