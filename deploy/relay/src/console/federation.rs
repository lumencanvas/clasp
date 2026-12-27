//! The Federation page's view of this relay's link to its hub.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use clasp_console::{HostFederation, LeafLink};

use crate::federation_status::{LinkStatus, Phase};

pub(crate) struct Link(pub(crate) Arc<LinkStatus>);

fn ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

impl HostFederation for Link {
    fn leaf(&self) -> LeafLink {
        let s = self.0.snapshot();
        LeafLink {
            hub: s.hub,
            site_id: s.site_id,
            namespaces: s.namespaces,
            token: s.token,
            state: match s.phase {
                Phase::Connecting => "connecting",
                Phase::Connected => "connected",
                Phase::Waiting => "waiting",
                Phase::Stopped => "stopped",
            }
            .to_string(),
            since: ms(s.since),
            attempts: s.attempts,
            problem: s.problem,
            retry_at: s.retry_at.map(ms),
            hub_id: s.hub_id,
            hub_namespaces: s.hub_namespaces,
            synced: s.synced,
            received: s.received,
            last_received: s.last_received.map(ms),
        }
    }
}
