//! Whether a session may make a write: the same checks, in the same order,
//! for a SET, a PUBLISH and each write inside a BUNDLE.

use clasp_core::{ErrorMessage, Message, SecurityMode, SignalType, Value};
use tracing::warn;

use super::HandlerContext;
use crate::session::Session;

/// Why a write was refused.
#[derive(Debug)]
pub(super) enum Refusal {
    /// With tokens, the session's scopes do not let it write the address
    /// as this signal type (pentest PAT-01, PAT-05).
    Scope,
    /// A federation peer wrote outside the namespaces it declared
    /// (pentest FED-01, FED-10).
    #[cfg(feature = "federation")]
    Namespace,
    /// The application's write rules refused it, for this reason.
    Rule(String),
}

/// The write kinds, as their messages name them.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    Set,
    Publish,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Set => "SET",
            Kind::Publish => "PUBLISH",
        }
    }
}

/// Check that `session` may write `value` to `address` as `signal`: its
/// scopes (with tokens), its declared federation namespaces (for a peer),
/// then the application's write rules, which see the value as sent.
pub(super) fn check(
    ctx: &HandlerContext<'_>,
    session: &Session,
    address: &str,
    signal: SignalType,
    value: &Value,
) -> Result<(), Refusal> {
    if ctx.security_mode == SecurityMode::Authenticated && !session.has_write_scope(address, signal)
    {
        return Err(Refusal::Scope);
    }
    #[cfg(feature = "federation")]
    if session.is_federation_peer() {
        let namespaces = session.federation_namespaces();
        if !namespaces.is_empty()
            && !namespaces
                .iter()
                .any(|ns| clasp_core::address::glob_match(ns, address))
        {
            return Err(Refusal::Namespace);
        }
    }
    if let Some(ref validator) = ctx.write_validator {
        validator
            .validate_write(address, value, session, ctx.state)
            .map_err(Refusal::Rule)?;
    }
    Ok(())
}

impl Refusal {
    /// Log the refusal of a `kind` write to `address` sent on its own, and
    /// return the ERROR for it.
    pub(super) fn error(self, kind: Kind, address: &str, session: &Session) -> Message {
        let name = kind.name();
        let (code, message) = match self {
            Refusal::Scope => {
                warn!(
                    "Session {} denied {} to {} - insufficient scope",
                    session.id, name, address
                );
                let operation = match kind {
                    Kind::Set => "write",
                    Kind::Publish => "publish",
                };
                (301, format!("Insufficient scope for {operation} operation"))
            }
            #[cfg(feature = "federation")]
            Refusal::Namespace => {
                warn!(
                    "Federation peer {} denied {} to {} - outside declared namespaces",
                    session.id, name, address
                );
                (403, format!("{name} outside declared federation namespace"))
            }
            Refusal::Rule(reason) => {
                warn!(
                    "Session {} denied {} to {} by write validator: {}",
                    session.id, name, address, reason
                );
                (403, reason)
            }
        };
        error(code, message, address)
    }

    /// Log the refusal of a `kind` write to `address` inside a BUNDLE, and
    /// return the ERROR that rejects the whole bundle.
    pub(super) fn bundle_error(self, kind: Kind, address: &str, session: &Session) -> Message {
        let name = kind.name();
        let message = match self {
            Refusal::Scope => {
                format!("Bundle rejected: insufficient scope for {name} to {address}")
            }
            #[cfg(feature = "federation")]
            Refusal::Namespace => {
                format!(
                    "Bundle rejected: {name} to {address} outside declared federation namespace"
                )
            }
            Refusal::Rule(reason) => format!("Bundle rejected: {reason}"),
        };
        warn!(
            "Session {} denied bundled {} to {} - rejecting entire bundle: {}",
            session.id, name, address, message
        );
        error(403, message, address)
    }
}

fn error(code: u16, message: String, address: &str) -> Message {
    Message::Error(ErrorMessage {
        code,
        message,
        address: Some(address.to_string()),
        correlation_id: None,
    })
}
