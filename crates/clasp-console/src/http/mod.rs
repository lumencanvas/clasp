//! The console's HTTP surface: a JSON API under `/api`, a WebSocket for
//! the signal tap, and the web UI for everything else.

mod address_api;
mod api_keys_api;
mod app_api;
mod assets;
mod audit_api;
mod auth;
mod bridges_api;
mod bundle;
mod changes;
mod cluster_api;
mod config_api;
mod diagnostics_api;
mod history_api;
pub(crate) use config_api::CARRY;
mod guard;
mod keys_api;
mod limit;
mod people;
mod router_api;
#[cfg(feature = "rules")]
mod rules_api;
mod send;
mod tap;

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Json;
use serde::Serialize;

use crate::accounts::AccountError;
use crate::State;

pub(crate) type Shared = Arc<State>;

/// An API failure: a status and words for the person.
pub(crate) struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub(crate) fn bad(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub(crate) fn not_found(what: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, format!("No such {what}."))
    }
}

impl From<AccountError> for ApiError {
    fn from(error: AccountError) -> Self {
        let status = match &error {
            AccountError::Invalid(_) => StatusCode::BAD_REQUEST,
            AccountError::Denied => StatusCode::UNAUTHORIZED,
            AccountError::Wait(_) => StatusCode::TOO_MANY_REQUESTS,
            AccountError::Locked => StatusCode::LOCKED,
            AccountError::Busy => StatusCode::SERVICE_UNAVAILABLE,
            AccountError::Forbidden(_) => StatusCode::FORBIDDEN,
            AccountError::Internal(reason) => {
                tracing::error!("Console: {reason}");
                return Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Something failed on the server. Its log says what.",
                );
            }
        };
        Self::new(status, error.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Body {
            error: String,
        }
        (
            self.status,
            Json(Body {
                error: self.message,
            }),
        )
            .into_response()
    }
}

pub(crate) type ApiResult<T> = Result<Json<T>, ApiError>;

/// Run file work and password hashing off the async threads.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work).await.map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something failed on the server.",
        )
    })
}

pub(crate) fn routes(state: Shared) -> axum::Router {
    let api = axum::Router::new()
        .route("/state", get(auth::state))
        .route("/setup", post(auth::setup))
        .route("/login", post(auth::login))
        .route("/logout", post(auth::logout))
        .route("/password", post(auth::change_password))
        .route("/overview", get(router_api::overview))
        .route("/host", get(router_api::host))
        .route("/sessions", get(router_api::sessions))
        .route("/sessions/{id}", get(router_api::session))
        .route("/sessions/{id}/disconnect", post(router_api::disconnect))
        .route("/params", get(router_api::params).post(router_api::set))
        .route("/params/who", get(address_api::who))
        .route("/patterns", get(address_api::patterns))
        .route("/check", get(address_api::check))
        .route("/publish", post(send::publish))
        .route("/keys", get(keys_api::list).post(keys_api::mint))
        .route("/keys/{id}/revoke", post(keys_api::revoke))
        .route("/keys/{id}", axum::routing::delete(keys_api::forget))
        .route("/lenses", get(lenses))
        .route("/config", get(config_api::view))
        .route("/config/check", post(config_api::check))
        .route("/config/apply", post(config_api::apply))
        .route("/config/keep", post(config_api::keep))
        .route("/config/undo", post(config_api::undo))
        .route("/restart", post(config_api::restart))
        .route("/bridges", get(bridges_api::list))
        .route("/bridges/{id}", post(bridges_api::save))
        .route("/bridges/{id}/remove", post(bridges_api::remove))
        .route("/bridges/{id}/restart", post(bridges_api::restart))
        .route("/bridge-check", post(bridges_api::check))
        .route("/bridge-browse", post(bridges_api::browse))
        .route("/bridge-devices", get(bridges_api::devices))
        .route("/history", get(history_api::facts))
        .route("/cluster", get(cluster_api::cluster))
        .route("/federation", get(cluster_api::federation))
        .route("/diagnostics", get(diagnostics_api::diagnostics))
        .route("/diagnostics/checks", get(diagnostics_api::checks))
        .route(
            "/log-level",
            get(diagnostics_api::log_level).post(diagnostics_api::set_log_level),
        )
        .route("/metrics", get(diagnostics_api::metrics))
        .route("/support-bundle", get(bundle::bundle))
        .route("/history/search", get(history_api::search))
        .route("/history/at", get(history_api::state_at))
        .route("/app", get(app_api::view).post(app_api::save))
        .route("/app/try", post(app_api::try_write))
        .route("/app/check", post(app_api::check))
        .route("/rules", get(rules_list).post(rules_put))
        .route("/rules/{id}/enabled", post(rules_enabled))
        .route("/rules/{id}", axum::routing::delete(rules_remove))
        .route("/tap", get(tap::upgrade))
        .route("/people", get(people::list).post(people::add))
        .route(
            "/people/{name}",
            axum::routing::patch(people::change).delete(people::remove),
        )
        .route(
            "/api-keys",
            get(api_keys_api::list).post(api_keys_api::mint),
        )
        .route(
            "/api-keys/{id}",
            axum::routing::delete(api_keys_api::revoke),
        )
        .route("/audit", get(audit_api::audit))
        .route("/audit/export", get(audit_api::export))
        .route("/changes", get(changes::changes))
        .fallback(|| async { ApiError::not_found("API route") })
        .layer(middleware::from_fn(no_store))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            guard::same_origin,
        ));
    axum::Router::new()
        .nest("/api", api)
        .fallback(assets::serve)
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(security_headers))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            guard::known_host,
        ))
        .with_state(state)
}

/// Nothing under `/api` is cached.
async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
                   img-src 'self' data:; font-src 'self'; connect-src 'self'; \
                   frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'";

async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    response
}

/// The LensVM transforms the host loaded, read only.
async fn lenses(
    axum::extract::State(state): axum::extract::State<Shared>,
    _: guard::Caller,
) -> Json<Vec<crate::Lens>> {
    Json(state.lenses.read().unwrap().clone())
}

#[cfg(feature = "rules")]
use rules_api::{
    enabled as rules_enabled, list as rules_list, put as rules_put, remove as rules_remove,
};

/// Without the `rules` feature the Automations page is told there are none.
#[cfg(not(feature = "rules"))]
async fn rules_list(_: guard::Caller) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "available": false, "file": null, "rules": [] }))
}

/// Signed in or not, as on a build with rules: only the answer differs.
#[cfg(not(feature = "rules"))]
async fn rules_put(_: guard::Caller) -> ApiError {
    no_rules()
}

#[cfg(not(feature = "rules"))]
use rules_put as rules_enabled;
#[cfg(not(feature = "rules"))]
use rules_put as rules_remove;

#[cfg(not(feature = "rules"))]
fn no_rules() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "This build has no rules engine.")
}

#[cfg(test)]
#[path = "../http_tests.rs"]
mod tests;
