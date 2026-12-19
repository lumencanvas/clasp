//! `--persist`: the param snapshot file, read at startup and written on an
//! interval and at shutdown.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clasp_core::types::SnapshotMessage;
use clasp_router::{Router, RouterState};

use crate::config::RelayConfig;

/// Restore the params in the snapshot file, if `--persist` names one that
/// exists. The next snapshot would replace a file that does not parse, so
/// it is renamed aside first; one that cannot be read or renamed stops the
/// relay.
pub(super) fn restore(router: &Router, config: &RelayConfig) -> Result<()> {
    let Some(ref persist_path) = config.persist else {
        return Ok(());
    };
    if !persist_path.exists() {
        tracing::info!(
            "No existing snapshot at {}, starting fresh",
            persist_path.display()
        );
        return Ok(());
    }
    let bytes = std::fs::read(persist_path)
        .with_context(|| format!("Failed to read snapshot {}", persist_path.display()))?;
    match serde_json::from_slice::<SnapshotMessage>(&bytes) {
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
            let aside = set_aside(persist_path)?;
            tracing::error!(
                "Snapshot {} does not parse ({}). Kept it as {} and starting with no params",
                persist_path.display(),
                e,
                aside.display()
            );
        }
    }
    Ok(())
}

/// Rename a damaged snapshot to `<name>.corrupt-<unix seconds>`.
fn set_aside(path: &Path) -> Result<PathBuf> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".corrupt-{now}"));
    let aside = PathBuf::from(name);
    std::fs::rename(path, &aside)
        .with_context(|| format!("Failed to set aside damaged snapshot {}", path.display()))?;
    Ok(aside)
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
