//! What an MQTT CONNECT is let in as: its token, the anonymous scopes the
//! server was given, or nothing to check (an open router).

use super::MqttServerConfig;
use clasp_core::security::{Scope, TokenValidator, ValidationResult};
use clasp_core::TokenInfo;
use mqttbytes::v4::{ConnectReturnCode, Login};
use std::sync::Arc;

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
