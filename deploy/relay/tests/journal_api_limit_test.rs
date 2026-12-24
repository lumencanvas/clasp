//! The admin journal API returns at most `MAX_ENTRIES` entries a request.

#![cfg(feature = "journal")]

use axum::body::Body;
use axum::http::Request;
use clasp_core::security::{CpskValidator, Scope, TokenInfo};
use clasp_core::Value;
use clasp_journal::entry::JournalEntry;
use clasp_journal::{Journal, SqliteJournal};
use clasp_relay::journal_api::{journal_router, JournalApiState, MAX_ENTRIES};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;

async fn entries_returned(app: &axum::Router, token: &str, uri: &str) -> usize {
    let request = Request::builder()
        .uri(uri)
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    json.as_array().expect("an array of entries").len()
}

#[tokio::test]
async fn query_and_since_return_at_most_the_maximum() {
    let journal = Arc::new(SqliteJournal::in_memory().unwrap());
    for i in 0..MAX_ENTRIES as i64 + 50 {
        journal
            .append(JournalEntry::from_set(
                format!("/p/{i}"),
                Value::Int(i),
                1,
                "author".to_string(),
                i as u64,
            ))
            .await
            .unwrap();
    }
    let validator = Arc::new(CpskValidator::new());
    let token = CpskValidator::generate_token();
    validator.register(
        token.clone(),
        TokenInfo::new(token.clone(), vec![Scope::parse("admin:/**").unwrap()]),
    );
    let app = journal_router(Arc::new(JournalApiState { journal, validator }));

    let max = MAX_ENTRIES as usize;
    assert_eq!(
        entries_returned(&app, &token, "/api/journal/query").await,
        max
    );
    let huge = format!("/api/journal/query?limit={}", u32::MAX);
    assert_eq!(entries_returned(&app, &token, &huge).await, max);
    assert_eq!(
        entries_returned(&app, &token, "/api/journal/since?seq=0").await,
        max
    );
    assert_eq!(
        entries_returned(&app, &token, "/api/journal/query?limit=7").await,
        7
    );
}
