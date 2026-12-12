//! SQLite-backed journal implementation

use async_trait::async_trait;
use clasp_core::SignalType;
use parking_lot::Mutex;
use rusqlite::Connection;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

use crate::entry::{JournalEntry, ParamSnapshot};
use crate::error::{JournalError, Result};
use crate::journal::Journal;

mod filter;
mod store;
use store::Store;

/// SQLite-backed journal for persistent storage.
///
/// Uses WAL mode for concurrent read/write access.
/// Optionally verifies entry integrity via HMAC-SHA256 (requires `integrity` feature).
/// Each operation runs on Tokio's blocking pool, so disk I/O never stalls an
/// async worker. Clones share one connection.
#[derive(Clone)]
pub struct SqliteJournal {
    pub(crate) store: Arc<Store>,
}

impl SqliteJournal {
    fn open(
        conn: Connection,
        #[allow(unused_variables)] hmac_key: Option<[u8; 32]>,
    ) -> Result<Self> {
        let store = Store {
            conn: Mutex::new(conn),
            #[cfg(feature = "integrity")]
            hmac_key,
        };
        store.init_tables()?;
        Ok(Self {
            store: Arc::new(store),
        })
    }

    /// Create a new SQLite journal at the given path.
    pub fn new(path: &str) -> Result<Self> {
        let conn = Connection::open(path).map_err(|e| JournalError::StorageError(e.to_string()))?;
        Self::open(conn, None)
    }

    /// Create a new SQLite journal with HMAC integrity verification.
    ///
    /// When an HMAC key is provided, all writes compute HMAC-SHA256 over
    /// `address || value_json || timestamp`, and all reads verify the HMAC.
    /// Entries written without HMAC (NULL hmac column) are accepted without verification.
    #[cfg(feature = "integrity")]
    pub fn with_hmac(path: &str, key: [u8; 32]) -> Result<Self> {
        let conn = Connection::open(path).map_err(|e| JournalError::StorageError(e.to_string()))?;
        Self::open(conn, Some(key))
    }

    /// Create an in-memory SQLite journal (for testing).
    pub fn in_memory() -> Result<Self> {
        let conn =
            Connection::open_in_memory().map_err(|e| JournalError::StorageError(e.to_string()))?;
        Self::open(conn, None)
    }

    /// Create an in-memory journal with HMAC integrity verification (for testing).
    #[cfg(feature = "integrity")]
    pub fn in_memory_with_hmac(key: [u8; 32]) -> Result<Self> {
        let conn =
            Connection::open_in_memory().map_err(|e| JournalError::StorageError(e.to_string()))?;
        Self::open(conn, Some(key))
    }

    /// Run `op` on the store on the blocking pool.
    async fn blocking<T, F>(&self, op: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || op(&store))
            .await
            .map_err(|e| JournalError::StorageError(format!("journal task failed: {}", e)))?
    }
}

#[async_trait]
impl Journal for SqliteJournal {
    async fn append(&self, entry: JournalEntry) -> Result<u64> {
        self.blocking(move |store| store.append(entry)).await
    }

    async fn query(
        &self,
        pattern: &str,
        from: Option<u64>,
        to: Option<u64>,
        limit: Option<u32>,
        types: &[SignalType],
    ) -> Result<Vec<JournalEntry>> {
        let pattern = pattern.to_string();
        let types = types.to_vec();
        self.blocking(move |store| store.query(&pattern, from, to, limit, &types))
            .await
    }

    async fn since(&self, seq: u64, limit: Option<u32>) -> Result<Vec<JournalEntry>> {
        self.blocking(move |store| store.since(seq, limit)).await
    }

    async fn latest_seq(&self) -> Result<u64> {
        self.blocking(|store| store.latest_seq()).await
    }

    async fn snapshot(&self, state: &[ParamSnapshot]) -> Result<u64> {
        let state = state.to_vec();
        self.blocking(move |store| store.snapshot(&state)).await
    }

    async fn load_snapshot(&self) -> Result<Option<Vec<ParamSnapshot>>> {
        self.blocking(|store| store.load_snapshot()).await
    }

    async fn compact(&self, before_seq: u64) -> Result<u64> {
        self.blocking(move |store| store.compact(before_seq)).await
    }

    async fn len(&self) -> Result<usize> {
        self.blocking(|store| store.len()).await
    }
}

/// Command sent to the batching writer thread.
enum BatchCommand {
    Write(JournalEntry, oneshot::Sender<Result<u64>>),
    Shutdown,
}

/// Batching wrapper around `SqliteJournal`.
///
/// Writes are sent to a dedicated writer task that batches multiple INSERTs
/// into a single SQLite transaction, significantly improving write throughput.
/// Reads are delegated directly to the underlying `SqliteJournal`.
pub struct BatchingSqliteJournal {
    writer_tx: mpsc::Sender<BatchCommand>,
    inner: SqliteJournal,
}

impl BatchingSqliteJournal {
    /// Create a new batching journal wrapping a `SqliteJournal`.
    ///
    /// `batch_size` — max entries per batch (default 100).
    /// `batch_timeout_ms` — max wait time before flushing a partial batch (default 10ms).
    pub fn new(inner: SqliteJournal, batch_size: usize, batch_timeout_ms: u64) -> Self {
        let (tx, rx) = mpsc::channel::<BatchCommand>(4096);

        let write_inner = inner.clone();
        tokio::spawn(async move {
            Self::writer_loop(write_inner, rx, batch_size, batch_timeout_ms).await;
        });

        Self {
            writer_tx: tx,
            inner,
        }
    }

    /// Create with default batch parameters (100 entries, 10ms timeout).
    pub fn with_defaults(inner: SqliteJournal) -> Self {
        Self::new(inner, 100, 10)
    }

    async fn writer_loop(
        inner: SqliteJournal,
        mut rx: mpsc::Receiver<BatchCommand>,
        batch_size: usize,
        batch_timeout_ms: u64,
    ) {
        let timeout = std::time::Duration::from_millis(batch_timeout_ms);
        let mut batch: Vec<(JournalEntry, oneshot::Sender<Result<u64>>)> =
            Vec::with_capacity(batch_size);

        loop {
            // Wait for the first message
            let cmd = rx.recv().await;
            match cmd {
                Some(BatchCommand::Write(entry, tx)) => {
                    batch.push((entry, tx));
                }
                Some(BatchCommand::Shutdown) | None => {
                    // Flush remaining and exit
                    if !batch.is_empty() {
                        Self::flush_batch(&inner, &mut batch).await;
                    }
                    return;
                }
            }

            // Collect more messages up to batch_size or timeout
            let deadline = tokio::time::Instant::now() + timeout;
            while batch.len() < batch_size {
                match tokio::time::timeout_at(deadline, rx.recv()).await {
                    Ok(Some(BatchCommand::Write(entry, tx))) => {
                        batch.push((entry, tx));
                    }
                    Ok(Some(BatchCommand::Shutdown)) | Ok(None) => {
                        Self::flush_batch(&inner, &mut batch).await;
                        return;
                    }
                    Err(_) => break, // Timeout — flush what we have
                }
            }

            Self::flush_batch(&inner, &mut batch).await;
        }
    }

    /// Write `batch` in one transaction on the blocking pool.
    async fn flush_batch(
        inner: &SqliteJournal,
        batch: &mut Vec<(JournalEntry, oneshot::Sender<Result<u64>>)>,
    ) {
        let entries = std::mem::take(batch);
        let store = Arc::clone(&inner.store);
        // On a failed task the senders drop, and each append sees the writer
        // drop its response.
        let _ = tokio::task::spawn_blocking(move || store.insert_batch(entries)).await;
    }
}

#[async_trait]
impl Journal for BatchingSqliteJournal {
    async fn append(&self, entry: JournalEntry) -> Result<u64> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(BatchCommand::Write(entry, tx))
            .await
            .map_err(|_| JournalError::StorageError("writer channel closed".to_string()))?;
        rx.await
            .map_err(|_| JournalError::StorageError("writer dropped response".to_string()))?
    }

    async fn query(
        &self,
        pattern: &str,
        from: Option<u64>,
        to: Option<u64>,
        limit: Option<u32>,
        types: &[SignalType],
    ) -> Result<Vec<JournalEntry>> {
        self.inner.query(pattern, from, to, limit, types).await
    }

    async fn since(&self, seq: u64, limit: Option<u32>) -> Result<Vec<JournalEntry>> {
        self.inner.since(seq, limit).await
    }

    async fn latest_seq(&self) -> Result<u64> {
        self.inner.latest_seq().await
    }

    async fn snapshot(&self, state: &[ParamSnapshot]) -> Result<u64> {
        self.inner.snapshot(state).await
    }

    async fn load_snapshot(&self) -> Result<Option<Vec<ParamSnapshot>>> {
        self.inner.load_snapshot().await
    }

    async fn compact(&self, before_seq: u64) -> Result<u64> {
        self.inner.compact(before_seq).await
    }

    async fn len(&self) -> Result<usize> {
        self.inner.len().await
    }
}

impl Drop for BatchingSqliteJournal {
    fn drop(&mut self) {
        let _ = self.writer_tx.try_send(BatchCommand::Shutdown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clasp_core::Value;

    #[tokio::test]
    async fn test_sqlite_append_and_query() {
        let journal = SqliteJournal::in_memory().unwrap();

        let entry = JournalEntry::from_set(
            "/test/value".to_string(),
            Value::Float(0.5),
            1,
            "session1".to_string(),
            1000000,
        );

        let seq = journal.append(entry).await.unwrap();
        assert_eq!(seq, 1);

        let results = journal.query("/**", None, None, None, &[]).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].address, "/test/value");
        assert_eq!(results[0].seq, 1);
    }

    #[tokio::test]
    async fn test_sqlite_since() {
        let journal = SqliteJournal::in_memory().unwrap();

        for i in 0..5 {
            let entry = JournalEntry::from_set(
                format!("/test/{}", i),
                Value::Int(i),
                (i + 1) as u64,
                "s1".to_string(),
                1000 * i as u64,
            );
            journal.append(entry).await.unwrap();
        }

        let results = journal.since(3, None).await.unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].seq, 4);
        assert_eq!(results[1].seq, 5);
    }

    #[tokio::test]
    async fn test_sqlite_snapshot() {
        let journal = SqliteJournal::in_memory().unwrap();

        let snapshots = vec![ParamSnapshot {
            address: "/test/a".to_string(),
            value: Value::Float(1.0),
            revision: 5,
            writer: "s1".to_string(),
            timestamp: 1000,
        }];

        journal.snapshot(&snapshots).await.unwrap();

        let loaded = journal.load_snapshot().await.unwrap().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].address, "/test/a");
    }

    #[tokio::test]
    async fn test_sqlite_compact() {
        let journal = SqliteJournal::in_memory().unwrap();

        for i in 0..10 {
            let entry = JournalEntry::from_set(
                format!("/test/{}", i),
                Value::Int(i),
                (i + 1) as u64,
                "s1".to_string(),
                1000 * i as u64,
            );
            journal.append(entry).await.unwrap();
        }

        let removed = journal.compact(6).await.unwrap();
        assert_eq!(removed, 5);

        let len = journal.len().await.unwrap();
        assert_eq!(len, 5);
    }

    #[tokio::test]
    async fn test_sqlite_empty_snapshot() {
        let journal = SqliteJournal::in_memory().unwrap();
        let loaded = journal.load_snapshot().await.unwrap();
        assert!(loaded.is_none());
    }

    #[tokio::test]
    async fn test_sql_pattern_filtering() {
        let journal = SqliteJournal::in_memory().unwrap();

        // Insert entries at various addresses
        for (addr, val) in [
            ("/sensors/temp", 1),
            ("/sensors/humidity", 2),
            ("/sensors/temp/room1", 3),
            ("/sensors/temp/room2", 4),
            ("/lights/room1", 5),
        ] {
            let entry = JournalEntry::from_set(
                addr.to_string(),
                Value::Int(val),
                val as u64,
                "s1".to_string(),
                1000 * val as u64,
            );
            journal.append(entry).await.unwrap();
        }

        // Exact match
        let results = journal
            .query("/sensors/temp", None, None, None, &[])
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].address, "/sensors/temp");

        // Globstar — /sensors/**
        let results = journal
            .query("/sensors/**", None, None, None, &[])
            .await
            .unwrap();
        assert_eq!(results.len(), 4);

        // Single wildcard — /sensors/*
        let results = journal
            .query("/sensors/*", None, None, None, &[])
            .await
            .unwrap();
        assert_eq!(results.len(), 2); // temp, humidity (not temp/room1, temp/room2)

        // Match all — /**
        let results = journal.query("/**", None, None, None, &[]).await.unwrap();
        assert_eq!(results.len(), 5);

        // Exact miss
        let results = journal
            .query("/sensors/pressure", None, None, None, &[])
            .await
            .unwrap();
        assert_eq!(results.len(), 0);
    }

    #[tokio::test]
    async fn test_batching_journal_basic() {
        let inner = SqliteJournal::in_memory().unwrap();
        let journal = BatchingSqliteJournal::with_defaults(inner);

        let entry = JournalEntry::from_set(
            "/test/batch".to_string(),
            Value::Float(1.0),
            1,
            "s1".to_string(),
            1000,
        );
        let seq = journal.append(entry).await.unwrap();
        assert!(seq > 0);

        let results = journal.query("/**", None, None, None, &[]).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].address, "/test/batch");
    }

    #[tokio::test]
    async fn test_batching_journal_concurrent_writes() {
        let inner = SqliteJournal::in_memory().unwrap();
        let journal = Arc::new(BatchingSqliteJournal::with_defaults(inner));

        // Spawn many concurrent writes to exercise batching
        let mut handles = Vec::new();
        for i in 0..50 {
            let j = Arc::clone(&journal);
            handles.push(tokio::spawn(async move {
                let entry = JournalEntry::from_set(
                    format!("/test/{}", i),
                    Value::Int(i),
                    (i + 1) as u64,
                    "s1".to_string(),
                    1000 * i as u64,
                );
                j.append(entry).await.unwrap()
            }));
        }

        for h in handles {
            let seq = h.await.unwrap();
            assert!(seq > 0);
        }

        let len = journal.len().await.unwrap();
        assert_eq!(len, 50);
    }

    #[cfg(feature = "integrity")]
    #[tokio::test]
    async fn test_hmac_integrity_roundtrip() {
        let key = [42u8; 32];
        let journal = SqliteJournal::in_memory_with_hmac(key).unwrap();

        let entry = JournalEntry::from_set(
            "/test/hmac".to_string(),
            Value::Float(3.14),
            1,
            "author1".to_string(),
            1000000,
        );
        journal.append(entry).await.unwrap();

        // Query should succeed — HMAC is valid
        let results = journal.query("/**", None, None, None, &[]).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].address, "/test/hmac");
    }

    #[cfg(feature = "integrity")]
    #[tokio::test]
    async fn test_hmac_detects_tampering() {
        let key = [42u8; 32];
        let journal = SqliteJournal::in_memory_with_hmac(key).unwrap();

        let entry = JournalEntry::from_set(
            "/test/tamper".to_string(),
            Value::Int(100),
            1,
            "author1".to_string(),
            1000000,
        );
        journal.append(entry).await.unwrap();

        // Tamper with the stored value
        {
            let conn = journal.store.conn.lock();
            conn.execute(
                "UPDATE journal_entries SET value_json = '999' WHERE address = '/test/tamper'",
                [],
            )
            .unwrap();
        }

        // Query should fail with IntegrityViolation
        let result = journal.query("/**", None, None, None, &[]).await;
        assert!(result.is_err());
        match result.unwrap_err() {
            JournalError::IntegrityViolation { seq, reason } => {
                assert_eq!(seq, 1);
                assert_eq!(reason, "HMAC mismatch");
            }
            other => panic!("Expected IntegrityViolation, got: {:?}", other),
        }
    }

    #[cfg(feature = "integrity")]
    #[tokio::test]
    async fn test_hmac_allows_legacy_entries() {
        let key = [42u8; 32];
        let journal = SqliteJournal::in_memory_with_hmac(key).unwrap();

        // Insert entry without HMAC (simulating legacy data)
        {
            let conn = journal.store.conn.lock();
            conn.execute(
                "INSERT INTO journal_entries (timestamp, author, address, signal_type, value_json, revision, msg_type, hmac)
                 VALUES (1000, 'legacy', '/test/old', 'param', '42', 1, 33, NULL)",
                [],
            )
            .unwrap();
        }

        // Query should succeed — NULL HMAC entries are accepted
        let results = journal.query("/**", None, None, None, &[]).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].address, "/test/old");
    }

    /// The connection is busy (another thread holds it for 300 ms) while a
    /// single-threaded runtime asks the journal for its length. The other
    /// task on that runtime must keep running meanwhile.
    #[tokio::test]
    async fn a_busy_connection_does_not_stall_the_runtime() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;

        let journal = SqliteJournal::in_memory().unwrap();
        let store = Arc::clone(&journal.store);
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _conn = store.conn.lock();
            locked_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
        });
        locked_rx.recv().unwrap();

        let ticks = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&ticks);
        let ticker = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
                counted.fetch_add(1, Ordering::SeqCst);
            }
        });
        journal.len().await.unwrap();
        ticker.abort();
        holder.join().unwrap();
        assert!(ticks.load(Ordering::SeqCst) >= 5, "the runtime stalled");
    }

    #[tokio::test]
    async fn only_the_newest_snapshot_is_kept() {
        let journal = SqliteJournal::in_memory().unwrap();
        let snap = |value| ParamSnapshot {
            address: "/a".to_string(),
            value: Value::Int(value),
            revision: 1,
            writer: "w".to_string(),
            timestamp: 0,
        };
        journal.snapshot(&[snap(1)]).await.unwrap();
        journal.snapshot(&[snap(2)]).await.unwrap();
        let rows: i64 = journal
            .store
            .conn
            .lock()
            .query_row("SELECT COUNT(*) FROM snapshots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
        let loaded = journal.load_snapshot().await.unwrap().unwrap();
        assert_eq!(loaded[0].value, Value::Int(2));
    }
}
