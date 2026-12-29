//! Keys for scripts that call the console's API: list, make, revoke.
//! Admins only, and people only: a key cannot make or see keys.

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{blocking, ApiError, ApiResult, Shared};
use crate::actions::Action;
use crate::api_keys::ApiKey;
use crate::files;
use crate::users::Role;

/// The longest a key may last, in days.
const MOST_DAYS: u64 = 3650;

pub(crate) async fn list(State(state): State<Shared>, caller: Caller) -> ApiResult<Vec<ApiKey>> {
    caller.may(Action::ManagePeople)?;
    caller.person()?;
    Ok(Json(state.api_keys.list()))
}

#[derive(Deserialize)]
pub(crate) struct MintBody {
    label: String,
    role: String,
    /// Days until it stops working; none for a key that does not expire.
    days: Option<u64>,
}

#[derive(Serialize)]
pub(crate) struct Minted {
    /// Shown once.
    token: String,
    key: ApiKey,
}

pub(crate) async fn mint(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<MintBody>,
) -> ApiResult<Minted> {
    caller.may(Action::ManagePeople)?;
    caller.person()?;
    // A developer works in namespaces, which a key does not have.
    let role = Role::parse(&body.role)
        .filter(|r| *r != Role::Developer)
        .ok_or_else(|| ApiError::bad("A key for scripts acts as viewer, operator or admin."))?;
    let expires_at = match body.days {
        Some(0) => return Err(ApiError::bad("A key lasts at least a day.")),
        Some(days) if days > MOST_DAYS => {
            return Err(ApiError::bad("A key lasts at most ten years."))
        }
        Some(days) => Some(files::now() + days * 86_400),
        None => None,
    };
    let by = caller.user.name.clone();
    let (shared, label) = (state.clone(), body.label.clone());
    let (token, key) = blocking(move || shared.api_keys.mint(&label, role, expires_at, &by))
        .await?
        .map_err(ApiError::bad)?;
    state.accounts.audit.record(
        &caller.user.name,
        "mint-api-key",
        &key.label,
        Some(format!(
            "{} [{}{}]",
            key.id,
            key.role.as_str(),
            match body.days {
                Some(days) => format!(", {days} days"),
                None => ", no expiry".into(),
            }
        )),
        Some(caller.ip.to_string()),
    );
    Ok(Json(Minted { token, key }))
}

pub(crate) async fn revoke(
    State(state): State<Shared>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<ApiKey> {
    caller.may(Action::ManagePeople)?;
    caller.person()?;
    let shared = state.clone();
    let key = blocking(move || shared.api_keys.revoke(&id))
        .await?
        .map_err(ApiError::bad)?;
    state.accounts.audit.record(
        &caller.user.name,
        "revoke-api-key",
        &key.label,
        Some(key.id.clone()),
        Some(caller.ip.to_string()),
    );
    Ok(Json(key))
}
