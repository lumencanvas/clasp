//! Settings: everyone signed in sees them; an admin changes them, which
//! restarts the host on the new settings. People stay signed in across the
//! restart, and every change is audited (secret values by name only).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{blocking, ApiError, ApiResult, Shared};
use crate::actions::Action;
use crate::config_host::{Change, Changes, Checked, HostConfig, Outcome};

/// How long a change that could cut people off has to be kept.
pub(crate) const KEEP_WITHIN: Duration = Duration::from_secs(120);
/// Sign-ins carried across a restart, in the data folder.
pub(crate) const CARRY: &str = "signins.carry";
const MOST_CHANGES: usize = 200;

#[derive(Serialize)]
pub(crate) struct ConfigBody {
    /// The console may change this host's settings.
    editable: bool,
    /// How long a change must be kept within, when it must be, in seconds.
    keep_within: u64,
    view: Option<serde_json::Value>,
}

#[derive(Deserialize)]
pub(crate) struct ChangesBody {
    changes: Changes,
    /// Make the change go back unless kept, even when it is not risky.
    #[serde(default)]
    keep: bool,
}

#[derive(Serialize)]
pub(crate) struct Applied {
    /// Seconds the change has to be kept within once the host runs on it,
    /// if it must be.
    keep_within: Option<u64>,
    #[serde(flatten)]
    outcome: Outcome,
}

fn host(state: &Shared) -> Result<Arc<dyn HostConfig>, ApiError> {
    state.config_host.read().unwrap().clone().ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "This host's settings are set where it is started: the console shows them but \
             cannot change them.",
        )
    })
}

fn limit(changes: &Changes) -> Result<(), ApiError> {
    if changes.len() > MOST_CHANGES {
        return Err(ApiError::bad(format!(
            "At most {MOST_CHANGES} settings change at once."
        )));
    }
    if changes.keys().any(|flag| flag.len() > 80) {
        return Err(ApiError::bad("A setting is named by its flag."));
    }
    Ok(())
}

/// The change in a line for the audit log, with secret values left out.
fn summary(changes: &Changes, checked: &Checked) -> String {
    let mut parts: Vec<String> = changes
        .iter()
        .map(|(flag, change)| match change {
            Change::Reset => format!("{flag} back to the command line"),
            Change::Set(_) if checked.secret.contains(flag) => format!("{flag} (secret)"),
            Change::Set(value) => format!("{flag}={value}"),
        })
        .collect();
    parts.sort();
    let line = parts.join(", ");
    line.chars().take(400).collect()
}

/// Keep the sign-ins for the next start, before the host restarts.
async fn carry(state: &Shared) -> Result<(), ApiError> {
    let path = state.config.data_dir.join(CARRY);
    let held = state.clone();
    blocking(move || held.accounts.signins.carry(&path))
        .await?
        .map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Could not keep the sign-ins for the restart: {e}"),
            )
        })
}

async fn uncarry(state: &Shared) {
    let path = state.config.data_dir.join(CARRY);
    let _ = blocking(move || std::fs::remove_file(path)).await;
}

fn audit(state: &Shared, caller: &Caller, action: &str, detail: Option<String>) {
    state.accounts.audit.record(
        &caller.user.name,
        action,
        "settings",
        detail,
        Some(caller.ip.to_string()),
    );
}

pub(crate) async fn view(State(state): State<Shared>, _: Caller) -> ApiResult<ConfigBody> {
    let host = state.config_host.read().unwrap().clone();
    let view = match host {
        Some(host) => Some(blocking(move || host.view()).await?),
        None => None,
    };
    Ok(Json(ConfigBody {
        editable: view.is_some(),
        keep_within: KEEP_WITHIN.as_secs(),
        view,
    }))
}

pub(crate) async fn check(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<ChangesBody>,
) -> ApiResult<Checked> {
    caller.may(Action::Configure)?;
    limit(&body.changes)?;
    let host = host(&state)?;
    Ok(Json(blocking(move || host.check(&body.changes)).await?))
}

pub(crate) async fn apply(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<ChangesBody>,
) -> Result<(StatusCode, Json<Applied>), ApiError> {
    caller.may(Action::Configure)?;
    limit(&body.changes)?;
    if body.changes.is_empty() {
        return Err(ApiError::bad("Nothing to change."));
    }
    let host = host(&state)?;
    let changes = Arc::new(body.changes);
    let checked = {
        let (host, changes) = (host.clone(), changes.clone());
        blocking(move || host.check(&changes)).await?
    };
    if !checked.errors.is_empty() {
        return Err(ApiError::bad(checked.errors.join(" ")));
    }
    let keep_within = (body.keep || !checked.risky.is_empty()).then_some(KEEP_WITHIN);
    carry(&state).await?;
    let by = caller.user.name.clone();
    let applied = {
        let changes = changes.clone();
        blocking(move || host.apply(&changes, &by, keep_within)).await?
    };
    let outcome = match applied {
        Ok(outcome) => outcome,
        Err(e) => {
            uncarry(&state).await;
            return Err(ApiError::bad(e));
        }
    };
    if !outcome.restarting {
        uncarry(&state).await;
    }
    audit(
        &state,
        &caller,
        "change-settings",
        Some(summary(&changes, &checked)),
    );
    Ok((
        StatusCode::ACCEPTED,
        Json(Applied {
            keep_within: keep_within.map(|d| d.as_secs()),
            outcome,
        }),
    ))
}

pub(crate) async fn keep(
    State(state): State<Shared>,
    caller: Caller,
) -> Result<StatusCode, ApiError> {
    caller.may(Action::Configure)?;
    let host = host(&state)?;
    let by = caller.user.name.clone();
    blocking(move || host.keep(&by))
        .await?
        .map_err(ApiError::bad)?;
    audit(&state, &caller, "keep-settings", None);
    Ok(StatusCode::NO_CONTENT)
}

/// Drop the change being tried, or restart: either may restart the host.
async fn restarting(
    state: Shared,
    caller: Caller,
    action: &'static str,
    run: impl FnOnce(&dyn HostConfig, &str) -> Result<Outcome, String> + Send + 'static,
) -> Result<(StatusCode, Json<Outcome>), ApiError> {
    caller.may(Action::Configure)?;
    let host = host(&state)?;
    carry(&state).await?;
    let by = caller.user.name.clone();
    let outcome = match blocking(move || run(host.as_ref(), &by)).await? {
        Ok(outcome) => outcome,
        Err(e) => {
            uncarry(&state).await;
            return Err(ApiError::bad(e));
        }
    };
    if !outcome.restarting {
        uncarry(&state).await;
    }
    audit(&state, &caller, action, None);
    Ok((StatusCode::ACCEPTED, Json(outcome)))
}

pub(crate) async fn undo(
    State(state): State<Shared>,
    caller: Caller,
) -> Result<(StatusCode, Json<Outcome>), ApiError> {
    restarting(state, caller, "undo-settings", |host, by| host.undo(by)).await
}

pub(crate) async fn restart(
    State(state): State<Shared>,
    caller: Caller,
) -> Result<(StatusCode, Json<Outcome>), ApiError> {
    restarting(state, caller, "restart", |host, by| host.restart(by)).await
}
