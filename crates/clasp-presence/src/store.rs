//! The [`PresenceStore`] trait and its no-op default.

use async_trait::async_trait;

/// Result alias for presence operations.
pub type PresenceResult<T> = Result<T, PresenceError>;

/// Why a presence operation failed.
///
/// Presence is advisory: a caller that gets an error should log it and carry
/// on serving its local sessions, never drop a connection because of it.
#[derive(thiserror::Error, Debug)]
pub enum PresenceError {
    /// The backing store rejected the operation or could not be reached.
    #[error("presence backend error: {0}")]
    Backend(String),
    /// The backing store did not answer in time.
    #[error("presence operation timed out: {0}")]
    Timeout(String),
}

/// A shared map from session id to the pod that owns the session.
///
/// Every entry carries the TTL the store was configured with. Session ids and
/// pod ids are opaque strings: an implementation must store any UTF-8 value
/// (colons, slashes, spaces, non-ASCII) without changing it.
#[async_trait]
pub trait PresenceStore: Send + Sync {
    /// Claim `session_id` for `pod_id` with the store TTL. Newest registration
    /// wins. Returns the previous owner if there was one and it was a
    /// different pod.
    async fn register(&self, session_id: &str, pod_id: &str) -> PresenceResult<Option<String>>;

    /// Refresh every listed session owned by `pod_id`. An entry that is ABSENT
    /// is re-created (self-healing after expiry or a store restart). An entry
    /// owned by ANOTHER pod is left untouched and its session id is returned
    /// in the `Vec` (the caller lost it).
    async fn heartbeat(&self, session_ids: &[String], pod_id: &str) -> PresenceResult<Vec<String>>;

    /// Remove the entry only if it is still owned by `pod_id`
    /// (compare-and-delete). Returns whether it was removed.
    async fn unregister(&self, session_id: &str, pod_id: &str) -> PresenceResult<bool>;

    /// Which pod currently owns the session, if any (expired entries are
    /// `None`).
    async fn find_pod(&self, session_id: &str) -> PresenceResult<Option<String>>;

    /// True only for the no-op default, so callers can skip all presence work.
    fn is_noop(&self) -> bool {
        false
    }
}

/// The default store: records nothing and finds nothing.
///
/// A single-pod router uses this, and checks [`PresenceStore::is_noop`] to
/// skip registration and the heartbeat task entirely.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopPresence;

#[async_trait]
impl PresenceStore for NoopPresence {
    async fn register(&self, _session_id: &str, _pod_id: &str) -> PresenceResult<Option<String>> {
        Ok(None)
    }

    async fn heartbeat(
        &self,
        _session_ids: &[String],
        _pod_id: &str,
    ) -> PresenceResult<Vec<String>> {
        Ok(Vec::new())
    }

    async fn unregister(&self, _session_id: &str, _pod_id: &str) -> PresenceResult<bool> {
        Ok(false)
    }

    async fn find_pod(&self, _session_id: &str) -> PresenceResult<Option<String>> {
        Ok(None)
    }

    fn is_noop(&self) -> bool {
        true
    }
}
