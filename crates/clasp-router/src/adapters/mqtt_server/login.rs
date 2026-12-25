//! What an MQTT CONNECT is let in as: its token, the anonymous scopes the
//! server was given, or nothing to check (an open router).

use super::MqttServerConfig;
use clasp_core::security::{Scope, TokenValidator, ValidationResult};
use clasp_core::TokenInfo;
use mqttbytes::v4::{ConnectReturnCode, Login};
use std::net::SocketAddr;
use std::sync::Arc;

use crate::session::{Peer, Session};
use clasp_transport::TransportSender;

/// The subject an anonymous MQTT session carries.
pub(super) const ANONYMOUS_SUBJECT: &str = "mqtt:anonymous";

/// How a CONNECT was let in.
pub(super) enum Admitted {
    /// The router checks no credentials.
    Open,
    /// A valid token, kept with its scopes and expiry.
    Token(String, TokenInfo),
    /// No password, with the server's anonymous scopes.
    Anonymous(Vec<Scope>),
}

impl Admitted {
    /// The CLASP session for a client admitted this way, holding the
    /// token's scopes and expiry, so MQTT traffic is held to the same
    /// scopes as a CLASP client with that token.
    pub(super) fn into_session(
        self,
        sender: Arc<dyn TransportSender>,
        client_id: &str,
        peer: SocketAddr,
    ) -> Session {
        let mut session = Session::new(
            sender,
            format!("mqtt:{client_id}"),
            vec!["mqtt".to_string()],
        );
        match self {
            Admitted::Token(token, info) => {
                session.set_authenticated(token, info.subject, info.scopes);
                session.set_token_expiry(info.expires_at);
            }
            Admitted::Anonymous(scopes) => {
                session.set_scopes_without_token(ANONYMOUS_SUBJECT.into(), scopes)
            }
            Admitted::Open => {}
        }
        session.set_peer(Peer {
            transport: "mqtt",
            addr: Some(peer),
        });
        session
    }
}

/// Check a CONNECT's login. A refusal carries the CONNACK code and why.
pub(super) fn admit(
    config: &MqttServerConfig,
    validator: Option<&Arc<dyn TokenValidator>>,
    login: Option<&Login>,
) -> Result<Admitted, (ConnectReturnCode, String)> {
    use ConnectReturnCode::{BadUserNamePassword, NotAuthorized, ServiceUnavailable};
    if !config.require_auth {
        return Ok(Admitted::Open);
    }
    let password = login.map(|login| login.password.as_str()).unwrap_or("");
    if password.is_empty() {
        let Some(scopes) = &config.anonymous_scopes else {
            return Err((BadUserNamePassword, "Authentication required".into()));
        };
        return match scopes.iter().map(|s| Scope::parse(s)).collect() {
            Ok(scopes) => Ok(Admitted::Anonymous(scopes)),
            Err(e) => Err((
                ServiceUnavailable,
                format!("Anonymous scopes are invalid: {e}"),
            )),
        };
    }
    let Some(validator) = validator else {
        return Err((ServiceUnavailable, "No token validator configured".into()));
    };
    match validator.validate(password) {
        ValidationResult::Valid(info) => Ok(Admitted::Token(password.to_string(), info)),
        ValidationResult::Invalid(reason) => {
            Err((BadUserNamePassword, format!("Invalid token: {reason}")))
        }
        ValidationResult::NotMyToken => {
            Err((BadUserNamePassword, "Unrecognized token format".into()))
        }
        ValidationResult::Expired => Err((NotAuthorized, "Token expired".into())),
        // Not the token's fault: a code clients retry.
        ValidationResult::Unavailable(reason) => Err((
            ServiceUnavailable,
            format!("Token could not be checked: {reason}"),
        )),
    }
}
