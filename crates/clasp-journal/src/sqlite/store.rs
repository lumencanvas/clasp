//! The SQLite connection and the blocking operations on it.
//!
//! Every call here does disk I/O and holds the connection's lock, so
//! [`SqliteJournal`](super::SqliteJournal) runs them on the blocking pool,
//! never on an async worker.

use clasp_core::SignalType;
#[cfg(feature = "integrity")]
use hex;
#[cfg(feature = "integrity")]
use hmac::{Hmac, Mac};
use parking_lot::Mutex;
use rusqlite::{params, Connection};
#[cfg(feature = "integrity")]
use sha2::Sha256;
use tokio::sync::oneshot;

use super::filter::PatternFilter;
use crate::entry::{JournalEntry, ParamSnapshot};
use crate::error::{JournalError, Result};

#[cfg(feature = "integrity")]
type HmacSha256 = Hmac<Sha256>;

/// An open journal database.
pub(crate) struct Store {
    pub(crate) conn: Mutex<Connection>,
    #[cfg(feature = "integrity")]
    pub(super) hmac_key: Option<[u8; 32]>,
}

impl Store {
    pub(super) fn init_tables(&self) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;

            CREATE TABLE IF NOT EXISTS journal_entries (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp INTEGER NOT NULL,
                author TEXT NOT NULL,
                address TEXT NOT NULL,
                signal_type TEXT NOT NULL,
                value_json TEXT NOT NULL,
                revision INTEGER,
                msg_type INTEGER NOT NULL,
                hmac TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_entries_address ON journal_entries(address);
            CREATE INDEX IF NOT EXISTS idx_entries_timestamp ON journal_entries(timestamp);
            CREATE INDEX IF NOT EXISTS idx_entries_signal_type ON journal_entries(signal_type);

            CREATE TABLE IF NOT EXISTS snapshots (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at INTEGER NOT NULL,
                seq_at INTEGER NOT NULL,
                data_json TEXT NOT NULL
            );
            ",
        )
        .map_err(|e| JournalError::StorageError(e.to_string()))?;

        // Migration: add hmac column to existing databases that lack it
        let has_hmac: bool = conn
            .prepare("SELECT hmac FROM journal_entries LIMIT 0")
            .is_ok();
        if !has_hmac {
            conn.execute_batch("ALTER TABLE journal_entries ADD COLUMN hmac TEXT")
                .map_err(|e| JournalError::StorageError(format!("migration failed: {}", e)))?;
        }

        Ok(())
    }

    fn signal_type_to_str(st: &SignalType) -> &'static str {
        match st {
            SignalType::Param => "param",
            SignalType::Event => "event",
            SignalType::Stream => "stream",
            SignalType::Gesture => "gesture",
            SignalType::Timeline => "timeline",
        }
    }

    fn str_to_signal_type(s: &str) -> SignalType {
        match s {
            "param" => SignalType::Param,
            "event" => SignalType::Event,
            "stream" => SignalType::Stream,
            "gesture" => SignalType::Gesture,
            "timeline" => SignalType::Timeline,
            _ => SignalType::Event,
        }
    }

    /// Compute HMAC-SHA256 over address, value_json, and timestamp.
    /// See pentest JNL-01: Journal Tampering
    #[cfg(feature = "integrity")]
    fn compute_hmac(key: &[u8; 32], address: &str, value_json: &str, timestamp: u64) -> String {
        let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
        mac.update(address.as_bytes());
        mac.update(value_json.as_bytes());
        mac.update(&timestamp.to_le_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    /// Verify an HMAC against computed value. See pentest JNL-01: Journal Tampering
    #[cfg(feature = "integrity")]
    fn verify_hmac(
        key: &[u8; 32],
        address: &str,
        value_json: &str,
        timestamp: u64,
        expected: &str,
    ) -> bool {
        let computed = Self::compute_hmac(key, address, value_json, timestamp);
        // Constant-time comparison via the hmac crate
        let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
        mac.update(address.as_bytes());
        mac.update(value_json.as_bytes());
        mac.update(&timestamp.to_le_bytes());
        // Decode expected hex and verify
        if let Ok(expected_bytes) = hex::decode(expected) {
            mac.verify_slice(&expected_bytes).is_ok()
        } else {
            // Invalid hex in stored HMAC
            computed == expected
        }
    }

    pub(super) fn append(&self, entry: JournalEntry) -> Result<u64> {
        let conn = self.conn.lock();
        let value_json = serde_json::to_string(&entry.value)
            .map_err(|e| JournalError::SerializationError(e.to_string()))?;

        #[cfg(feature = "integrity")]
        let hmac_value: Option<String> = self
            .hmac_key
            .map(|key| Self::compute_hmac(&key, &entry.address, &value_json, entry.timestamp));
        #[cfg(not(feature = "integrity"))]
        let hmac_value: Option<String> = None;

        conn.execute(
            "INSERT INTO journal_entries (timestamp, author, address, signal_type, value_json, revision, msg_type, hmac)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                entry.timestamp as i64,
                entry.author,
                entry.address,
                Self::signal_type_to_str(&entry.signal_type),
                value_json,
                entry.revision.map(|r| r as i64),
                entry.msg_type as i64,
                hmac_value,
            ],
        )
        .map_err(|e| JournalError::StorageError(e.to_string()))?;

        let seq = conn.last_insert_rowid() as u64;
        Ok(seq)
    }

    pub(super) fn query(
        &self,
        pattern: &str,
        from: Option<u64>,
        to: Option<u64>,
        limit: Option<u32>,
        types: &[SignalType],
    ) -> Result<Vec<JournalEntry>> {
        let conn = self.conn.lock();

        let mut sql = String::from(
            "SELECT seq, timestamp, author, address, signal_type, value_json, revision, msg_type, hmac FROM journal_entries WHERE 1=1",
        );
        let mut sql_params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

        let filter = PatternFilter::new(pattern);
        filter.push_sql(&mut sql, &mut sql_params);
        let needs_rust_filter = filter.needs_rust_filter();

        if let Some(from) = from {
            sql.push_str(&format!(" AND timestamp >= ?{}", sql_params.len() + 1));
            sql_params.push(Box::new(from as i64));
        }
        if let Some(to) = to {
            sql.push_str(&format!(" AND timestamp <= ?{}", sql_params.len() + 1));
            sql_params.push(Box::new(to as i64));
        }
        if !types.is_empty() {
            let type_strs: Vec<String> = types
                .iter()
                .map(|t| format!("'{}'", Self::signal_type_to_str(t)))
                .collect();
            sql.push_str(&format!(" AND signal_type IN ({})", type_strs.join(",")));
        }

        sql.push_str(" ORDER BY seq ASC");

        // The SQL of a pattern that needs the Rust filter selects more rows
        // than it matches, so its limit is applied after that filter.
        if let Some(limit) = limit.filter(|_| !needs_rust_filter) {
            sql.push_str(&format!(" LIMIT ?{}", sql_params.len() + 1));
            sql_params.push(Box::new(limit as i64));
        }
        let limit = limit.map_or(usize::MAX, |l| l as usize);

        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            sql_params.iter().map(|p| p.as_ref()).collect();
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| JournalError::StorageError(e.to_string()))?;

        let rows = stmt
            .query_map(param_refs.as_slice(), |row| {
                let value_json: String = row.get(5)?;
                let revision: Option<i64> = row.get(6)?;
                let sig_str: String = row.get(4)?;
                let stored_hmac: Option<String> = row.get(8)?;

                Ok((
                    JournalEntry {
                        seq: row.get::<_, i64>(0)? as u64,
                        timestamp: row.get::<_, i64>(1)? as u64,
                        author: row.get(2)?,
                        address: row.get(3)?,
                        signal_type: Self::str_to_signal_type(&sig_str),
                        value: serde_json::from_str(&value_json).unwrap_or(clasp_core::Value::Null),
                        revision: revision.map(|r| r as u64),
                        msg_type: row.get::<_, i64>(7)? as u8,
                    },
                    value_json,
                    stored_hmac,
                ))
            })
            .map_err(|e| JournalError::StorageError(e.to_string()))?;

        let mut results = Vec::new();
        for row in rows {
            if results.len() >= limit {
                break;
            }
            let (entry, _value_json, stored_hmac) =
                row.map_err(|e| JournalError::StorageError(e.to_string()))?;
            if needs_rust_filter && !clasp_core::address::glob_match(pattern, &entry.address) {
                continue;
            }

            // Verify HMAC integrity if key is configured and entry has an HMAC
            #[cfg(feature = "integrity")]
            if let Some(ref key) = self.hmac_key {
                if let Some(ref expected_hmac) = stored_hmac {
                    if !Self::verify_hmac(
                        key,
                        &entry.address,
                        &_value_json,
                        entry.timestamp,
                        expected_hmac,
                    ) {
                        return Err(JournalError::IntegrityViolation {
                            seq: entry.seq,
                            reason: "HMAC mismatch".to_string(),
                        });
                    }
                }
                // If stored_hmac is None, entry was written without integrity — allow it.
                // Migration path: old entries written before HMAC was enabled have NULL hmac.
            }
            let _ = stored_hmac; // Suppress unused warning when integrity feature is off

            results.push(entry);
        }

        Ok(results)
    }

    pub(super) fn since(&self, seq: u64, limit: Option<u32>) -> Result<Vec<JournalEntry>> {
        let conn = self.conn.lock();

        let sql = if let Some(limit) = limit {
            format!(
                "SELECT seq, timestamp, author, address, signal_type, value_json, revision, msg_type, hmac \
                 FROM journal_entries WHERE seq > ?1 ORDER BY seq ASC LIMIT {}",
                limit
            )
        } else {
            "SELECT seq, timestamp, author, address, signal_type, value_json, revision, msg_type, hmac \
             FROM journal_entries WHERE seq > ?1 ORDER BY seq ASC"
                .to_string()
        };

        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| JournalError::StorageError(e.to_string()))?;

        let rows = stmt
            .query_map(params![seq as i64], |row| {
                let value_json: String = row.get(5)?;
                let revision: Option<i64> = row.get(6)?;
                let sig_str: String = row.get(4)?;
                let stored_hmac: Option<String> = row.get(8)?;

                Ok((
                    JournalEntry {
                        seq: row.get::<_, i64>(0)? as u64,
                        timestamp: row.get::<_, i64>(1)? as u64,
                        author: row.get(2)?,
                        address: row.get(3)?,
                        signal_type: Self::str_to_signal_type(&sig_str),
                        value: serde_json::from_str(&value_json).unwrap_or(clasp_core::Value::Null),
                        revision: revision.map(|r| r as u64),
                        msg_type: row.get::<_, i64>(7)? as u8,
                    },
                    value_json,
                    stored_hmac,
                ))
            })
            .map_err(|e| JournalError::StorageError(e.to_string()))?;

        let mut results = Vec::new();
        for row in rows {
            let (entry, _value_json, stored_hmac) =
                row.map_err(|e| JournalError::StorageError(e.to_string()))?;

            #[cfg(feature = "integrity")]
            if let Some(ref key) = self.hmac_key {
                if let Some(ref expected_hmac) = stored_hmac {
                    if !Self::verify_hmac(
                        key,
                        &entry.address,
                        &_value_json,
                        entry.timestamp,
                        expected_hmac,
                    ) {
                        return Err(JournalError::IntegrityViolation {
                            seq: entry.seq,
                            reason: "HMAC mismatch".to_string(),
                        });
                    }
                }
            }
            let _ = stored_hmac;

            results.push(entry);
        }

        Ok(results)
    }

    pub(super) fn latest_seq(&self) -> Result<u64> {
        let conn = self.conn.lock();
        let seq: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM journal_entries",
                [],
                |row| row.get(0),
            )
            .map_err(|e| JournalError::StorageError(e.to_string()))?;
        Ok(seq as u64)
    }

    pub(super) fn snapshot(&self, state: &[ParamSnapshot]) -> Result<u64> {
        let conn = self.conn.lock();
        let seq: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM journal_entries",
                [],
                |row| row.get(0),
            )
            .map_err(|e| JournalError::StorageError(e.to_string()))?;

        let data_json = serde_json::to_string(state)
            .map_err(|e| JournalError::SerializationError(e.to_string()))?;

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_micros() as i64)
            .unwrap_or(0);

        conn.execute(
            "INSERT INTO snapshots (created_at, seq_at, data_json) VALUES (?1, ?2, ?3)",
            params![now, seq, data_json],
        )
        .map_err(|e| JournalError::StorageError(e.to_string()))?;
        // Only the newest snapshot is ever loaded.
        conn.execute(
            "DELETE FROM snapshots WHERE id < ?1",
            params![conn.last_insert_rowid()],
        )
        .map_err(|e| JournalError::StorageError(e.to_string()))?;

        Ok(seq as u64)
    }

    pub(super) fn load_snapshot(&self) -> Result<Option<Vec<ParamSnapshot>>> {
        let conn = self.conn.lock();

        let result: std::result::Result<String, rusqlite::Error> = conn.query_row(
            "SELECT data_json FROM snapshots ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        );

        match result {
            Ok(json) => {
                let snapshots: Vec<ParamSnapshot> = serde_json::from_str(&json)
                    .map_err(|e| JournalError::SerializationError(e.to_string()))?;
                Ok(Some(snapshots))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(JournalError::StorageError(e.to_string())),
        }
    }

    pub(super) fn compact(&self, before_seq: u64) -> Result<u64> {
        let conn = self.conn.lock();
        let removed = conn
            .execute(
                "DELETE FROM journal_entries WHERE seq < ?1",
                params![before_seq as i64],
            )
            .map_err(|e| JournalError::StorageError(e.to_string()))?;
        Ok(removed as u64)
    }

    pub(super) fn len(&self) -> Result<usize> {
        let conn = self.conn.lock();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM journal_entries", [], |row| row.get(0))
            .map_err(|e| JournalError::StorageError(e.to_string()))?;
        Ok(count as usize)
    }

    /// Append `batch` in one transaction and answer each sender.
    pub(super) fn insert_batch(
        &self,
        mut batch: Vec<(JournalEntry, oneshot::Sender<Result<u64>>)>,
    ) {
        let batch = &mut batch;
        let conn = self.conn.lock();

        // Execute all INSERTs in a single transaction
        let tx_result = conn.execute_batch("BEGIN");
        if let Err(e) = tx_result {
            let err_msg = format!("batch BEGIN failed: {}", e);
            for (_, sender) in batch.drain(..) {
                let _ = sender.send(Err(JournalError::StorageError(err_msg.clone())));
            }
            return;
        }

        let mut results: Vec<std::result::Result<u64, String>> = Vec::with_capacity(batch.len());

        for (entry, _) in batch.iter() {
            let value_json = match serde_json::to_string(&entry.value) {
                Ok(j) => j,
                Err(e) => {
                    results.push(Err(e.to_string()));
                    continue;
                }
            };

            #[cfg(feature = "integrity")]
            let hmac_value: Option<String> = self
                .hmac_key
                .map(|key| Self::compute_hmac(&key, &entry.address, &value_json, entry.timestamp));
            #[cfg(not(feature = "integrity"))]
            let hmac_value: Option<String> = None;

            match conn.execute(
                "INSERT INTO journal_entries (timestamp, author, address, signal_type, value_json, revision, msg_type, hmac)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    entry.timestamp as i64,
                    entry.author,
                    entry.address,
                    Self::signal_type_to_str(&entry.signal_type),
                    value_json,
                    entry.revision.map(|r| r as i64),
                    entry.msg_type as i64,
                    hmac_value,
                ],
            ) {
                Ok(_) => results.push(Ok(conn.last_insert_rowid() as u64)),
                Err(e) => results.push(Err(e.to_string())),
            }
        }

        let commit_result = conn.execute_batch("COMMIT");
        drop(conn); // Release lock before sending results

        if let Err(e) = commit_result {
            let err_msg = format!("batch COMMIT failed: {}", e);
            for (_, sender) in batch.drain(..) {
                let _ = sender.send(Err(JournalError::StorageError(err_msg.clone())));
            }
            return;
        }

        for ((_, sender), result) in batch.drain(..).zip(results) {
            let _ = sender.send(match result {
                Ok(seq) => Ok(seq),
                Err(e) => Err(JournalError::StorageError(e)),
            });
        }
    }
}
