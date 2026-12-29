//! One address in detail, and the patterns clients hold: for the Address
//! space page.

use axum::extract::{Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::router_api::admin_error;
use super::{ApiResult, Shared};

/// The most names one list carries.
const NAMED: usize = 50;

#[derive(Deserialize)]
pub(crate) struct WhoQuery {
    address: String,
}

#[derive(Serialize)]
pub(crate) struct Named {
    id: String,
    name: String,
}

#[derive(Serialize)]
pub(crate) struct ListenerBody {
    id: String,
    name: String,
    pattern: String,
}

#[derive(Serialize)]
pub(crate) struct WhoBody {
    listeners: Vec<ListenerBody>,
    listeners_total: usize,
    /// Any client may write: the router checks no tokens.
    open: bool,
    writers: Vec<Named>,
    writers_total: usize,
    rules: Vec<Named>,
}

pub(crate) async fn who(
    State(state): State<Shared>,
    caller: Caller,
    Query(query): Query<WhoQuery>,
) -> ApiResult<WhoBody> {
    caller.may_address(&query.address)?;
    let (listeners, listeners_total) = state
        .router
        .listeners(&query.address, NAMED)
        .map_err(admin_error)?;
    let writers = state
        .router
        .writers(&query.address, NAMED)
        .map_err(admin_error)?;
    let named = |list: Vec<(String, String)>| {
        list.into_iter()
            .map(|(id, name)| Named { id, name })
            .collect()
    };
    Ok(Json(WhoBody {
        listeners: listeners
            .into_iter()
            .map(|l| ListenerBody {
                id: l.session,
                name: l.name,
                pattern: l.pattern,
            })
            .collect(),
        listeners_total,
        open: writers.open,
        writers: named(writers.sessions),
        writers_total: writers.total,
        rules: named(writers.rules),
    }))
}

#[derive(Serialize)]
pub(crate) struct PatternBody {
    pattern: String,
    holders: usize,
}

#[derive(Serialize)]
pub(crate) struct PatternsBody {
    patterns: Vec<PatternBody>,
    total: usize,
}

pub(crate) async fn patterns(
    State(state): State<Shared>,
    caller: Caller,
) -> ApiResult<PatternsBody> {
    let (list, total) = state.router.patterns(500);
    Ok(Json(PatternsBody {
        patterns: list
            .into_iter()
            // A developer sees the patterns inside their namespaces.
            .filter(|p| caller.may_pattern(&p.pattern).is_ok())
            .map(|p| PatternBody {
                pattern: p.pattern,
                holders: p.holders,
            })
            .collect(),
        total,
    }))
}

#[derive(Deserialize)]
pub(crate) struct CheckQuery {
    session: String,
    /// `read`, `set` or `publish`.
    action: String,
    address: String,
    /// For a set or publish: the value, as JSON, to put to the write rules.
    #[serde(default)]
    value: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct RulesVerdict {
    passed: bool,
    /// Why the write rules refuse it.
    reason: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct CheckBody {
    allowed: bool,
    scope: Option<String>,
    open: bool,
    /// The application's write rules on the value, when one was given and
    /// the relay has write rules.
    write_rules: Option<RulesVerdict>,
}

/// May this connected client read or write that address? Nothing is sent.
pub(crate) async fn check(
    State(state): State<Shared>,
    caller: Caller,
    Query(query): Query<CheckQuery>,
) -> ApiResult<CheckBody> {
    caller.may_address(&query.address)?;
    use clasp_router::CheckAction;
    let action = match query.action.as_str() {
        "read" => CheckAction::Read,
        "set" => CheckAction::Set,
        "publish" => CheckAction::Publish,
        _ => return Err(super::ApiError::bad("The action is read, set or publish.")),
    };
    let value = match query.value.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(text) => Some(clasp_core::Value::from(
            serde_json::from_str::<serde_json::Value>(text)
                .map_err(|e| super::ApiError::bad(format!("The value is not JSON: {e}")))?,
        )),
    };
    let answer = state
        .router
        .check_as(&query.session, action, &query.address, value.as_ref())
        .map_err(admin_error)?
        .ok_or_else(|| {
            super::ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "That client is not connected.",
            )
        })?;
    Ok(Json(CheckBody {
        allowed: answer.allowed,
        scope: answer.scope,
        open: answer.open,
        write_rules: answer.write_rules.map(|verdict| RulesVerdict {
            passed: verdict.is_ok(),
            reason: verdict.err(),
        }),
    }))
}
