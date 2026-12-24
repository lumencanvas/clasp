//! [`RedisPresence`]: a [`PresenceStore`] backed by Redis or Valkey.
//!
//! Enabled by the `redis` Cargo feature. The `redis` crate this module is
//! built on needs Rust 1.88, newer than the workspace `rust-version`, so only
//! builds that enable the feature need the newer toolchain.
//!
//! # Data model
//!
//! One string key per session: `<prefix><session_id>` holds the owning pod id
//! and carries the store TTL as a millisecond expiry (`PX`), so a crashed
//! pod's sessions disappear on their own. Session ids and pod ids are written
//! as they are; Redis keys and values are binary safe.
//!
//! # Commands
//!
//! - `register` is one `SET key pod PX ttl GET` (needs Redis 6.2 or Valkey).
//! - `heartbeat` runs a fenced Lua script per session, pipelined in chunks of
//!   [`HEARTBEAT_CHUNK`], so ten thousand sessions cost about twenty round
//!   trips.
//! - `unregister` is a Lua compare-and-delete.
//! - `find_pod` is one `GET`.
//!
//! The store never scans the keyspace (no `KEYS`, no `SCAN`).
//!
//! # Bounded waits
//!
//! Every call is bounded. The connection manager is configured with a
//! response timeout and a connection timeout, and each round trip also runs
//! under an overall deadline, so a hung or unreachable Redis produces a
//! [`PresenceError::Timeout`] instead of blocking the caller.
//!
//! # Redis Cluster
//!
//! This store talks to a single endpoint (a standalone server, or a primary
//! behind a proxy or a Sentinel-managed address). Every script touches
//! exactly one key, so the commands themselves are cluster-safe, but the
//! pipelined heartbeat is not routed per slot. Cluster support would need a
//! cluster connection.

use std::future::Future;
use std::time::Duration;

use ::redis::aio::{ConnectionManager, ConnectionManagerConfig};
use ::redis::{Client, ErrorKind, RedisError, Script, ServerErrorKind};
use async_trait::async_trait;

use crate::store::{PresenceError, PresenceResult, PresenceStore};

/// Key prefix used unless [`RedisPresence::with_prefix`] overrides it.
pub const DEFAULT_KEY_PREFIX: &str = "clasp:presence:";

/// How many sessions one heartbeat round trip refreshes.
pub const HEARTBEAT_CHUNK: usize = 500;

/// How long one command may wait for its response.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long one connection attempt may take.
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(2);

/// How many times a failed connection attempt is retried before the error
/// surfaces.
const CONNECTION_RETRIES: usize = 2;

/// Upper bound on the backoff between two connection attempts.
const MAX_RETRY_DELAY: Duration = Duration::from_millis(500);

/// Overall deadline for [`RedisPresence::connect`], covering every attempt.
const CONNECT_DEADLINE: Duration = Duration::from_secs(5);

/// Overall deadline for one round trip. Slightly above the response timeout
/// so the driver's own timeout normally fires first; this one also covers the
/// time a call spends waiting for a reconnect.
const ROUND_TRIP_DEADLINE: Duration = Duration::from_millis(2500);

/// Refresh the key when it is absent or already ours. Returns 1 when the key
/// is ours afterwards and 0 when another pod owns it (the key is untouched).
const HEARTBEAT_SCRIPT: &str = r"
local current = redis.call('GET', KEYS[1])
if current == false or current == ARGV[1] then
  redis.call('SET', KEYS[1], ARGV[1], 'PX', ARGV[2])
  return 1
end
return 0
";

/// Delete the key only while it still names this pod. Returns the number of
/// keys removed.
const UNREGISTER_SCRIPT: &str = r"
if redis.call('GET', KEYS[1]) == ARGV[1] then
  return redis.call('DEL', KEYS[1])
end
return 0
";

/// The one place the connection manager is configured: bounded timeouts and
/// bounded retries, so no call can wait on Redis indefinitely.
fn manager_config() -> ConnectionManagerConfig {
    ConnectionManagerConfig::new()
        .set_response_timeout(Some(RESPONSE_TIMEOUT))
        .set_connection_timeout(Some(CONNECTION_TIMEOUT))
        .set_number_of_retries(CONNECTION_RETRIES)
        .set_max_delay(MAX_RETRY_DELAY)
}

/// The Redis key for a session.
fn session_key(prefix: &str, session_id: &str) -> String {
    let mut key = String::with_capacity(prefix.len() + session_id.len());
    key.push_str(prefix);
    key.push_str(session_id);
    key
}

/// The TTL as the millisecond count Redis `PX` takes. Redis rejects a zero
/// expiry, so a TTL below one millisecond becomes one millisecond.
fn ttl_millis(ttl: Duration) -> u64 {
    u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1)
}

/// Translate a driver error. Timeouts keep their own variant so a caller can
/// tell a slow store from a broken one.
fn map_error(err: RedisError) -> PresenceError {
    if err.is_timeout() {
        PresenceError::Timeout(err.to_string())
    } else {
        PresenceError::Backend(err.to_string())
    }
}

/// Whether the server answered that it does not know the script.
fn is_no_script(err: &RedisError) -> bool {
    err.kind() == ErrorKind::Server(ServerErrorKind::NoScript)
}

/// The previous owner as `register` reports it: only a different pod counts.
fn previous_owner(previous: Option<String>, pod_id: &str) -> Option<String> {
    previous.filter(|owner| owner != pod_id)
}

/// Pair one chunk of session ids with the script replies for that chunk and
/// keep the ids whose reply says another pod owns them.
fn lost_in_chunk(chunk: &[String], replies: &[i64]) -> PresenceResult<Vec<String>> {
    if chunk.len() != replies.len() {
        return Err(PresenceError::Backend(format!(
            "heartbeat sent {} sessions and got {} replies",
            chunk.len(),
            replies.len()
        )));
    }
    Ok(chunk
        .iter()
        .zip(replies)
        .filter(|(_, reply)| **reply == 0)
        .map(|(session_id, _)| session_id.clone())
        .collect())
}

/// Why a round trip failed, before it is flattened into a [`PresenceError`].
/// The driver error is kept so the heartbeat can recognise a missing script.
#[derive(Debug)]
enum Failure {
    /// The driver reported an error.
    Driver(RedisError),
    /// The overall deadline passed first.
    Deadline(String),
}

impl From<Failure> for PresenceError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Driver(err) => map_error(err),
            Failure::Deadline(what) => PresenceError::Timeout(what),
        }
    }
}

/// Run one round trip under an overall deadline.
async fn bounded<T, F>(what: &str, deadline: Duration, fut: F) -> Result<T, Failure>
where
    F: Future<Output = Result<T, RedisError>>,
{
    match tokio::time::timeout(deadline, fut).await {
        Ok(result) => result.map_err(Failure::Driver),
        Err(_) => Err(Failure::Deadline(format!(
            "{what} did not finish within {deadline:?}"
        ))),
    }
}

/// Presence in Redis or Valkey. Cheap to clone; clones share one connection.
#[derive(Clone)]
pub struct RedisPresence {
    manager: ConnectionManager,
    prefix: String,
    ttl: Duration,
    heartbeat: Script,
    unregister: Script,
}

impl std::fmt::Debug for RedisPresence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The connection is left out: its debug output can include the URL,
        // and a URL can carry a password.
        f.debug_struct("RedisPresence")
            .field("prefix", &self.prefix)
            .field("ttl", &self.ttl)
            .finish_non_exhaustive()
    }
}

impl RedisPresence {
    /// Connect to `url` (`redis://host:port`, or `rediss://` with the
    /// `redis-tls` feature) and use `ttl` as the lifetime of every entry.
    ///
    /// Fails within a few seconds if the server cannot be reached; it never
    /// waits indefinitely.
    pub async fn connect(url: &str, ttl: Duration) -> PresenceResult<Self> {
        let client = Client::open(url).map_err(map_error)?;
        let manager = bounded(
            "connecting to redis",
            CONNECT_DEADLINE,
            ConnectionManager::new_with_config(client, manager_config()),
        )
        .await?;
        Ok(Self {
            manager,
            prefix: DEFAULT_KEY_PREFIX.to_string(),
            ttl,
            heartbeat: Script::new(HEARTBEAT_SCRIPT),
            unregister: Script::new(UNREGISTER_SCRIPT),
        })
    }

    /// Replace the key prefix (default [`DEFAULT_KEY_PREFIX`]). Stores that
    /// share one Redis but must not see each other use different prefixes.
    pub fn with_prefix(mut self, prefix: String) -> Self {
        self.prefix = prefix;
        self
    }

    /// The TTL every entry is written with.
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// The key prefix in use.
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    fn key(&self, session_id: &str) -> String {
        session_key(&self.prefix, session_id)
    }

    /// Heartbeat one chunk in a single pipelined round trip and return the
    /// script replies in order.
    ///
    /// A pipeline sends the script by hash and, unlike a single invocation,
    /// does not load it when the server does not know it (first use, a
    /// restart, a failover, SCRIPT FLUSH). So every pipeline starts with a
    /// `SCRIPT LOAD`, which is idempotent and costs a few hundred bytes per
    /// round trip instead of an extra round trip.
    async fn heartbeat_round_trip(
        &self,
        chunk: &[String],
        pod_id: &str,
    ) -> Result<Vec<i64>, Failure> {
        let ttl = ttl_millis(self.ttl);
        let mut pipe = ::redis::pipe();
        pipe.cmd("SCRIPT")
            .arg("LOAD")
            .arg(HEARTBEAT_SCRIPT)
            .ignore();
        for session_id in chunk {
            pipe.invoke_script(
                self.heartbeat
                    .key(self.key(session_id))
                    .arg(pod_id)
                    .arg(ttl),
            );
        }
        let mut conn = self.manager.clone();
        bounded(
            "presence heartbeat",
            ROUND_TRIP_DEADLINE,
            pipe.query_async::<Vec<i64>>(&mut conn),
        )
        .await
    }
}

impl RedisPresence {
    /// Run the unregister script once (the driver loads it if needed).
    async fn unregister_round_trip(&self, session_id: &str, pod_id: &str) -> Result<i64, Failure> {
        let mut invocation = self.unregister.prepare_invoke();
        invocation.key(self.key(session_id)).arg(pod_id);
        let mut conn = self.manager.clone();
        bounded(
            "presence unregister",
            ROUND_TRIP_DEADLINE,
            invocation.invoke_async(&mut conn),
        )
        .await
    }
}

#[async_trait]
impl PresenceStore for RedisPresence {
    async fn register(&self, session_id: &str, pod_id: &str) -> PresenceResult<Option<String>> {
        let mut cmd = ::redis::cmd("SET");
        cmd.arg(self.key(session_id))
            .arg(pod_id)
            .arg("PX")
            .arg(ttl_millis(self.ttl))
            .arg("GET");
        let mut conn = self.manager.clone();
        let previous: Option<String> = bounded(
            "presence register",
            ROUND_TRIP_DEADLINE,
            cmd.query_async(&mut conn),
        )
        .await?;
        Ok(previous_owner(previous, pod_id))
    }

    /// A failure part way through a large batch returns the error and drops
    /// the lost ids collected so far. Every chunk before the failure was
    /// refreshed, and the next heartbeat reports the lost ids again.
    async fn heartbeat(&self, session_ids: &[String], pod_id: &str) -> PresenceResult<Vec<String>> {
        let mut lost = Vec::new();
        for chunk in session_ids.chunks(HEARTBEAT_CHUNK) {
            let replies = match self.heartbeat_round_trip(chunk, pod_id).await {
                // Only possible if another client flushed the script cache
                // between the load and the calls of one pipeline. The script
                // is idempotent, so running the whole chunk again is safe.
                Err(Failure::Driver(err)) if is_no_script(&err) => {
                    self.heartbeat_round_trip(chunk, pod_id).await?
                }
                other => other?,
            };
            lost.extend(lost_in_chunk(chunk, &replies)?);
        }
        Ok(lost)
    }

    async fn unregister(&self, session_id: &str, pod_id: &str) -> PresenceResult<bool> {
        let removed = match self.unregister_round_trip(session_id, pod_id).await {
            // The driver loads an unknown script and calls it again, once. A
            // second flush between the two (another client, or a failover in
            // progress) fails that call too. The script only deletes the key
            // if this pod still owns it, so running it again is safe.
            Err(Failure::Driver(err)) if is_no_script(&err) => {
                self.unregister_round_trip(session_id, pod_id).await?
            }
            other => other?,
        };
        Ok(removed > 0)
    }

    async fn find_pod(&self, session_id: &str) -> PresenceResult<Option<String>> {
        let mut cmd = ::redis::cmd("GET");
        cmd.arg(self.key(session_id));
        let mut conn = self.manager.clone();
        let owner: Option<String> = bounded(
            "presence find_pod",
            ROUND_TRIP_DEADLINE,
            cmd.query_async(&mut conn),
        )
        .await?;
        Ok(owner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    fn ids(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("s{i}")).collect()
    }

    #[test]
    fn key_is_prefix_plus_session_id_unchanged() {
        assert_eq!(session_key(DEFAULT_KEY_PREFIX, "abc"), "clasp:presence:abc");
        // Session ids are opaque: nothing is escaped or trimmed.
        assert_eq!(session_key("p:", "a:b/c d\u{e9}"), "p:a:b/c d\u{e9}");
        assert_eq!(session_key("", "x"), "x");
        assert_eq!(session_key("p:", ""), "p:");
    }

    #[test]
    fn distinct_sessions_get_distinct_keys() {
        assert_ne!(session_key("p:", "a"), session_key("p:", "a "));
        assert_ne!(session_key("p:", "a"), session_key("p:", "A"));
    }

    #[test]
    fn ttl_is_sent_in_milliseconds() {
        assert_eq!(ttl_millis(Duration::from_secs(30)), 30_000);
        assert_eq!(ttl_millis(Duration::from_millis(300)), 300);
    }

    #[test]
    fn ttl_never_rounds_down_to_zero() {
        assert_eq!(ttl_millis(Duration::ZERO), 1);
        assert_eq!(ttl_millis(Duration::from_micros(10)), 1);
        assert_eq!(ttl_millis(Duration::MAX), u64::MAX);
    }

    #[test]
    fn previous_owner_ignores_the_same_pod() {
        assert_eq!(previous_owner(None, "pod-a"), None);
        assert_eq!(previous_owner(Some("pod-a".into()), "pod-a"), None);
        assert_eq!(
            previous_owner(Some("pod-b".into()), "pod-a"),
            Some("pod-b".to_string())
        );
    }

    #[test]
    fn heartbeat_chunks_cover_every_session_once() {
        for n in [
            0,
            1,
            HEARTBEAT_CHUNK - 1,
            HEARTBEAT_CHUNK,
            HEARTBEAT_CHUNK + 1,
            10_000,
        ] {
            let all = ids(n);
            let chunks: Vec<&[String]> = all.chunks(HEARTBEAT_CHUNK).collect();
            assert_eq!(chunks.len(), n.div_ceil(HEARTBEAT_CHUNK));
            assert!(chunks.iter().all(|c| c.len() <= HEARTBEAT_CHUNK));
            let rejoined: Vec<String> = chunks.concat();
            assert_eq!(rejoined, all);
        }
    }

    #[test]
    fn ten_thousand_sessions_are_a_handful_of_round_trips() {
        assert_eq!(ids(10_000).chunks(HEARTBEAT_CHUNK).count(), 20);
    }

    #[test]
    fn lost_ids_are_the_zero_replies_in_order() {
        let chunk = ids(5);
        let lost = lost_in_chunk(&chunk, &[1, 0, 1, 0, 0]).unwrap();
        assert_eq!(lost, vec!["s1", "s3", "s4"]);
        assert!(lost_in_chunk(&chunk, &[1, 1, 1, 1, 1]).unwrap().is_empty());
        assert!(lost_in_chunk(&[], &[]).unwrap().is_empty());
    }

    #[test]
    fn a_reply_count_mismatch_is_a_backend_error() {
        let err = lost_in_chunk(&ids(3), &[1, 1]).unwrap_err();
        assert!(matches!(err, PresenceError::Backend(_)), "{err:?}");
    }

    #[test]
    fn io_timeouts_map_to_timeout() {
        let err = RedisError::from(io::Error::new(io::ErrorKind::TimedOut, "slow"));
        assert!(matches!(map_error(err), PresenceError::Timeout(_)));
    }

    #[test]
    fn other_errors_map_to_backend() {
        let refused = RedisError::from(io::Error::new(io::ErrorKind::ConnectionRefused, "no"));
        assert!(matches!(map_error(refused), PresenceError::Backend(_)));
        let bad_url = Client::open("not a url").unwrap_err();
        assert!(matches!(map_error(bad_url), PresenceError::Backend(_)));
    }

    #[test]
    fn a_passed_deadline_maps_to_timeout() {
        let err = PresenceError::from(Failure::Deadline("x did not finish".into()));
        assert!(matches!(err, PresenceError::Timeout(ref m) if m.contains("did not finish")));
    }

    #[tokio::test]
    async fn bounded_cuts_off_a_future_that_never_finishes() {
        let never = std::future::pending::<Result<(), RedisError>>();
        let failure = bounded("waiting", Duration::from_millis(20), never)
            .await
            .unwrap_err();
        assert!(matches!(failure, Failure::Deadline(ref m) if m.contains("waiting")));
    }

    #[tokio::test]
    async fn bounded_passes_a_driver_error_through() {
        let fut = async {
            Err::<(), _>(RedisError::from(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "reset",
            )))
        };
        let failure = bounded("x", Duration::from_secs(1), fut).await.unwrap_err();
        assert!(matches!(failure, Failure::Driver(_)));
    }

    #[test]
    fn manager_config_bounds_every_wait() {
        let config = manager_config();
        assert_eq!(config.response_timeout(), Some(RESPONSE_TIMEOUT));
        assert_eq!(config.connection_timeout(), Some(CONNECTION_TIMEOUT));
        assert_eq!(config.number_of_retries(), CONNECTION_RETRIES);
        assert_eq!(config.max_delay(), Some(MAX_RETRY_DELAY));
    }

    #[test]
    fn scripts_touch_exactly_one_key_and_never_scan() {
        for script in [HEARTBEAT_SCRIPT, UNREGISTER_SCRIPT] {
            assert!(script.contains("KEYS[1]"));
            assert!(!script.contains("KEYS[2]"));
            assert!(!script.contains("'KEYS'"));
            assert!(!script.contains("SCAN"));
        }
    }
}
