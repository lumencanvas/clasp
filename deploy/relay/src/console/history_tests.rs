use super::*;
use clasp_core::Value;
use clasp_journal::MemoryJournal;

/// A journal with `n` writes to /lights/{i % 3}, one a second from t = 1 s,
/// writer `desk`, and an event at every tenth.
async fn record(n: u64) -> Arc<dyn Journal> {
    let journal = Arc::new(MemoryJournal::new(10_000));
    for i in 1..=n {
        let at = i * 1_000_000;
        let address = format!("/lights/{}", i % 3);
        journal
            .append(JournalEntry::from_set(
                address,
                Value::Int(i as i64),
                i,
                "desk".into(),
                at,
            ))
            .await
            .unwrap();
        if i % 10 == 0 {
            journal
                .append(JournalEntry::from_publish(
                    "/cue/go".into(),
                    SignalType::Event,
                    Value::Null,
                    "operator".into(),
                    at,
                ))
                .await
                .unwrap();
        }
    }
    journal
}

fn query(pattern: &str) -> HistoryQuery {
    HistoryQuery {
        pattern: pattern.into(),
        limit: 500,
        ..HistoryQuery::default()
    }
}

#[tokio::test]
async fn a_search_finds_the_newest_first_across_chunks() {
    // More entries than one chunk, so the read crosses chunks.
    let journal = record(5_000).await;
    let page = search(
        Arc::clone(&journal),
        HistoryQuery {
            limit: 3,
            ..query("/lights/**")
        },
    )
    .await
    .unwrap();
    let values: Vec<_> = page.entries.iter().map(|e| e.value.clone()).collect();
    assert_eq!(
        values,
        [
            serde_json::json!(5000),
            serde_json::json!(4999),
            serde_json::json!(4998)
        ]
    );
    assert!(page.complete);

    // Kinds, writers and a time range.
    let events = search(
        Arc::clone(&journal),
        HistoryQuery {
            kinds: vec!["event".into()],
            writer: Some("OPER".into()),
            from: Some(4_950_000),
            ..query("/**")
        },
    )
    .await
    .unwrap();
    assert!(events
        .entries
        .iter()
        .all(|e| e.kind == "event" && e.address == "/cue/go"));
    assert_eq!(events.entries.len(), 6, "events at 4950..5000 s");
    assert!(events.complete);

    let older = search(
        Arc::clone(&journal),
        HistoryQuery {
            to: Some(10_000),
            ..query("/lights/1")
        },
    )
    .await
    .unwrap();
    assert_eq!(older.entries[0].value, serde_json::json!(10));
    assert_eq!(older.entries[0].at, 10_000);
}

#[tokio::test]
async fn the_state_at_a_moment_is_each_address_last_write_before_it() {
    let journal = record(5_000).await;
    let then = state_at(Arc::clone(&journal), "/lights/**".into(), 100_000)
        .await
        .unwrap();
    let got: Vec<_> = then
        .values
        .iter()
        .map(|e| (e.address.as_str(), e.value.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("/lights/0", serde_json::json!(99)),
            ("/lights/1", serde_json::json!(100)),
            ("/lights/2", serde_json::json!(98)),
        ]
    );
    assert!(then.complete);
    // Events are not state.
    let cues = state_at(journal, "/cue/**".into(), 100_000).await.unwrap();
    assert!(cues.values.is_empty());
}

#[tokio::test]
async fn an_empty_record_answers_complete() {
    let journal: Arc<dyn Journal> = Arc::new(MemoryJournal::new(10));
    let page = search(journal, query("/**")).await.unwrap();
    assert!(page.entries.is_empty() && page.complete && page.scanned == 0);
}

#[tokio::test]
async fn a_trimmed_record_stops_at_its_oldest_entry() {
    // Keeps 1000 of 5000 writes, so the oldest seq is 4001.
    let journal: Arc<dyn Journal> = Arc::new(MemoryJournal::new(1_000));
    for i in 1..=5_000u64 {
        let e = JournalEntry::from_set(
            "/a".into(),
            Value::Int(i as i64),
            i,
            "desk".into(),
            i * 1_000_000,
        );
        journal.append(e).await.unwrap();
    }
    let page = search(
        Arc::clone(&journal),
        HistoryQuery {
            pattern: "/nothing".into(),
            limit: 10,
            ..HistoryQuery::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page.scanned, 1_000, "each kept entry read once");
    assert!(page.complete);
    let then = state_at(journal, "/a".into(), 10_000).await.unwrap();
    assert!(
        then.values.is_empty(),
        "written before the record kept anything"
    );
    assert_eq!(then.scanned, 1_000);
}
