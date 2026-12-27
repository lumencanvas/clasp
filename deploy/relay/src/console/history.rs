//! The console's Replay and history page on the relay's journal. The
//! journal answers oldest first; the page wants the newest, so the record
//! is read backwards in chunks, at most `MOST_READ` entries a question.

use std::collections::HashSet;
use std::sync::Arc;

use clasp_console::{
    Answer, HistoryEntry, HistoryFacts, HistoryPage, HistoryQuery, HostHistory, StateAt,
};
use clasp_core::address::glob_match;
use clasp_core::SignalType;
use clasp_journal::{Journal, JournalEntry};

use crate::config::RelayConfig;

const CHUNK: u32 = 2_000;
const MOST_READ: u64 = 200_000;
const MOST_ADDRESSES: usize = 2_000;

pub(crate) struct Record {
    journal: Arc<dyn Journal>,
    backend: String,
    keeps: Option<String>,
}

impl Record {
    pub(crate) fn new(journal: Arc<dyn Journal>, config: &RelayConfig) -> Self {
        let backend = if config.journal_memory {
            "memory, gone at a restart".to_string()
        } else if config.journal_backend == "defra" {
            "DefraDB".to_string()
        } else {
            match &config.journal {
                Some(path) => format!("SQLite at {}", path.display()),
                None => "SQLite".to_string(),
            }
        };
        let keeps = if config.journal_backend == "defra" {
            None
        } else {
            config
                .journal_retention
                .keep(config.journal_memory)
                .map(|n| format!("the newest {n} entries"))
        };
        Self {
            journal,
            backend,
            keeps,
        }
    }
}

fn kind(t: SignalType) -> &'static str {
    match t {
        SignalType::Param => "param",
        SignalType::Event => "event",
        SignalType::Stream => "stream",
        SignalType::Gesture => "gesture",
        SignalType::Timeline => "timeline",
    }
}

fn shown(e: &JournalEntry) -> HistoryEntry {
    HistoryEntry {
        seq: e.seq,
        at: e.timestamp / 1000,
        writer: e.author.clone(),
        address: e.address.clone(),
        kind: kind(e.signal_type).to_string(),
        value: serde_json::to_value(&e.value).unwrap_or(serde_json::Value::Null),
        revision: e.revision,
    }
}

/// Go on reading, or stop: the answer is complete.
enum Step {
    More,
    Done,
}

/// How far a read back went.
struct Read {
    entries: u64,
    complete: bool,
    /// When the oldest entry read was written, in milliseconds.
    reached: Option<u64>,
}

/// Read the journal newest first, handing each entry to `look`, until it
/// says done, the start of the record, or `MOST_READ` entries.
async fn back(
    journal: &dyn Journal,
    mut look: impl FnMut(&JournalEntry) -> Step,
) -> Result<Read, String> {
    let err = |e: clasp_journal::JournalError| e.to_string();
    // A trimmed record starts past seq 1: below its oldest entry, `since`
    // would keep answering with that same oldest chunk.
    let Some(oldest) = journal
        .since(0, Some(1))
        .await
        .map_err(err)?
        .first()
        .map(|e| e.seq)
    else {
        return Ok(Read {
            entries: 0,
            complete: true,
            reached: None,
        });
    };
    let mut reached = None;
    let mut hi = journal.latest_seq().await.map_err(err)?;
    let mut read = 0u64;
    while hi >= oldest {
        if read >= MOST_READ {
            return Ok(Read {
                entries: read,
                complete: false,
                reached,
            });
        }
        let lo = hi.saturating_sub(u64::from(CHUNK));
        let chunk = journal.since(lo, Some(CHUNK)).await.map_err(err)?;
        for e in chunk.iter().rev().filter(|e| e.seq <= hi) {
            read += 1;
            reached = Some(e.timestamp / 1000);
            if let Step::Done = look(e) {
                return Ok(Read {
                    entries: read,
                    complete: true,
                    reached,
                });
            }
        }
        hi = lo;
    }
    Ok(Read {
        entries: read,
        complete: true,
        reached,
    })
}

async fn search(journal: Arc<dyn Journal>, q: HistoryQuery) -> Result<HistoryPage, String> {
    let writer = q.writer.map(|w| w.to_lowercase());
    let mut entries = Vec::new();
    let read = back(journal.as_ref(), |e| {
        let at = e.timestamp / 1000;
        if q.from.is_some_and(|from| at < from) {
            return Step::Done;
        }
        let fits = q.to.is_none_or(|to| at <= to)
            && (q.kinds.is_empty() || q.kinds.iter().any(|k| k == kind(e.signal_type)))
            && writer
                .as_ref()
                .is_none_or(|w| e.author.to_lowercase().contains(w))
            && glob_match(&q.pattern, &e.address);
        if fits {
            entries.push(shown(e));
            if entries.len() >= q.limit {
                return Step::Done;
            }
        }
        Step::More
    })
    .await?;
    Ok(HistoryPage {
        entries,
        scanned: read.entries,
        complete: read.complete,
        reached: read.reached,
    })
}

async fn state_at(journal: Arc<dyn Journal>, pattern: String, at: u64) -> Result<StateAt, String> {
    let mut seen = HashSet::new();
    let mut values = Vec::new();
    let read = back(journal.as_ref(), |e| {
        if e.timestamp / 1000 > at
            || e.signal_type != SignalType::Param
            || !glob_match(&pattern, &e.address)
        {
            return Step::More;
        }
        if seen.insert(e.address.clone()) {
            values.push(shown(e));
            if values.len() >= MOST_ADDRESSES {
                return Step::Done;
            }
        }
        Step::More
    })
    .await?;
    values.sort_by(|a, b| a.address.cmp(&b.address));
    Ok(StateAt {
        at,
        values,
        scanned: read.entries,
        complete: read.complete,
        reached: read.reached,
    })
}

impl HostHistory for Record {
    fn facts(&self) -> Answer<HistoryFacts> {
        let journal = Arc::clone(&self.journal);
        let backend = self.backend.clone();
        let keeps = self.keeps.clone();
        Box::pin(async move {
            let err = |e: clasp_journal::JournalError| e.to_string();
            let entries = journal.len().await.map_err(err)? as u64;
            let latest = journal.latest_seq().await.map_err(err)?;
            let oldest = journal.since(0, Some(1)).await.map_err(err)?;
            let newest = journal
                .since(latest.saturating_sub(1), Some(1))
                .await
                .map_err(err)?;
            Ok(HistoryFacts {
                backend,
                entries,
                oldest: oldest.first().map(|e| e.timestamp / 1000),
                newest: newest.first().map(|e| e.timestamp / 1000),
                keeps,
            })
        })
    }

    fn search(&self, query: HistoryQuery) -> Answer<HistoryPage> {
        Box::pin(search(Arc::clone(&self.journal), query))
    }

    fn state_at(&self, pattern: String, at: u64) -> Answer<StateAt> {
        Box::pin(state_at(Arc::clone(&self.journal), pattern, at))
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
