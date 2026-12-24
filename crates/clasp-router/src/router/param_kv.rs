//! Serving with the cluster's param buckets (feature `nats`).

use std::sync::Arc;
use std::time::Duration;

use tracing::{info, warn};

use super::{BackgroundTaskGuard, Router};
use crate::param_store::{ParamStore, ParamStoreParts};

impl Router {
    /// Keep this cluster's params in NATS JetStream key-value buckets (see
    /// [`clasp_bus::ParamKv`]), so a value outlives every pod and a pod reads
    /// what it does not hold from the buckets instead of the other pods.
    ///
    /// Needs a cross-pod bus ([`with_signal_bus`](Self::with_signal_bus)):
    /// the buckets add durability and reads to it, they do not replace it.
    /// Live writes still reach the other pods over the bus at once; the
    /// buckets get them on a short write-back. Turn the bus state requests
    /// off ([`with_bus_state_sync`](Self::with_bus_state_sync)): with the
    /// buckets this pod no longer sends them. Open the buckets on the bus's
    /// own NATS connection (`NatsSignalBus::client`), as the relay does: the
    /// pod takes the bus's connection state for theirs, and while it is down
    /// reads nothing from them and drops nothing from memory. The cluster
    /// guide (`docs/deployment/cluster.md`, "Parameters in NATS") says what
    /// it guarantees.
    pub fn with_param_kv(mut self, kv: Arc<clasp_bus::ParamKv>) -> Self {
        self.param_kv.kv = Some(kv);
        self
    }

    /// How long a param no subscriber on this pod needs stays in its memory
    /// after it was last set or read in, with the param buckets; `None`
    /// keeps every param. The default is 30 seconds. The cluster guide
    /// (`docs/deployment/cluster.md`, "Parameters in NATS") says what
    /// dropping one changes.
    pub fn with_param_cache_keep(mut self, keep: Option<Duration>) -> Self {
        self.param_kv.keep = keep;
        self
    }

    /// Decide every write to an address under one of `patterns` in the
    /// param buckets, with a compare-and-set on its entry, before it is
    /// applied anywhere: a revision check or a lock then holds across the
    /// cluster, not only on the pod the writer is on. Such a write waits for
    /// NATS and is refused with ERROR 501 when NATS does not answer. Needs
    /// [`with_param_kv`](Self::with_param_kv); every pod must have the same
    /// patterns. The cluster guide (`docs/deployment/cluster.md`, "Strict
    /// params") says what it guarantees.
    pub fn with_strict_params(mut self, patterns: Vec<clasp_core::address::Pattern>) -> Self {
        self.param_kv.strict = patterns;
        self
    }

    /// How long a strict lock outlives a pod that dies or loses NATS while
    /// one of its sessions holds it (see
    /// [`with_strict_params`](Self::with_strict_params)). The holder's pod
    /// renews it every third of this. The default is 30 seconds.
    pub fn with_strict_lock_lease(mut self, lease: Duration) -> Self {
        self.param_kv.lease = lease.max(Duration::from_millis(300));
        self
    }

    /// Hand the buckets to the bus interest and start the write-back.
    pub(super) fn start_param_store(&self) {
        let Some(kv) = self.param_kv.kv.clone() else {
            if !self.param_kv.strict.is_empty() {
                warn!("Strict params configured without param buckets: not strict");
            }
            return;
        };
        if !self.bus_interest.is_active() {
            warn!("Param buckets configured without a cross-pod bus: not used");
            return;
        }
        let store = Arc::new(ParamStore::new(ParamStoreParts {
            kv,
            pod_id: self.pod_id.clone(),
            root: self.bus_interest.root().to_string(),
            deliverer: self.deliverer(),
            state: Arc::clone(&self.state),
            default_ttl: self.config.state_config.param_config.param_ttl,
            interest: Arc::downgrade(&self.bus_interest),
            keep: self.param_kv.keep,
            strict: self.param_kv.strict.clone(),
            lease: self.param_kv.lease,
        }));
        self.bus_interest.set_param_store(Arc::clone(&store));
        if !self.param_kv.strict.is_empty() {
            Arc::clone(&store).spawn_lease_renewal(
                self.shutdown.subscribe(),
                BackgroundTaskGuard::new(&self.background),
            );
        }
        store.spawn_writer(
            self.shutdown.subscribe(),
            BackgroundTaskGuard::new(&self.background),
        );
        info!("Params kept in the cluster's key-value buckets");
    }
}
