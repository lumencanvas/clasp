//! App rules: the host's app config, a write tried against it, and a new
//! one for the host's next start.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{blocking, ApiError, ApiResult, Shared};
use crate::actions::Action;
use crate::app_host::{AppView, HostAppConfig, TriedWrite};

/// The longest app config the page may send.
const LONGEST: usize = 1 << 20;

fn host(state: &Shared) -> Option<Arc<dyn HostAppConfig>> {
    state.app.read().unwrap().clone()
}

fn unavailable() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::NOT_FOUND,
        "This server does not offer its app config to the console.",
    )
}

#[derive(Serialize)]
pub(crate) struct AppBody {
    /// The host offers its app config here.
    available: bool,
    #[serde(flatten)]
    view: AppView,
}

pub(crate) async fn view(State(state): State<Shared>, _: Caller) -> ApiResult<AppBody> {
    let Some(app) = host(&state) else {
        return Ok(Json(AppBody {
            available: false,
            view: AppView::default(),
        }));
    };
    let view = blocking(move || app.view()).await?;
    Ok(Json(AppBody {
        available: true,
        view,
    }))
}

#[derive(Deserialize)]
pub(crate) struct TryBody {
    /// The user writing, as their token names them. Empty or missing: a
    /// token that names nobody.
    #[serde(default)]
    user: Option<String>,
    address: String,
    value: serde_json::Value,
}

/// Put a write to the app's write rules for someone, without writing.
pub(crate) async fn try_write(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<TryBody>,
) -> ApiResult<TriedWrite> {
    caller.may(Action::Tap)?;
    caller.may_address(&body.address)?;
    clasp_core::Address::parse(&body.address)
        .map_err(|e| ApiError::bad(format!("{} is not an address: {e}", body.address)))?;
    let app = host(&state).ok_or_else(unavailable)?;
    let user = body
        .user
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty());
    if user.as_deref().is_some_and(|u| u.len() > 200) {
        return Err(ApiError::bad("A user id has at most 200 characters."));
    }
    let tried = blocking(move || app.try_write(user.as_deref(), &body.address, body.value)).await?;
    Ok(Json(tried))
}

#[derive(Deserialize)]
pub(crate) struct TextBody {
    text: String,
}

#[derive(Serialize)]
pub(crate) struct Checked {
    ok: bool,
    /// Why the host could not use it.
    problem: Option<String>,
    warnings: Vec<String>,
}

fn sized(text: &str) -> Result<(), ApiError> {
    if text.len() > LONGEST {
        return Err(ApiError::bad("An app config is at most 1 MB."));
    }
    Ok(())
}

pub(crate) async fn check(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<TextBody>,
) -> ApiResult<Checked> {
    caller.may(Action::Configure)?;
    sized(&body.text)?;
    let app = host(&state).ok_or_else(unavailable)?;
    Ok(Json(
        match blocking(move || app.check(&body.text)).await? {
            Ok(warnings) => Checked {
                ok: true,
                problem: None,
                warnings,
            },
            Err(problem) => Checked {
                ok: false,
                problem: Some(problem),
                warnings: Vec::new(),
            },
        },
    ))
}

#[derive(Serialize)]
pub(crate) struct Saved {
    /// The host uses it from its next start.
    restart_needed: bool,
    warnings: Vec<String>,
}

pub(crate) async fn save(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<TextBody>,
) -> ApiResult<Saved> {
    caller.may(Action::Configure)?;
    sized(&body.text)?;
    let app = host(&state).ok_or_else(unavailable)?;
    let detail = counted(&body.text);
    let text = body.text;
    let (file, warnings) = blocking(move || -> Result<_, String> {
        let warnings = app.check(&text)?;
        app.save(&text)?;
        Ok((app.view().file, warnings))
    })
    .await?
    .map_err(ApiError::bad)?;
    state.accounts.audit.record(
        &caller.user.name,
        "change-app-config",
        file.as_deref().unwrap_or("app config"),
        Some(detail),
        Some(caller.ip.to_string()),
    );
    Ok(Json(Saved {
        restart_needed: true,
        warnings,
    }))
}

/// What an app config holds, counted, for the audit log.
fn counted(text: &str) -> String {
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let count = |key: &str| {
        parsed
            .get(key)
            .and_then(|v| v.as_array())
            .map_or(0, Vec::len)
    };
    format!(
        "{} scopes, {} write rules, {} redactions, {} visibility rules; used from the next start",
        count("scopes"),
        count("write_rules"),
        count("snapshot_transforms"),
        count("snapshot_visibility")
    )
}
