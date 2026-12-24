//! Resident memory of a local router process, sampled each second.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

/// Samples `ps -o rss= -p PID` (kilobytes on Linux and macOS).
pub struct RelaySampler {
    pid: u32,
    peak_kb: Arc<AtomicU64>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelayMemory {
    pub pid: u32,
    pub before_kb: u64,
    pub connected_kb: u64,
    pub peak_kb: u64,
    pub end_kb: u64,
    /// (connected - before) / open connections: the router's memory per
    /// connection, kernel socket buffers not included.
    pub per_connection_kb: f64,
}

pub async fn rss_kb(pid: u32) -> Option<u64> {
    let out = tokio::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .await
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

impl RelaySampler {
    pub fn start(pid: u32) -> Self {
        let peak_kb = Arc::new(AtomicU64::new(0));
        let peak = Arc::clone(&peak_kb);
        let task = tokio::spawn(async move {
            loop {
                if let Some(kb) = rss_kb(pid).await {
                    peak.fetch_max(kb, Ordering::Relaxed);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        Self { pid, peak_kb, task }
    }

    pub fn finish(self, before_kb: u64, connected_kb: u64, end_kb: u64, open: u64) -> RelayMemory {
        self.task.abort();
        let peak_kb = self.peak_kb.load(Ordering::Relaxed).max(end_kb);
        RelayMemory {
            pid: self.pid,
            before_kb,
            connected_kb,
            peak_kb,
            end_kb,
            per_connection_kb: if open > 0 {
                connected_kb.saturating_sub(before_kb) as f64 / open as f64
            } else {
                0.0
            },
        }
    }
}

impl Drop for RelaySampler {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    // `rss_kb` asks `ps`, which Windows does not have.
    #[cfg(unix)]
    #[tokio::test]
    async fn this_process_has_a_resident_size() {
        let kb = super::rss_kb(std::process::id()).await;
        assert!(kb.is_some_and(|kb| kb > 0));
    }
}
