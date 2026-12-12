//! Ending tokens early: `/auth/logout` revokes the bearer's own token, and
//! `/auth/revoke`, on the admin port, lets an admin revoke every token of a
//! user. Both act on
//! the CPSK tokens this relay holds; a signed (`rtk_`) token cannot be
//! revoked and lasts until it expires. A session using a revoked token is
//! closed at the next token recheck.

use super::{AuthState, ErrorResponse};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use clasp_core::security::{Action, TokenValidator, ValidationResult};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The admin listener's token routes (`--admin-port`).
pub fn admin_router(state: Arc<AuthState>) -> axum::Router {
    axum::Router::new()
        .route("/auth/revoke", axum::routing::post(revoke))
        .with_state(state)
}

type Failure = (StatusCode, Json<ErrorResponse>);

fn fail(status: StatusCode, message: &str) -> Failure {
    (
        status,
        Json(ErrorResponse {
            error: message.into(),
        }),
    )
}

fn bearer(headers: &HeaderMap) -> Result<&str, Failure> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "expected a Bearer token"))
}

#[derive(Serialize)]
pub struct Revoked {
    revoked: usize,
}

/// Revoke the token in the Authorization header.
pub(super) async fn logout(
    State(state): State<Arc<AuthState>>,
    headers: HeaderMap,
) -> Result<Json<Revoked>, Failure> {
    let token = bearer(&headers)?;
    if !state.validator.revoke(token) {
        return Err(fail(StatusCode::UNAUTHORIZED, "unknown token"));
    }
    Ok(Json(Revoked { revoked: 1 }))
}

#[derive(Deserialize)]
pub struct RevokeRequest {
    subject: String,
}

/// Revoke every token whose subject is `subject`. Needs an admin token
/// over `/**`.
pub(super) async fn revoke(
    State(state): State<Arc<AuthState>>,
    headers: HeaderMap,
    Json(request): Json<RevokeRequest>,
) -> Result<Json<Revoked>, Failure> {
    let token = bearer(&headers)?;
    match state.validator.validate(token) {
        ValidationResult::Valid(info) if info.has_scope_for_pattern(Action::Admin, "/**") => {}
        ValidationResult::Valid(_) => {
            return Err(fail(StatusCode::FORBIDDEN, "admin scope required"))
        }
        _ => return Err(fail(StatusCode::UNAUTHORIZED, "invalid token")),
    }
    let validator = &state.validator;
    let revoked = validator
        .list_tokens()
        .into_iter()
        .filter(|t| match validator.validate(t) {
            ValidationResult::Valid(info) => info.subject.as_deref() == Some(&request.subject),
            _ => false,
        })
        .filter(|t| validator.revoke(t))
        .count();
    tracing::info!("Revoked {} token(s) of {}", revoked, request.subject);
    Ok(Json(Revoked { revoked }))
}
