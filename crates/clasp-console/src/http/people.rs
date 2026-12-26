//! People and the audit log: admins only.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{ApiError, ApiResult, Shared};
use crate::accounts::PersonChange;
use crate::audit::AuditEntry;
use crate::users::Role;

#[derive(Serialize)]
pub(crate) struct Person {
    name: String,
    role: &'static str,
    ready: bool,
    must_change: bool,
    locked: bool,
    failed: u32,
    created_at: u64,
    you: bool,
}

pub(crate) async fn list(State(state): State<Shared>, caller: Caller) -> ApiResult<Vec<Person>> {
    caller.require(Role::Admin)?;
    Ok(Json(
        state
            .accounts
            .people()
            .into_iter()
            .map(|u| Person {
                you: u.name == caller.user.name,
                ready: u.hash.is_some(),
                name: u.name,
                role: u.role.as_str(),
                must_change: u.must_change,
                locked: u.locked,
                failed: u.failed,
                created_at: u.created_at,
            })
            .collect(),
    ))
}

fn role(text: &str) -> Result<Role, ApiError> {
    Role::parse(text).ok_or_else(|| ApiError::bad("The role is viewer, operator or admin."))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work).await.map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something failed on the server.",
        )
    })
}

#[derive(Deserialize)]
pub(crate) struct AddBody {
    name: String,
    role: String,
    password: String,
}

pub(crate) async fn add(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<AddBody>,
) -> Result<StatusCode, ApiError> {
    caller.require(Role::Admin)?;
    let role = role(&body.role)?;
    blocking(move || {
        state
            .accounts
            .add(&caller.user.name, body.name.trim(), role, &body.password)
    })
    .await??;
    Ok(StatusCode::CREATED)
}

#[derive(Deserialize)]
pub(crate) struct ChangeBody {
    role: Option<String>,
    rename: Option<String>,
    password: Option<String>,
    locked: Option<bool>,
}

pub(crate) async fn change(
    State(state): State<Shared>,
    caller: Caller,
    Path(name): Path<String>,
    Json(body): Json<ChangeBody>,
) -> Result<StatusCode, ApiError> {
    caller.require(Role::Admin)?;
    let change = PersonChange {
        role: body.role.as_deref().map(role).transpose()?,
        rename: body.rename.map(|n| n.trim().to_string()),
        password: body.password,
        locked: body.locked,
    };
    blocking(move || state.accounts.change(&caller.user.name, &name, change)).await??;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn remove(
    State(state): State<Shared>,
    caller: Caller,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    caller.require(Role::Admin)?;
    state.accounts.remove(&caller.user.name, &name)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(crate) struct AuditQuery {
    #[serde(default = "hundred")]
    limit: usize,
}

fn hundred() -> usize {
    100
}

#[derive(Serialize)]
pub(crate) struct AuditBody {
    entries: Vec<AuditEntry>,
    /// The whole log checks out.
    intact: bool,
    /// Where the chain breaks, if it does: the 1-based entry.
    broken_at: Option<usize>,
}

pub(crate) async fn audit(
    State(state): State<Shared>,
    caller: Caller,
    Query(query): Query<AuditQuery>,
) -> ApiResult<AuditBody> {
    caller.require(Role::Admin)?;
    let limit = query.limit.clamp(1, 1000);
    let body = blocking(move || {
        let audit = state.accounts.audit();
        let check = audit.verify();
        AuditBody {
            entries: audit.recent(limit),
            intact: check.is_ok(),
            broken_at: check.err(),
        }
    })
    .await?;
    Ok(Json(body))
}
