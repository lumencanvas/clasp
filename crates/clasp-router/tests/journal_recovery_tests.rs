//! A router restarted on the same journal gets its params back.
#![cfg(feature = "journal")]

use clasp_core::{SetMessage, Value};
use clasp_journal::{Journal, MemoryJournal};
use clasp_router::RouterState;
use std::sync::Arc;
use std::time::Duration;

fn set(address: &str, value: i64) -> SetMessage {
    SetMessage {
        address: address.to_string(),
        value: Value::Int(value),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    }
}

async fn journaled(journal: &Arc<MemoryJournal>) -> RouterState {
    let mut state = RouterState::new();
    state.set_journal(Arc::clone(journal) as Arc<dyn Journal>);
    state
}

async fn appended(journal: &MemoryJournal, count: usize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while journal.len().await.unwrap() < count {
        assert!(
            tokio::time::Instant::now() < deadline,
            "journal never reached {count} entries"
        );
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn recovery_restores_params_written_after_the_last_snapshot() {
    let journal = Arc::new(MemoryJournal::new(64));
    let writer = "writer".to_string();
    {
        let state = journaled(&journal).await;
        state.apply_set(&set("/a", 1), &writer).unwrap();
        state.apply_set(&set("/a", 2), &writer).unwrap();
        state.apply_set(&set("/b", 7), &writer).unwrap();
        appended(&journal, 3).await;
    }

    let restarted = journaled(&journal).await;
    restarted.recover_from_journal().await.unwrap();
    assert_eq!(restarted.get("/a"), Some(Value::Int(2)));
    assert_eq!(restarted.get("/b"), Some(Value::Int(7)));
}

#[tokio::test]
async fn recovery_applies_entries_newer_than_the_snapshot() {
    let journal = Arc::new(MemoryJournal::new(64));
    let writer = "writer".to_string();
    {
        let state = journaled(&journal).await;
        state.apply_set(&set("/a", 1), &writer).unwrap();
        appended(&journal, 1).await;
        state.save_snapshot().await.unwrap();
        state.apply_set(&set("/a", 2), &writer).unwrap();
        appended(&journal, 2).await;
    }

    let restarted = journaled(&journal).await;
    restarted.recover_from_journal().await.unwrap();
    assert_eq!(restarted.get("/a"), Some(Value::Int(2)));
}

#[tokio::test]
async fn recovery_reads_past_one_page_of_entries() {
    let journal = Arc::new(MemoryJournal::new(4096));
    let writer = "writer".to_string();
    {
        let state = journaled(&journal).await;
        for value in 1..=2500 {
            state.apply_set(&set("/n", value), &writer).unwrap();
            // Appends are spawned; keep them in order.
            appended(&journal, value as usize).await;
        }
    }

    let restarted = journaled(&journal).await;
    restarted.recover_from_journal().await.unwrap();
    assert_eq!(restarted.get("/n"), Some(Value::Int(2500)));
}

#[tokio::test]
async fn compaction_keeps_the_newest_entries_and_recovery_still_restores_all() {
    let journal = Arc::new(MemoryJournal::new(4096));
    let writer = "writer".to_string();
    {
        let state = journaled(&journal).await;
        state.apply_set(&set("/old", 1), &writer).unwrap();
        for value in 1..=100 {
            state.apply_set(&set("/n", value), &writer).unwrap();
        }
        appended(&journal, 101).await;

        assert_eq!(state.compact_journal(500).await.unwrap(), 0);
        let removed = state.compact_journal(10).await.unwrap();
        assert_eq!(removed, 91);
        assert_eq!(journal.len().await.unwrap(), 10);
    }

    let restarted = journaled(&journal).await;
    restarted.recover_from_journal().await.unwrap();
    assert_eq!(restarted.get("/old"), Some(Value::Int(1)));
    assert_eq!(restarted.get("/n"), Some(Value::Int(100)));
}
