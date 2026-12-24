//! The strict locks this pod's sessions hold in the param buckets (see
//! [`super::strict`]). A lock there lapses a lease after it was last
//! renewed. The pod renews its sessions' locks every third of a lease, and
//! releases a session's locks when the session ends, so a lock lasts as
//! long as its holder's session, or one lease longer when the pod dies or
//! loses NATS.

use std::collections::HashMap;
use std::sync::Arc;

use clasp_bus::{BusError, BusResult, KvLock};
use clasp_core::{codec, Message};
use futures::StreamExt;
use tracing::debug;

use super::strict::{now_ms, ATTEMPTS, STRICT_TIMEOUT};
use super::{ParamStore, MAX_CONCURRENT_WRITES};
use crate::session::SessionId;

/// Which session holds the lock on each address, for the locks a strict
/// write on this pod took.
#[derive(Default)]
pub(super) struct Leases {
    held: parking_lot::Mutex<HashMap<String, SessionId>>,
}

impl Leases {
    /// After a strict write to `address`: the lock it stored, if any.
    pub(super) fn track(&self, address: &str, lock: Option<&KvLock>) {
        let mut held = self.held.lock();
        match lock {
            Some(lock) => {
                held.insert(address.to_string(), lock.holder.clone());
            }
            None => {
                held.remove(address);
            }
        }
    }

    /// Stop renewing `holder`'s lock on `address`; whether it was held.
    fn forget(&self, address: &str, holder: &str) -> bool {
        let mut held = self.held.lock();
        if held.get(address).is_some_and(|h| h == holder) {
            held.remove(address);
            true
        } else {
            false
        }
    }

    fn snapshot(&self) -> Vec<(String, SessionId)> {
        self.held
            .lock()
            .iter()
            .map(|(address, holder)| (address.clone(), holder.clone()))
            .collect()
    }
}

impl ParamStore {
    /// Renew every lock this pod's sessions hold; forget those the buckets
    /// no longer show as theirs.
    pub(crate) async fn renew_leases(&self) {
        let until_ms = now_ms().saturating_add(self.lease.as_millis() as u64);
        futures::stream::iter(self.leases.snapshot())
            .for_each_concurrent(MAX_CONCURRENT_WRITES, |(address, holder)| async move {
                match self.relock(&address, &holder, Some(until_ms)).await {
                    Ok(true) => crate::telemetry::param_kv("lease", "renewed"),
                    Ok(false) => {
                        crate::telemetry::param_kv("lease", "lost");
                        self.leases.forget(&address, &holder);
                    }
                    Err(e) => {
                        crate::telemetry::param_kv("lease", "error");
                        debug!("Lock lease renewal for {} failed: {}", address, e);
                    }
                }
            })
            .await;
    }

    /// Release the strict locks `holder`, a session that ended, held on
    /// `addresses`, in the background. A lock whose release fails lapses
    /// with its lease.
    pub(crate) fn release_leases(self: &Arc<Self>, holder: &SessionId, addresses: Vec<String>) {
        let held: Vec<String> = addresses
            .into_iter()
            .filter(|address| self.leases.forget(address, holder))
            .collect();
        if held.is_empty() {
            return;
        }
        let store = Arc::clone(self);
        let holder = holder.clone();
        tokio::spawn(async move {
            for address in held {
                let released =
                    tokio::time::timeout(STRICT_TIMEOUT, store.relock(&address, &holder, None))
                        .await;
                let result = match released {
                    Ok(Ok(_)) => "released",
                    Ok(Err(_)) | Err(_) => "error",
                };
                crate::telemetry::param_kv("lease", result);
            }
        });
    }

    /// Set `holder`'s lock on `address` to lapse at `until_ms`, or remove
    /// it (`None`), and leave the value as it is. False if the buckets do
    /// not show `holder`'s lock there.
    async fn relock(&self, address: &str, holder: &str, until_ms: Option<u64>) -> BusResult<bool> {
        for _ in 0..ATTEMPTS {
            let entry = self.kv.entry(address).await?;
            let Some(mut value) = entry.value else {
                return Ok(false);
            };
            if value.lock.as_ref().is_none_or(|lock| lock.holder != holder) {
                return Ok(false);
            }
            value.lock = until_ms.map(|until_ms| KvLock {
                holder: holder.to_string(),
                until_ms,
            });
            let ttl = match codec::decode(&value.frame) {
                Ok((Message::Set(set), _)) => self.ttl_for(&set),
                _ => self.default_ttl,
            };
            if self.kv.put_at(address, &value, entry.sequence, ttl).await? {
                return Ok(true);
            }
        }
        Err(BusError::Publish(format!(
            "lock on {address} lost {ATTEMPTS} races in a row"
        )))
    }

    /// Renew the leases every third of a lease until `shutdown` changes.
    pub(crate) fn spawn_lease_renewal<G: Send + 'static>(
        self: Arc<Self>,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
        alive: G,
    ) {
        tokio::spawn(async move {
            let _alive = alive;
            let period = self.lease / 3;
            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.changed() => break,
                    _ = tick.tick() => {
                        // A pass that outlasts its period is cut off; the
                        // next one starts over.
                        let _ = tokio::time::timeout(period, self.renew_leases()).await;
                    }
                }
            }
        });
    }
}
