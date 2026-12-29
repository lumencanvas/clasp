//! How a hosted bridge is doing, as a host reports it.

use crate::activity::{Counts, Link, Noted};
use crate::hosted::Reach;
use serde::Serialize;

/// Where a bridge is in its life. Times are Unix milliseconds.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Phase {
    /// Kept, but switched off.
    Off,
    /// Starting: opening its port or device, connecting to the router.
    Starting { since: u64 },
    /// Forwarding.
    Running { since: u64 },
    /// It failed or stopped, and starts again at `retry_at`.
    Retrying {
        since: u64,
        error: String,
        retry_at: u64,
    },
    /// Its settings are wrong; it waits for them to change.
    Failed { since: u64, error: String },
}

/// One bridge's status.
#[derive(Clone, Debug, Serialize)]
pub struct BridgeStatus {
    pub id: String,
    #[serde(flatten)]
    pub phase: Phase,
    /// Times it has been started again after a failure.
    pub restarts: u32,
    /// The address space it reads and writes, once it has started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// Its own side's connection, for protocols that have one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
    /// The last thing that went wrong while it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<Noted>,
    pub counts: Counts,
    pub reach: Reach,
}
