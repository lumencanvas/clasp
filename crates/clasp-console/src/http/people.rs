//! People: admins only.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{blocking, ApiError, ApiResult, Shared};
use crate::accounts::PersonChange;
use crate::actions::Action;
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
    /// A developer's namespaces.
    namespaces: Vec<String>,
}

pub(crate) async fn list(State(state): State<Shared>, caller: Caller) -> ApiResult<Vec<Person>> {
    caller.may(Action::ManagePeople)?;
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
                namespaces: u.namespaces,
            })
            .collect(),
    ))
}

fn role(text: &str) -> Result<Role, ApiError> {
    Role::parse(text)
        .ok_or_else(|| ApiError::bad("The role is viewer, developer, operator or admin."))
}

#[derive(Deserialize)]
pub(crate) struct AddBody {
    name: String,
    role: String,
    password: String,
    /// For a developer: the namespaces they work in.
    #[serde(default)]
    namespaces: Vec<String>,
}

pub(crate) async fn add(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<AddBody>,
) -> Result<StatusCode, ApiError> {
    caller.may(Action::ManagePeople)?;
    caller.person()?;
    let role = role(&body.role)?;
    blocking(move || {
        state.accounts.add_in(
            &caller.user.name,
            body.name.trim(),
            role,
            &body.password,
            &body.namespaces,
        )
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
    namespaces: Option<Vec<String>>,
}

pub(crate) async fn change(
    State(state): State<Shared>,
    caller: Caller,
    Path(name): Path<String>,
    Json(body): Json<ChangeBody>,
) -> Result<StatusCode, ApiError> {
    caller.may(Action::ManagePeople)?;
    caller.person()?;
    let change = PersonChange {
        role: body.role.as_deref().map(role).transpose()?,
        rename: body.rename.map(|n| n.trim().to_string()),
        password: body.password,
        locked: body.locked,
        namespaces: body.namespaces,
    };
    blocking(move || state.accounts.change(&caller.user.name, &name, change)).await??;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn remove(
    State(state): State<Shared>,
    caller: Caller,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    caller.may(Action::ManagePeople)?;
    caller.person()?;
    state.accounts.remove(&caller.user.name, &name)?;
    // The keys they made for scripts go with them.
    let shared = state.clone();
    let gone = blocking(move || shared.api_keys.revoke_made_by(&name)).await?;
    for key in gone {
        state.accounts.audit.record(
            &caller.user.name,
            "revoke-api-key",
            &key.label,
            Some(format!("{}, with {}", key.id, key.created_by)),
            Some(caller.ip.to_string()),
        );
    }
    Ok(StatusCode::NO_CONTENT)
}
