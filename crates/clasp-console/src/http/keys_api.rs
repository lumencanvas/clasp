//! Keys for clients: list, make, revoke and forget. A key is shown once,
//! when it is made; the console keeps only its digest.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use clasp_core::{Action as ScopeAction, Scope};
use serde::{Deserialize, Serialize};

use super::guard::Caller;
use super::{blocking, ApiError, ApiResult, Shared};
use crate::actions::Action;
use crate::keys::{self, Key, Keys};
use crate::users::Role;

const DAY: u64 = 86_400;

#[derive(Serialize)]
pub(crate) struct KeyBody {
    id: String,
    label: String,
    scopes: Vec<String>,
    created_at: u64,
    created_by: String,
    expires_at: Option<u64>,
    revoked_at: Option<u64>,
    revoked_by: Option<String>,
    live: bool,
}

impl From<Key> for KeyBody {
    fn from(k: Key) -> Self {
        let live = k.live(crate::files::now());
        Self {
            id: k.id,
            label: k.label,
            scopes: k.scopes,
            created_at: k.created_at,
            created_by: k.created_by,
            expires_at: k.expires_at,
            revoked_at: k.revoked_at,
            revoked_by: k.revoked_by,
            live,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct KeysBody {
    /// The host checks console keys. Without it none can be made.
    available: bool,
    keys: Vec<KeyBody>,
}

fn store(state: &Shared) -> Option<std::sync::Arc<Keys>> {
    state.keys.read().unwrap().clone()
}

fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "Keys need sign-in on: start the relay with --auth-port.",
    )
}

pub(crate) async fn list(State(state): State<Shared>, caller: Caller) -> ApiResult<KeysBody> {
    Ok(Json(match store(&state) {
        Some(keys) => KeysBody {
            available: true,
            // A developer sees the keys they made.
            keys: keys
                .list()
                .into_iter()
                .filter(|k| caller.namespaces().is_none() || k.created_by == caller.user.name)
                .map(Into::into)
                .collect(),
        },
        None => KeysBody {
            available: false,
            keys: Vec::new(),
        },
    }))
}

#[derive(Deserialize)]
pub(crate) struct MintBody {
    label: String,
    scopes: Vec<String>,
    /// Days until it stops working; none for no expiry.
    #[serde(default)]
    expires_days: Option<u32>,
}

#[derive(Serialize)]
pub(crate) struct Minted {
    /// The key itself: shown now and never again.
    token: String,
    key: KeyBody,
}

pub(crate) async fn mint(
    State(state): State<Shared>,
    caller: Caller,
    Json(body): Json<MintBody>,
) -> Result<(StatusCode, Json<Minted>), ApiError> {
    caller.may(Action::Mint)?;
    let keys = store(&state).ok_or_else(unavailable)?;
    let mut scopes = Vec::new();
    for text in body
        .scopes
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let scope =
            Scope::parse(text).map_err(|e| ApiError::bad(format!("{text} is not a scope: {e}")))?;
        // An admin scope may do anything at its addresses: only console
        // admins may hand one out.
        if scope.action() == ScopeAction::Admin && caller.user.role < Role::Admin {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "Only a console admin may make a key with an admin scope.",
            ));
        }
        // A developer's keys read and write inside their namespaces.
        if caller.namespaces().is_some() {
            if !matches!(scope.action(), ScopeAction::Read | ScopeAction::Write) {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "A developer makes keys that read or write, nothing else.",
                ));
            }
            caller.may_pattern(scope.pattern().address().as_str())?;
        }
        scopes.push(scope);
    }
    if body.expires_days == Some(0) || body.expires_days.is_some_and(|d| d > 3650) {
        return Err(ApiError::bad(
            "A key lasts 1 to 3650 days, or has no expiry.",
        ));
    }
    let expires_at = body
        .expires_days
        .map(|d| crate::files::now() + u64::from(d) * DAY);
    let actor = caller.user.name.clone();
    let label = body.label.clone();
    let (token, key) = blocking(move || keys.mint(&label, &scopes, expires_at, &actor))
        .await?
        .map_err(ApiError::bad)?;
    state.accounts.audit.record(
        &caller.user.name,
        "mint-key",
        &key.label,
        Some(format!("{} [{}]", key.id, key.scopes.join(" "))),
        Some(caller.ip.to_string()),
    );
    Ok((
        StatusCode::CREATED,
        Json(Minted {
            token,
            key: key.into(),
        }),
    ))
}

#[derive(Serialize)]
pub(crate) struct Revoked {
    key: KeyBody,
    /// Sessions using it that were closed now.
    closed: usize,
}

pub(crate) async fn revoke(
    State(state): State<Shared>,
    caller: Caller,
    Path(id): Path<String>,
) -> ApiResult<Revoked> {
    caller.may(Action::Revoke)?;
    let keys = store(&state).ok_or_else(unavailable)?;
    made_by_them(&caller, &keys, &id)?;
    let actor = caller.user.name.clone();
    let wanted = id.clone();
    let store_ref = std::sync::Arc::clone(&keys);
    let key = blocking(move || store_ref.revoke(&wanted, &actor))
        .await?
        .map_err(|e| ApiError::new(StatusCode::NOT_FOUND, e))?;
    let closed = match keys.digest_of(&id) {
        Some(digest) => {
            state
                .router
                .disconnect_holders(|t| keys::digest(t) == digest, "Your key was revoked")
                .await
        }
        None => 0,
    };
    state.accounts.audit.record(
        &caller.user.name,
        "revoke-key",
        &key.label,
        Some(format!("{} ({closed} closed)", key.id)),
        Some(caller.ip.to_string()),
    );
    Ok(Json(Revoked {
        key: key.into(),
        closed,
    }))
}

pub(crate) async fn forget(
    State(state): State<Shared>,
    caller: Caller,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    caller.may(Action::Revoke)?;
    let keys = store(&state).ok_or_else(unavailable)?;
    made_by_them(&caller, &keys, &id)?;
    let key = blocking(move || keys.forget(&id))
        .await?
        .map_err(ApiError::bad)?;
    state.accounts.audit.record(
        &caller.user.name,
        "forget-key",
        &key.label,
        Some(key.id),
        Some(caller.ip.to_string()),
    );
    Ok(StatusCode::NO_CONTENT)
}

/// A developer revokes and forgets only the keys they made.
fn made_by_them(caller: &Caller, keys: &Keys, id: &str) -> Result<(), ApiError> {
    if caller.namespaces().is_none() {
        return Ok(());
    }
    match keys.list().into_iter().find(|k| k.id == id) {
        Some(key) if key.created_by == caller.user.name => Ok(()),
        Some(_) => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "A developer revokes only the keys they made.",
        )),
        None => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "There is no such key.",
        )),
    }
}
