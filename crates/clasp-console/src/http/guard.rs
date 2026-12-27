//! Who is asking, and whether the request may be trusted to come from the
//! console's own pages.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::{ApiError, Shared};
use crate::users::{Role, User};

/// The header the console's pages send with every change. A page on
/// another site cannot add it without a CORS preflight, which the console
/// never grants.
pub(crate) const CSRF_HEADER: &str = "x-clasp-console";

/// Refuse requests for host names the console does not answer to, which
/// stops a DNS rebinding page from reaching it through the browser.
pub(crate) async fn known_host(
    State(state): State<Shared>,
    request: Request,
    next: Next,
) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !state.config.host_allowed(host) {
        return (StatusCode::MISDIRECTED_REQUEST, "Unknown host").into_response();
    }
    next.run(request).await
}

/// Changes, and the tap's WebSocket, must come from the console's own
/// origin and carry [`CSRF_HEADER`] (the WebSocket cannot, so its Origin
/// is required instead).
pub(crate) async fn same_origin(State(_): State<Shared>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let websocket = headers
        .get(header::UPGRADE)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let changes = !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    // A script sending a console key: no browser adds that header by
    // itself, so a page on another site cannot borrow it.
    let script = crate::api_keys::bearer(headers).is_some();
    if (websocket || changes) && !script {
        if !origin_matches(headers, websocket) {
            return ApiError::new(
                StatusCode::FORBIDDEN,
                "This request did not come from the console.",
            )
            .into_response();
        }
        if changes && headers.get(CSRF_HEADER).is_none() {
            return ApiError::new(
                StatusCode::FORBIDDEN,
                "This request did not come from the console.",
            )
            .into_response();
        }
    }
    next.run(request).await
}

/// Whether the Origin header names the host the request was sent to.
/// Without one, a change is accepted (no browser sends a cross-site
/// request without Origin) but a WebSocket is not.
fn origin_matches(headers: &HeaderMap, required: bool) -> bool {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    match headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        Some(origin) => {
            let authority = origin
                .strip_prefix("http://")
                .or_else(|| origin.strip_prefix("https://"));
            authority.is_some() && authority == host
        }
        None => !required,
    }
}

/// The cookie that holds a sign-in.
pub(crate) fn cookie_name(state: &Shared) -> &'static str {
    if state.config.secure_cookies {
        "__Host-clasp-console"
    } else {
        "clasp-console"
    }
}

/// A `Set-Cookie` value for `token`, or one that clears the cookie.
pub(crate) fn cookie(state: &Shared, token: Option<&str>) -> String {
    let secure = if state.config.secure_cookies {
        "; Secure"
    } else {
        ""
    };
    match token {
        Some(token) => format!(
            "{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200{secure}",
            cookie_name(state)
        ),
        None => format!(
            "{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}",
            cookie_name(state)
        ),
    }
}

/// The sign-in token the request carries, if any.
pub(crate) fn token_of(state: &Shared, headers: &HeaderMap) -> Option<String> {
    let name = cookie_name(state);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.to_string())
}

/// The address the request came from: the peer, or with
/// [`trust_proxy`](crate::config::ConsoleConfig::trust_proxy) and a
/// loopback peer, the last address the proxy put in `X-Forwarded-For`.
pub(crate) fn client_ip(parts: &Parts, state: &Shared) -> IpAddr {
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
        .unwrap_or(IpAddr::from([127, 0, 0, 1]));
    if !(state.config.trust_proxy && peer.is_loopback()) {
        return peer;
    }
    forwarded_for(&parts.headers).unwrap_or(peer)
}

/// The last address in the `X-Forwarded-For` headers: the one the proxy
/// itself added. Earlier ones come from the client and prove nothing.
fn forwarded_for(headers: &HeaderMap) -> Option<IpAddr> {
    let last = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .last()?;
    last.trim().parse().ok()
}

/// A signed-in person who has no new password to choose, or a script with
/// a console key. Most handlers take this.
pub(crate) struct Caller {
    /// For a key, a stand-in with the key's role, named as the key.
    pub user: User,
    /// The sign-in token; empty for a key.
    pub token: String,
    pub ip: IpAddr,
    /// The console key's id, when a script calls.
    pub key: Option<String>,
}

impl Caller {
    /// Refuse a script: people and keys are managed by people only.
    pub(crate) fn person(&self) -> Result<(), ApiError> {
        match self.key {
            Some(_) => Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "A key cannot do this. Sign in as a person.",
            )),
            None => Ok(()),
        }
    }

    /// Whether the sign-in or key still holds: for a tap that stays open.
    pub(crate) fn still_valid(&self, state: &Shared) -> bool {
        match &self.key {
            Some(id) => state.api_keys.live(id, crate::files::now()),
            None => state.accounts.still_signed_in(&self.token).is_some(),
        }
    }

    /// Refuse unless the caller's role allows `action`.
    pub(crate) fn may(&self, action: crate::actions::Action) -> Result<(), ApiError> {
        self.require(action.least_role())
    }

    /// Refuse unless the caller holds at least `role`.
    pub(crate) fn require(&self, role: Role) -> Result<(), ApiError> {
        if self.user.role >= role {
            Ok(())
        } else {
            Err(ApiError::new(
                StatusCode::FORBIDDEN,
                format!("This needs the {} role.", role.as_str()),
            ))
        }
    }
}

impl FromRequestParts<Shared> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Shared) -> Result<Self, ApiError> {
        let signed = SignedIn::from_request_parts(parts, state).await?;
        if signed.0.user.must_change {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "Choose a new password first.",
            ));
        }
        Ok(signed.0)
    }
}

/// Any signed-in person, including one who must choose a new password:
/// for signing out and changing the password.
pub(crate) struct SignedIn(pub Caller);

impl FromRequestParts<Shared> for SignedIn {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Shared) -> Result<Self, ApiError> {
        if let Some(token) = crate::api_keys::bearer(&parts.headers) {
            return keyed(token, parts, state).map(Self);
        }
        let token = token_of(state, &parts.headers)
            .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "Sign in first."))?;
        let user = state.accounts.current(&token).ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "Your sign-in has ended. Sign in again.",
            )
        })?;
        Ok(Self(Caller {
            user,
            token,
            ip: client_ip(parts, state),
            key: None,
        }))
    }
}

/// A script's caller, from its console key. Its use is noted off the
/// request's way.
fn keyed(token: &str, parts: &Parts, state: &Shared) -> Result<Caller, ApiError> {
    let now = crate::files::now();
    let key = state.api_keys.find(token, now).ok_or_else(|| {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "This key is not known: it was revoked, has expired, or was never made here.",
        )
    })?;
    let ip = client_ip(parts, state);
    let (noted, id, from) = (state.clone(), key.id.clone(), ip.to_string());
    tokio::task::spawn_blocking(move || noted.api_keys.used(&id, &from, now));
    Ok(Caller {
        user: User {
            name: key.actor(),
            role: key.role,
            hash: None,
            must_change: false,
            created_at: key.created_at,
            failed: 0,
            locked: false,
            namespaces: Vec::new(),
        },
        token: String::new(),
        ip,
        key: Some(key.id),
    })
}

/// The caller's address, for handlers that need no sign-in.
pub(crate) struct ClientIp(pub IpAddr);

impl FromRequestParts<Shared> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Shared,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(client_ip(parts, state)))
    }
}
