//! HELLO message handler -- authenticates clients and creates sessions.
//!
//! In `Authenticated` mode, the client must present a valid token (CPSK, capability,
//! or entity). On success the handler creates a `Session`, sends WELCOME + snapshot.

use clasp_core::{ErrorMessage, Message, SecurityMode, ValidationResult};
use std::sync::Arc;
use tracing::{debug, error, info, warn};

use super::{HandlerContext, MessageResult};
use crate::delivery::Deliverer;

pub(crate) async fn handle(
    hello: &clasp_core::HelloMessage,
    ctx: &HandlerContext<'_>,
) -> Option<MessageResult> {
    // HELLO is valid once, as the first message on a connection. A repeat on
    // an established connection is rejected and the existing session is left
    // untouched. Creating a second session here would orphan the first one in
    // the session map along with its subscriptions and bus interest (the
    // connection only tears down the session it currently holds), would let a
    // single connection fill `max_sessions` by repeating HELLO, and would let
    // a client swap its identity, scopes, rate-limit and drop counters
    // mid-connection. A client that wants a new session reconnects.
    if let Some(existing) = ctx.session {
        warn!(
            "Session {} sent HELLO on an established connection; rejected",
            existing.id
        );
        #[cfg(feature = "metrics")]
        metrics::counter!("clasp_errors_total", "code" => "101").increment(1);
        let error = Message::Error(ErrorMessage {
            code: 101,
            message: "HELLO already completed on this connection".to_string(),
            address: None,
            correlation_id: None,
        });
        return Some(MessageResult::Send(error));
    }

    // Auth flow: In Open mode, skip validation entirely. In Authenticated mode,
    // require a token, run it through the validator chain (CPSK -> caps -> entity),
    // and reject on any failure before creating a session.
    // See pentest CAP-01: Token Forgery, ENT-01: Signature Bypass, ENT-04: Non-Existent Entity
    let (authenticated, subject, scopes, expires_at) = match ctx.security_mode {
        SecurityMode::Open => (false, None, Vec::new(), None),
        SecurityMode::Authenticated => {
            let token = match &hello.token {
                Some(t) => t,
                // See pentest FED-09: Unauthenticated Federation
                None => {
                    warn!("Connection rejected: no token provided in authenticated mode");
                    #[cfg(feature = "metrics")]
                    metrics::counter!("clasp_errors_total", "code" => "300").increment(1);
                    let error = ErrorMessage {
                        code: 300,
                        message: "Authentication required".to_string(),
                        address: None,
                        correlation_id: None,
                    };
                    ctx.deliverer
                        .refuse_hello(ctx.outbox, &hello.name, error)
                        .await;
                    return Some(MessageResult::Disconnect);
                }
            };

            let validator = match ctx.token_validator {
                Some(v) => v,
                None => {
                    error!("Authenticated mode but no token validator configured");
                    #[cfg(feature = "metrics")]
                    metrics::counter!("clasp_errors_total", "code" => "500").increment(1);
                    let error = ErrorMessage {
                        code: 500,
                        message: "Server misconfiguration".to_string(),
                        address: None,
                        correlation_id: None,
                    };
                    ctx.deliverer
                        .refuse_hello(ctx.outbox, &hello.name, error)
                        .await;
                    return Some(MessageResult::Disconnect);
                }
            };

            match validator.validate(token) {
                ValidationResult::Valid(info) => {
                    info!(
                        "Token validated for subject: {:?}, scopes: {}",
                        info.subject,
                        info.scopes.len()
                    );
                    (true, info.subject, info.scopes, info.expires_at)
                }
                ValidationResult::Expired => {
                    warn!("Connection rejected: token expired");
                    #[cfg(feature = "metrics")]
                    metrics::counter!("clasp_errors_total", "code" => "302").increment(1);
                    let error = ErrorMessage {
                        code: 302,
                        message: "Token has expired".to_string(),
                        address: None,
                        correlation_id: None,
                    };
                    ctx.deliverer
                        .refuse_hello(ctx.outbox, &hello.name, error)
                        .await;
                    return Some(MessageResult::Disconnect);
                }
                ValidationResult::Invalid(reason) => {
                    warn!("Connection rejected: invalid token - {}", reason);
                    #[cfg(feature = "metrics")]
                    metrics::counter!("clasp_errors_total", "code" => "300").increment(1);
                    let error = ErrorMessage {
                        code: 300,
                        message: format!("Invalid token: {}", reason),
                        address: None,
                        correlation_id: None,
                    };
                    ctx.deliverer
                        .refuse_hello(ctx.outbox, &hello.name, error)
                        .await;
                    return Some(MessageResult::Disconnect);
                }
                ValidationResult::Unavailable(reason) => {
                    // Not the token's fault: 503, which clients retry, not
                    // 300, which they take as final.
                    warn!(
                        "Connection refused: token could not be checked - {}",
                        reason
                    );
                    #[cfg(feature = "metrics")]
                    metrics::counter!("clasp_errors_total", "code" => "503").increment(1);
                    let error = ErrorMessage {
                        code: 503,
                        message: "Token could not be checked; try again".to_string(),
                        address: None,
                        correlation_id: None,
                    };
                    ctx.deliverer
                        .refuse_hello(ctx.outbox, &hello.name, error)
                        .await;
                    return Some(MessageResult::Disconnect);
                }
                ValidationResult::NotMyToken => {
                    warn!("Connection rejected: unrecognized token format");
                    #[cfg(feature = "metrics")]
                    metrics::counter!("clasp_errors_total", "code" => "300").increment(1);
                    let error = ErrorMessage {
                        code: 300,
                        message: "Unrecognized token format".to_string(),
                        address: None,
                        correlation_id: None,
                    };
                    ctx.deliverer
                        .refuse_hello(ctx.outbox, &hello.name, error)
                        .await;
                    return Some(MessageResult::Disconnect);
                }
            }
        }
    };

    let mut new_session =
        Deliverer::session_on(ctx.outbox, hello.name.clone(), hello.features.clone());
    // On a cross-pod bus the id names this pod's mailbox, so another pod can
    // send the session a direct frame without a presence lookup. The mailbox
    // is subscribed at serve time; this retries it if that failed.
    if ctx.bus_interest.is_active() {
        new_session.id = format!("{}.{}", new_session.id, ctx.presence.token());
        ctx.presence.ensure_mailbox(ctx.bus_interest).await;
    }

    if authenticated {
        new_session.set_authenticated(hello.token.clone().unwrap_or_default(), subject, scopes);
        new_session.set_token_expiry(expires_at);
    }

    let new_session = Arc::new(new_session);
    ctx.deliverer.attach(&new_session);
    let session_id = new_session.id.clone();
    ctx.sessions.insert(session_id.clone(), new_session.clone());

    debug!(
        "Session created: {} ({}) authenticated={}",
        hello.name, session_id, new_session.authenticated
    );

    #[cfg(feature = "federation")]
    if new_session.is_federation_peer() {
        info!("Federation peer detected: {} ({})", hello.name, session_id);
    }

    // Tell the cluster which pod holds this session. The mark is set before
    // the store call so the heartbeat adopts the session even if this
    // register fails, and so teardown removes the entry. Skipped entirely
    // with the default no-op store.
    if ctx.presence.is_enabled() {
        new_session.track_presence();
        ctx.presence.register(&session_id).await;
    }

    let mut features = ctx.config.features.clone();
    if ctx.event_log.is_some() && !features.iter().any(|f| f == "resume") {
        features.push("resume".to_string());
    }
    if !features.iter().any(|f| f == super::get::GET_ID_FEATURE) {
        features.push(super::get::GET_ID_FEATURE.to_string());
    }
    let welcome = new_session.welcome_message(&ctx.config.name, &features);
    let _ = ctx.deliverer.reply(&new_session, &welcome).await;

    // What the session may see of the whole state, or nothing (see
    // `WelcomeSnapshot`): the delivery path keeps only what a read or admin
    // scope covers and the policy shows.
    ctx.deliverer.send_welcome_snapshot(&new_session).await;

    Some(MessageResult::NewSession(new_session))
}
