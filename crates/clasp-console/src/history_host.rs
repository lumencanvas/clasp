//! What the host remembers of past writes, for the Replay and history
//! page: search the record and see a part of the address space as it was
//! at a moment. The host keeps the record (the relay in its journal); the
//! console only asks.

use std::future::Future;
use std::pin::Pin;

use serde::Serialize;

/// An answer the host gives later.
pub type Answer<T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send>>;

/// The most entries one search returns.
pub const MOST_FOUND: usize = 500;

/// One write or event on record.
#[derive(Clone, Debug, Serialize)]
pub struct HistoryEntry {
    pub seq: u64,
    /// Milliseconds since the epoch.
    pub at: u64,
    /// The session or entity that wrote it.
    pub writer: String,
    pub address: String,
    /// `param`, `event`, `stream`, `gesture` or `timeline`.
    pub kind: String,
    pub value: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

/// What to look for.
#[derive(Clone, Debug, Default)]
pub struct HistoryQuery {
    /// An address pattern, such as `/lights/**`.
    pub pattern: String,
    /// Milliseconds since the epoch, both ends included.
    pub from: Option<u64>,
    pub to: Option<u64>,
    /// Part of the writer's id or name.
    pub writer: Option<String>,
    /// Kinds to keep; all when empty.
    pub kinds: Vec<String>,
    /// At most this many, newest first; capped at [`MOST_FOUND`].
    pub limit: usize,
}

/// Entries found, newest first.
#[derive(Clone, Debug, Serialize)]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    /// Entries read to find them.
    pub scanned: u64,
    /// The whole record (or the whole time range) was read; when false,
    /// older matches may exist past what one search reads.
    pub complete: bool,
    /// When the oldest entry read was written, in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reached: Option<u64>,
}

/// Values under a pattern as they were at a moment: each address's last
/// write at or before it.
#[derive(Clone, Debug, Serialize)]
pub struct StateAt {
    pub at: u64,
    pub values: Vec<HistoryEntry>,
    pub scanned: u64,
    /// The record was read back to its start; when false, addresses last
    /// written before what was read are missing.
    pub complete: bool,
    /// When the oldest entry read was written, in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reached: Option<u64>,
}

/// What the record is and how much it holds.
#[derive(Clone, Debug, Serialize)]
pub struct HistoryFacts {
    /// Such as `SQLite at ./journal.db` or `memory`.
    pub backend: String,
    pub entries: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oldest: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub newest: Option<u64>,
    /// How much it keeps, in plain words, such as `the newest 200000 entries`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keeps: Option<String>,
}

/// A host that keeps a record of writes.
pub trait HostHistory: Send + Sync + 'static {
    fn facts(&self) -> Answer<HistoryFacts>;

    fn search(&self, query: HistoryQuery) -> Answer<HistoryPage>;

    /// Values under `pattern` as they were at `at` (milliseconds).
    fn state_at(&self, pattern: String, at: u64) -> Answer<StateAt>;
}
