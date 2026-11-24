//! Session presence abstraction for CLASP.
//!
//! In a symmetric cluster a message addressed to one session (a reply, a
//! direct delivery) has to reach the pod that holds that session's
//! connection. Presence is the shared answer to "which pod owns session X":
//! each pod registers the sessions it accepts under its own pod id with a
//! TTL, refreshes them with a periodic heartbeat, and removes them when the
//! session ends. An entry that is not refreshed expires, so a crashed pod's
//! sessions disappear on their own (scaling plan Phase 4).
//!
//! This crate provides the [`PresenceStore`] trait, the [`NoopPresence`]
//! default (single pod, no presence work at all), and [`InMemoryPresence`]
//! for tests and for several routers embedded in one process. Networked
//! stores (Redis, NATS KV) implement the same trait in their own crates or
//! behind their own features, and prove themselves against the shared
//! conformance suite in the `conformance` module (enabled by the
//! `conformance` Cargo feature).
//!
//! The default build depends on `async-trait` and `thiserror` only and has no
//! runtime dependency.
//!
//! # Cargo features
//!
//! - `conformance`: the shared conformance suite. Pulls in `tokio` (time).
//! - `redis`: `RedisPresence`, a store backed by Redis 6.2 or newer, or by
//!   Valkey. Pulls in the `redis` crate (1.8) and `tokio`. The `redis` crate
//!   needs Rust 1.88, which is newer than the workspace `rust-version` of
//!   1.75, so a build that enables this feature needs a 1.88 or newer
//!   toolchain. The default build is not affected.
//! - `redis-tls`: adds `rediss://` URL support to `RedisPresence` through
//!   rustls with the platform's native root certificates.

#[cfg(feature = "conformance")]
pub mod conformance;
pub mod memory;
#[cfg(feature = "redis")]
pub mod redis;
pub mod store;

use std::time::Duration;

pub use memory::InMemoryPresence;
#[cfg(feature = "redis")]
pub use redis::RedisPresence;
pub use store::{NoopPresence, PresenceError, PresenceResult, PresenceStore};

/// Default lifetime of a presence entry that is not refreshed.
pub const DEFAULT_PRESENCE_TTL: Duration = Duration::from_secs(30);

/// Default interval between heartbeats. Half the default TTL, so one missed
/// heartbeat does not expire a live session.
pub const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
