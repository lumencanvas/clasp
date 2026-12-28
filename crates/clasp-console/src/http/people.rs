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
    let new_role = body.role.as_deref().map(role).transpose()?;
    let rename = body.rename.map(|n| n.trim().to_string());
    let change = PersonChange {
        role: new_role,
        rename: rename.clone(),
        password: body.password,
        locked: body.locked,
        namespaces: body.namespaces,
    };
    let (shared, by, was) = (state.clone(), caller.user.name.clone(), name.clone());
    blocking(move || shared.accounts.change(&by, &was, change)).await??;
    let now = rename
        .filter(|n| *n != name)
        .unwrap_or_else(|| name.clone());
    if now != name {
        let (shared, was, now) = (state.clone(), name.clone(), now.clone());
        blocking(move || shared.api_keys.rename_maker(&was, &now))
            .await?
            .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    }
    // Only an admin makes keys, and a key keeps the role it was made with:
    // once its maker is no longer an admin, their keys go, or one made the
    // day before would keep the power they lost.
    if new_role.is_some_and(|r| r != Role::Admin) {
        revoke_keys_of(&state, &caller, &now).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke_keys_of(state: &Shared, caller: &Caller, name: &str) -> Result<(), ApiError> {
    let (shared, name) = (state.clone(), name.to_string());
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
    Ok(())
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
    revoke_keys_of(&state, &caller, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}
