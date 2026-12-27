//! Replay and history through the real routes, with a host that answers
//! from memory and keeps the last query it was asked.

use std::sync::{Arc, Mutex};

use super::*;
use crate::history_host::{
    Answer, HistoryEntry, HistoryFacts, HistoryPage, HistoryQuery, HostHistory, StateAt,
};

#[derive(Default)]
struct Record {
    asked: Mutex<Option<HistoryQuery>>,
}

fn entry(address: &str, value: Json) -> HistoryEntry {
    HistoryEntry {
        seq: 7,
        at: 1_000,
        writer: "desk".into(),
        address: address.into(),
        kind: "param".into(),
        value,
        revision: Some(3),
    }
}

impl HostHistory for Record {
    fn facts(&self) -> Answer<HistoryFacts> {
        Box::pin(async {
            Ok(HistoryFacts {
                backend: "memory".into(),
                entries: 1,
                oldest: Some(1_000),
                newest: Some(1_000),
                keeps: None,
            })
        })
    }

    fn search(&self, query: HistoryQuery) -> Answer<HistoryPage> {
        *self.asked.lock().unwrap() = Some(query);
        Box::pin(async {
            Ok(HistoryPage {
                entries: vec![entry("/a", json!(1))],
                scanned: 1,
                complete: true,
                reached: Some(1_000),
            })
        })
    }

    fn state_at(&self, pattern: String, at: u64) -> Answer<StateAt> {
        Box::pin(async move {
            Ok(StateAt {
                at,
                values: vec![entry(&pattern.replace("/**", "/x"), json!(0.5))],
                scanned: 1,
                complete: true,
                reached: Some(1_000),
            })
        })
    }
}

#[tokio::test]
async fn history_is_searched_through_the_host() {
    let rig = rig("history");
    let admin = rig.admin().await;
    let none = rig.call("GET", "/api/history", Some(&admin), None).await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);
    assert!(none.body["error"].as_str().unwrap().contains("--journal"));

    let record = Arc::new(Record::default());
    rig.console.use_history(record.clone());
    let facts = rig.call("GET", "/api/history", Some(&admin), None).await;
    assert_eq!(facts.body["backend"], "memory");

    let found = rig
        .call(
            "GET",
            "/api/history/search?writer=desk&kinds=param,%20event&limit=9999&from=5",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    assert_eq!(found.body["entries"][0]["address"], "/a");
    let asked = record.asked.lock().unwrap().clone().unwrap();
    assert_eq!(asked.pattern, "/**");
    assert_eq!(asked.kinds, ["param", "event"]);
    assert_eq!(asked.limit, crate::history_host::MOST_FOUND);
    assert_eq!(asked.from, Some(5));
    assert_eq!(asked.writer.as_deref(), Some("desk"));

    let bad = rig
        .call(
            "GET",
            "/api/history/search?pattern=lights",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);

    let then = rig
        .call(
            "GET",
            "/api/history/at?pattern=/stage/**&at=1500",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(then.body["at"], 1500);
    assert_eq!(then.body["values"][0]["address"], "/stage/x");
}
