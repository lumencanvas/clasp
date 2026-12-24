//! Journal appends are queued in order, and a stalled journal costs at most
//! `JOURNAL_QUEUE_BYTES` of memory: past that, entries are dropped.
#![cfg(feature = "journal")]

use clasp_core::{SetMessage, Value};
use clasp_journal::{Journal, JournalEntry, MemoryJournal, ParamSnapshot};
use clasp_router::{RouterState, JOURNAL_QUEUE_BYTES};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

/// A journal whose appends wait for a permit.
struct Gated {
    inner: MemoryJournal,
    gate: Semaphore,
}

#[async_trait::async_trait]
impl Journal for Gated {
    async fn append(&self, entry: JournalEntry) -> clasp_journal::Result<u64> {
        self.gate.acquire().await.unwrap().forget();
        self.inner.append(entry).await
    }
    async fn query(
        &self,
        pattern: &str,
        from: Option<u64>,
        to: Option<u64>,
        limit: Option<u32>,
        types: &[clasp_core::SignalType],
    ) -> clasp_journal::Result<Vec<JournalEntry>> {
        self.inner.query(pattern, from, to, limit, types).await
    }
    async fn since(
        &self,
        seq: u64,
        limit: Option<u32>,
    ) -> clasp_journal::Result<Vec<JournalEntry>> {
        self.inner.since(seq, limit).await
    }
    async fn latest_seq(&self) -> clasp_journal::Result<u64> {
        self.inner.latest_seq().await
    }
    async fn snapshot(&self, state: &[ParamSnapshot]) -> clasp_journal::Result<u64> {
        self.inner.snapshot(state).await
    }
    async fn load_snapshot(&self) -> clasp_journal::Result<Option<Vec<ParamSnapshot>>> {
        self.inner.load_snapshot().await
    }
    async fn compact(&self, before_seq: u64) -> clasp_journal::Result<u64> {
        self.inner.compact(before_seq).await
    }
    async fn len(&self) -> clasp_journal::Result<usize> {
        self.inner.len().await
    }
}

fn set(address: &str, value: Value) -> SetMessage {
    SetMessage {
        address: address.to_string(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    }
}

async fn eventually(mut check: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    check()
}

#[tokio::test]
async fn a_stalled_journal_holds_at_most_the_queue_limit() {
    let journal = Arc::new(Gated {
        inner: MemoryJournal::new(1024),
        gate: Semaphore::new(0),
    });
    let mut state = RouterState::new();
    state.set_journal(Arc::clone(&journal) as Arc<dyn Journal>);

    let mib = "x".repeat(1024 * 1024);
    let writes = 2 * JOURNAL_QUEUE_BYTES / mib.len();
    for i in 0..writes {
        state
            .apply_set(
                &set(&format!("/big/{i}"), Value::String(mib.clone())),
                &"w".to_string(),
            )
            .unwrap();
    }
    let dropped = state.journal_dropped() as usize;
    let queued = writes - dropped;
    assert!(
        queued * mib.len() <= JOURNAL_QUEUE_BYTES,
        "{queued} MiB queued"
    );
    assert!(dropped >= writes / 2 - 1, "only {dropped} dropped");

    // Once the journal catches up, the queue takes entries again.
    journal.gate.add_permits(writes + 1);
    assert!(eventually(|| journal.gate.available_permits() == writes + 1 - queued).await);
    state
        .apply_set(&set("/after", Value::Int(1)), &"w".to_string())
        .unwrap();
    assert!(
        eventually(|| journal.gate.available_permits() == writes - queued).await,
        "the entry after the stall was not appended"
    );
    assert_eq!(state.journal_dropped() as usize, dropped);
}

// Several workers, so appends spawned one task each could land out of order.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entries_are_appended_in_the_order_they_were_written() {
    let journal = Arc::new(MemoryJournal::new(1024));
    let mut state = RouterState::new();
    state.set_journal(Arc::clone(&journal) as Arc<dyn Journal>);
    for value in 0..500 {
        state
            .apply_set(&set("/n", Value::Int(value)), &"w".to_string())
            .unwrap();
    }
    let mut entries = Vec::new();
    for _ in 0..200 {
        entries = journal.since(0, None).await.unwrap();
        if entries.len() == 500 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let values: Vec<Value> = entries.into_iter().map(|e| e.value).collect();
    let expected: Vec<Value> = (0..500).map(Value::Int).collect();
    assert_eq!(values, expected);
}
