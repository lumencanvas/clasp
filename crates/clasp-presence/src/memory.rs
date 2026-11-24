//! An in-process [`PresenceStore`].

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use crate::store::{PresenceResult, PresenceStore};

/// A presence store held in process memory.
///
/// Meant to be shared through an `Arc` by several routers in one process:
/// tests that stand up more than one pod, and single-process embedding. It is
/// not a cluster store, since nothing outside the process can see it.
///
/// Expiry is lazy. An entry past its deadline is treated as absent by every
/// operation and is dropped when an operation next touches it, so there is no
/// background task and no runtime dependency.
#[derive(Debug)]
pub struct InMemoryPresence {
    ttl: Duration,
    /// session id -> (owning pod id, expiry deadline).
    entries: Mutex<HashMap<String, (String, Instant)>>,
}

impl InMemoryPresence {
    /// Create an empty store whose entries live for `ttl` after their last
    /// registration or heartbeat.
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// The TTL this store was created with.
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// Number of live (unexpired) entries.
    pub fn len(&self) -> usize {
        let now = Instant::now();
        self.lock().values().filter(|(_, at)| *at > now).count()
    }

    /// True when there is no live entry.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Expire an entry immediately, as if its TTL had run out. A test hook
    /// for exercising the expiry paths without sleeping. Returns whether a
    /// live entry was expired.
    pub fn expire_now(&self, session_id: &str) -> bool {
        let now = Instant::now();
        match self.lock().remove(session_id) {
            Some((_, at)) => at > now,
            None => false,
        }
    }

    /// The map never holds a broken invariant across a panic (every update is
    /// a single insert or remove), so a poisoned lock is safe to keep using.
    fn lock(&self) -> MutexGuard<'_, HashMap<String, (String, Instant)>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for InMemoryPresence {
    fn default() -> Self {
        Self::new(crate::DEFAULT_PRESENCE_TTL)
    }
}

#[async_trait]
impl PresenceStore for InMemoryPresence {
    async fn register(&self, session_id: &str, pod_id: &str) -> PresenceResult<Option<String>> {
        let now = Instant::now();
        let previous = self
            .lock()
            .insert(session_id.to_string(), (pod_id.to_string(), now + self.ttl));
        Ok(previous.and_then(|(owner, at)| (at > now && owner != pod_id).then_some(owner)))
    }

    async fn heartbeat(&self, session_ids: &[String], pod_id: &str) -> PresenceResult<Vec<String>> {
        let now = Instant::now();
        let deadline = now + self.ttl;
        let mut lost = Vec::new();
        let mut entries = self.lock();
        for session_id in session_ids {
            match entries.get_mut(session_id) {
                Some((owner, at)) if *at > now && owner != pod_id => lost.push(session_id.clone()),
                Some((owner, at)) => {
                    // Ours, or expired and so free to take back.
                    if owner != pod_id {
                        *owner = pod_id.to_string();
                    }
                    *at = deadline;
                }
                None => {
                    entries.insert(session_id.clone(), (pod_id.to_string(), deadline));
                }
            }
        }
        Ok(lost)
    }

    async fn unregister(&self, session_id: &str, pod_id: &str) -> PresenceResult<bool> {
        let now = Instant::now();
        let mut entries = self.lock();
        match entries.get(session_id) {
            Some((owner, at)) if *at > now => {
                if owner == pod_id {
                    entries.remove(session_id);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            Some(_) => {
                // Expired: already gone as far as any caller can tell.
                entries.remove(session_id);
                Ok(false)
            }
            None => Ok(false),
        }
    }

    async fn find_pod(&self, session_id: &str) -> PresenceResult<Option<String>> {
        let now = Instant::now();
        let mut entries = self.lock();
        match entries.get(session_id) {
            Some((owner, at)) if *at > now => Ok(Some(owner.clone())),
            Some(_) => {
                entries.remove(session_id);
                Ok(None)
            }
            None => Ok(None),
        }
    }
}
