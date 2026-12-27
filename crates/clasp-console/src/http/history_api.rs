//! Replay and history: what the host remembers of past writes. Seeing it
//! shows every value written, as the signal tap does, so it asks for the
//! same permission. Putting old values back is an ordinary set, made and
//! audited through the params route.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;

use super::guard::Caller;
use super::{ApiError, ApiResult, Shared};
use crate::actions::Action;
use crate::history_host::{
    HistoryFacts, HistoryPage, HistoryQuery, HostHistory, StateAt, MOST_FOUND,
};

fn host(state: &Shared) -> Result<Arc<dyn HostHistory>, ApiError> {
    state.record.read().unwrap().clone().ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "This relay keeps no record of writes: start it with --journal <file> or --journal-memory.",
        )
    })
}

pub(crate) async fn facts(State(state): State<Shared>, caller: Caller) -> ApiResult<HistoryFacts> {
    caller.may(Action::Tap)?;
    host(&state)?.facts().await.map(Json).map_err(ApiError::bad)
}

#[derive(Deserialize)]
pub(crate) struct SearchQuery {
    pattern: Option<String>,
    from: Option<u64>,
    to: Option<u64>,
    writer: Option<String>,
    /// Comma separated, such as `param,event`.
    kinds: Option<String>,
    limit: Option<usize>,
}

pub(crate) async fn search(
    State(state): State<Shared>,
    caller: Caller,
    Query(q): Query<SearchQuery>,
) -> ApiResult<HistoryPage> {
    caller.may(Action::Tap)?;
    let pattern = q
        .pattern
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| "/**".into());
    if !pattern.starts_with('/') {
        return Err(ApiError::bad(
            "A pattern starts with /, such as /lights/**.",
        ));
    }
    let pattern = caller.one_within(&pattern)?;
    let query = HistoryQuery {
        pattern,
        from: q.from,
        to: q.to,
        writer: q.writer.filter(|w| !w.trim().is_empty()),
        kinds: q
            .kinds
            .map(|k| {
                k.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        limit: q.limit.unwrap_or(200).clamp(1, MOST_FOUND),
    };
    host(&state)?
        .search(query)
        .await
        .map(Json)
        .map_err(ApiError::bad)
}

#[derive(Deserialize)]
pub(crate) struct AtQuery {
    pattern: String,
    at: u64,
}

pub(crate) async fn state_at(
    State(state): State<Shared>,
    caller: Caller,
    Query(q): Query<AtQuery>,
) -> ApiResult<StateAt> {
    caller.may(Action::Tap)?;
    if !q.pattern.starts_with('/') {
        return Err(ApiError::bad(
            "A pattern starts with /, such as /lights/**.",
        ));
    }
    let pattern = caller.one_within(&q.pattern)?;
    host(&state)?
        .state_at(pattern, q.at)
        .await
        .map(Json)
        .map_err(ApiError::bad)
}
