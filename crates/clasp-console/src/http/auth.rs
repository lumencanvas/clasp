//! Setup, signing in and out, and changing your password.

use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use super::guard::{cookie, token_of, ClientIp, SignedIn};
use super::{blocking, ApiError, Shared};
use crate::password::{MAX_LEN, MIN_LEN};

#[derive(Serialize)]
pub(crate) struct Me {
    name: String,
    role: &'static str,
    must_change: bool,
    /// For a developer: where they work.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    namespaces: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct StateBody {
    /// No admin yet: the page asks for the setup token.
    setup: bool,
    /// The pending admin's suggested name.
    setup_name: Option<String>,
    me: Option<Me>,
    /// What the person signed in may do, as `crate::actions` names it.
    actions: Vec<&'static str>,
    product: String,
    version: String,
    password_min: usize,
    password_max: usize,
}

/// What the page needs before anyone signs in.
pub(crate) async fn state(
    State(state): State<Shared>,
    headers: axum::http::HeaderMap,
) -> Json<StateBody> {
    let me = token_of(&state, &headers)
        .and_then(|token| state.accounts.current(&token))
        .map(|user| Me {
            name: user.name,
            role: user.role.as_str(),
            must_change: user.must_change,
            namespaces: user.namespaces,
        });
    let setup = state.accounts.setup_pending();
    let host = state.host.read().unwrap();
    let actions = me
        .as_ref()
        .and_then(|m| crate::users::Role::parse(m.role))
        .map(crate::actions::allowed)
        .unwrap_or_default();
    Json(StateBody {
        setup,
        setup_name: setup.then(|| state.config.admin_name.clone()),
        me,
        actions,
        product: host.product.clone(),
        version: host.version.clone(),
        password_min: MIN_LEN,
        password_max: MAX_LEN,
    })
}

#[derive(Deserialize)]
pub(crate) struct SetupBody {
    token: String,
    name: String,
    password: String,
}

fn signed_in(state: &Shared, token: &str) -> Response {
    (
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, cookie(state, Some(token)))],
    )
        .into_response()
}

pub(crate) async fn setup(
    State(state): State<Shared>,
    ClientIp(ip): ClientIp,
    Json(body): Json<SetupBody>,
) -> Result<Response, ApiError> {
    let shared = state.clone();
    let token = blocking(move || {
        shared
            .accounts
            .complete_setup(&body.token, body.name.trim(), &body.password, ip)
    })
    .await??;
    tracing::info!("CLASP Console: the first admin was set up from {ip}");
    Ok(signed_in(&state, &token))
}

#[derive(Deserialize)]
pub(crate) struct LoginBody {
    name: String,
    password: String,
}

pub(crate) async fn login(
    State(state): State<Shared>,
    ClientIp(ip): ClientIp,
    Json(body): Json<LoginBody>,
) -> Result<Response, ApiError> {
    let shared = state.clone();
    let token = blocking(move || {
        shared
            .accounts
            .sign_in(body.name.trim(), &body.password, ip)
    })
    .await??;
    Ok(signed_in(&state, &token))
}

pub(crate) async fn logout(
    State(state): State<Shared>,
    signed: Result<SignedIn, ApiError>,
) -> Response {
    if let Ok(SignedIn(caller)) = signed {
        state.accounts.sign_out(&caller.token);
    }
    (
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, cookie(&state, None))],
    )
        .into_response()
}

#[derive(Deserialize)]
pub(crate) struct PasswordBody {
    current: String,
    new: String,
}

pub(crate) async fn change_password(
    State(state): State<Shared>,
    SignedIn(caller): SignedIn,
    Json(body): Json<PasswordBody>,
) -> Result<StatusCode, ApiError> {
    caller.person()?;
    let shared = state.clone();
    blocking(move || {
        shared
            .accounts
            .change_password(&caller.user.name, &body.current, &body.new, &caller.token)
    })
    .await??;
    Ok(StatusCode::NO_CONTENT)
}
