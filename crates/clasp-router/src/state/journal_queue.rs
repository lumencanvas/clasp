//! The queue between the SET and PUBLISH paths and the journal.
//!
//! Writes are queued and appended by one task, in the order they were made.
//! The queue holds at most [`JOURNAL_QUEUE_BYTES`] of entries: when the
//! journal falls that far behind, new entries are dropped and counted rather
//! than held in memory without limit or made to slow the write path.

use clasp_journal::{Journal, JournalEntry};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use tokio::sync::mpsc;

/// Most bytes of entries waiting to be appended, as `entry_bytes` counts
/// them.
pub const JOURNAL_QUEUE_BYTES: usize = 16 * 1024 * 1024;

/// A journal and the queue that feeds it.
pub(crate) struct JournalHandle {
    pub(crate) journal: Arc<dyn Journal>,
    tx: mpsc::UnboundedSender<(JournalEntry, usize)>,
    rx: parking_lot::Mutex<Option<mpsc::UnboundedReceiver<(JournalEntry, usize)>>>,
    /// Set once the writer task runs. It starts on the first entry, so a
    /// journal can be configured before there is a runtime.
    started: OnceLock<()>,
    queued_bytes: Arc<AtomicUsize>,
    max_bytes: usize,
    dropped: AtomicU64,
}

impl JournalHandle {
    pub(crate) fn new(journal: Arc<dyn Journal>) -> Self {
        Self::with_max_bytes(journal, JOURNAL_QUEUE_BYTES)
    }

    pub(crate) fn with_max_bytes(journal: Arc<dyn Journal>, max_bytes: usize) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            journal,
            tx,
            rx: parking_lot::Mutex::new(Some(rx)),
            started: OnceLock::new(),
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            max_bytes,
            dropped: AtomicU64::new(0),
        }
    }

    /// Queue `entry` to be appended, or drop it if the queue is full.
    pub(crate) fn push(&self, entry: JournalEntry) {
        self.started.get_or_init(|| self.start());
        let size = entry_bytes(&entry);
        let admitted = reserve(&self.queued_bytes, size, self.max_bytes);
        if !admitted {
            let dropped = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
            if dropped.is_power_of_two() {
                tracing::warn!(
                    "Journal is {} bytes behind; {} entries dropped so far",
                    self.queued_bytes.load(Ordering::Relaxed),
                    dropped
                );
            }
            return;
        }
        if self.tx.send((entry, size)).is_err() {
            self.queued_bytes.fetch_sub(size, Ordering::AcqRel);
        }
    }

    /// Entries dropped because the queue was full.
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    fn start(&self) {
        let Some(mut rx) = self.rx.lock().take() else {
            return;
        };
        let journal = Arc::clone(&self.journal);
        let queued_bytes = Arc::clone(&self.queued_bytes);
        tokio::spawn(async move {
            while let Some((entry, size)) = rx.recv().await {
                if let Err(e) = journal.append(entry).await {
                    tracing::warn!("Journal append failed: {}", e);
                }
                queued_bytes.fetch_sub(size, Ordering::AcqRel);
            }
        });
    }
}

/// Roughly the memory an entry holds: its address and author, its value's
/// strings and bytes, and a fixed amount for the rest.
pub(crate) fn entry_bytes(entry: &JournalEntry) -> usize {
    64 + entry.address.len() + entry.author.len() + entry.value.approx_bytes()
}

/// Add `size` to `queued` if the total stays within `max`. A compare-exchange
/// loop: `fetch_update` is deprecated in current Rust and its replacement is
/// newer than the MSRV.
fn reserve(queued: &AtomicUsize, size: usize, max: usize) -> bool {
    let mut current = queued.load(Ordering::Acquire);
    loop {
        if current + size > max {
            return false;
        }
        match queued.compare_exchange_weak(
            current,
            current + size,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}
