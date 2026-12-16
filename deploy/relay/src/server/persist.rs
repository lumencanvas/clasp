//! `--persist`: the param snapshot file, read at startup and written on an
//! interval and at shutdown.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use clasp_core::types::SnapshotMessage;
use clasp_router::{Router, RouterState};

use crate::config::RelayConfig;

/// Restore the params in the snapshot file, if `--persist` names one that
/// exists. A file that cannot be read or parsed is logged and skipped.
pub(super) fn restore(router: &Router, config: &RelayConfig) {
    let Some(ref persist_path) = config.persist else {
        return;
    };
    if !persist_path.exists() {
        tracing::info!(
            "No existing snapshot at {}, starting fresh",
            persist_path.display()
        );
        return;
    }
    match std::fs::read_to_string(persist_path) {
        Ok(json) => match serde_json::from_str::<SnapshotMessage>(&json) {
            Ok(snapshot) => {
                let count = snapshot.params.len();
                let writer = "restore".to_string();
                for pv in snapshot.params {
                    let _ = router.state().set(
                        &pv.address,
                        pv.value,
                        &writer,
                        Some(pv.revision),
                        false,
                        false,
                        None,
                    );
                }
                tracing::info!("Restored {} params from {}", count, persist_path.display());
            }
            Err(e) => {
                tracing::warn!("Failed to parse snapshot {}: {}", persist_path.display(), e);
            }
        },
        Err(e) => {
            tracing::warn!("Failed to read snapshot {}: {}", persist_path.display(), e);
        }
    }
}

/// Log where the snapshot goes, if anywhere.
pub(super) fn log_config(config: &RelayConfig) {
    if let Some(ref persist_path) = config.persist {
        tracing::info!(
            "Persistence: {} (interval: {}s)",
            persist_path.display(),
            config.persist_interval
        );
    } else {
        tracing::info!("Persistence: disabled (use --persist <path> to enable)");
    }
}

/// Write the snapshot every `--persist-interval` seconds, if `--persist`
/// is set.
pub(super) fn spawn_interval_writes(state: &Arc<RouterState>, config: &RelayConfig) {
    let Some(ref path) = config.persist else {
        return;
    };
    let state = Arc::clone(state);
    let path = path.clone();
    let period = config.persist_interval;
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(period));
        interval.tick().await; // skip first immediate tick
        loop {
            interval.tick().await;
            write_snapshot(&state, &path);
        }
    });
}

/// Write a state snapshot atomically (write to .tmp then rename).
pub(super) fn write_snapshot(state: &RouterState, path: &Path) {
    let snapshot = state.full_snapshot();
    let count = snapshot.params.len();
    match serde_json::to_string(&snapshot) {
        Ok(json) => {
            let tmp_path = path.with_extension("json.tmp");
            if let Err(e) = std::fs::write(&tmp_path, &json) {
                tracing::error!("Failed to write snapshot tmp: {}", e);
                return;
            }
            if let Err(e) = std::fs::rename(&tmp_path, path) {
                tracing::error!("Failed to rename snapshot: {}", e);
                return;
            }
            tracing::debug!("Snapshot: {} params, {} bytes", count, json.len());
        }
        Err(e) => {
            tracing::error!("Failed to serialize snapshot: {}", e);
        }
    }
}
