//! Publishing an event from the console, as an operator testing what
//! listens to an address. Recorded in the audit log like a set.

use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use clasp_core::Value;
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::router_api::admin_error;
use super::{ApiError, ApiResult, Shared};
use crate::actions::Action;

#[derive(Deserialize)]
pub(crate) struct PublishBody {
    address: String,
    #[serde(default)]
    value: serde_json::Value,
}

#[derive(Serialize)]
pub(crate) struct PublishResult {
    /// Sessions on this server it was delivered to.
    reached: usize,
}

pub(crate) async fn publish(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<PublishBody>,
) -> ApiResult<PublishResult> {
    caller.may(Action::Write)?;
    caller.may_address(&body.address)?;
    let shown = body.value.to_string();
    let reached = tokio::time::timeout(
        Duration::from_secs(10),
        state
            .router
            .publish(&body.address, Value::from(body.value), &caller.user.name),
    )
    .await
    .map_err(|_| {
        ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "The router did not answer in time.",
        )
    })?
    .map_err(admin_error)?;
    state.accounts.audit.record(
        &caller.user.name,
        "publish",
        &body.address,
        Some(shown.chars().take(200).collect()),
        Some(caller.ip.to_string()),
    );
    Ok(Json(PublishResult { reached }))
}
