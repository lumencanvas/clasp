//! Tokens for the bridges a host runs against its own router, so each is
//! held to its namespace like any other client. They live in memory only,
//! are made new each time a bridge starts, and are never shown.

use clasp_core::security::{Action, TokenInfo, TokenValidator, ValidationResult};
use clasp_core::Scope;
use parking_lot::RwLock;
use std::collections::HashMap;

/// What every bridge token starts with.
pub const TOKEN_PREFIX: &str = "cbrg_";

/// The tokens of the running bridges. Put it in the router's validator
/// chain.
#[derive(Default)]
pub struct BridgeTokens {
    /// Token to what it grants, and bridge id to its token.
    tokens: RwLock<(HashMap<String, TokenInfo>, HashMap<String, String>)>,
}

/// The scopes a bridge on `namespace` holds: read and write there.
pub fn scopes_for(namespace: &str) -> Result<Vec<Scope>, String> {
    let root = namespace.trim_end_matches('/');
    let pattern = format!("{root}/**");
    Ok(vec![
        Scope::new(Action::Read, &pattern).map_err(|e| e.to_string())?,
        Scope::new(Action::Write, &pattern).map_err(|e| e.to_string())?,
    ])
}

impl BridgeTokens {
    /// A new token for bridge `id`, for read and write under `namespace`.
    /// Any earlier token of `id` stops working.
    pub fn issue(&self, id: &str, namespace: &str) -> Result<String, String> {
        use base64::Engine;
        use rand::RngCore;
        let mut bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let token = format!(
            "{TOKEN_PREFIX}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
        );
        let info = TokenInfo::new(token.clone(), scopes_for(namespace)?)
            .with_subject(format!("bridge:{id}"));
        let mut tokens = self.tokens.write();
        if let Some(old) = tokens.1.insert(id.to_string(), token.clone()) {
            tokens.0.remove(&old);
        }
        tokens.0.insert(token.clone(), info);
        Ok(token)
    }

    /// Every token stops working but those of the bridges `ids`.
    pub fn keep_only(&self, ids: &[&str]) {
        let mut tokens = self.tokens.write();
        let gone: Vec<String> = tokens
            .1
            .keys()
            .filter(|id| !ids.contains(&id.as_str()))
            .cloned()
            .collect();
        for id in gone {
            if let Some(old) = tokens.1.remove(&id) {
                tokens.0.remove(&old);
            }
        }
    }

    /// Bridge `id`'s token stops working.
    pub fn revoke(&self, id: &str) {
        let mut tokens = self.tokens.write();
        if let Some(old) = tokens.1.remove(id) {
            tokens.0.remove(&old);
        }
    }
}

impl TokenValidator for BridgeTokens {
    fn validate(&self, token: &str) -> ValidationResult {
        if !token.starts_with(TOKEN_PREFIX) {
            return ValidationResult::NotMyToken;
        }
        match self.tokens.read().0.get(token) {
            Some(info) => ValidationResult::Valid(info.clone()),
            None => ValidationResult::Invalid("not a running bridge's token".into()),
        }
    }

    fn name(&self) -> &str {
        "bridge"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_grants_its_namespace_until_replaced_or_revoked() {
        let tokens = BridgeTokens::default();
        assert!(matches!(
            tokens.validate("cpsk_x"),
            ValidationResult::NotMyToken
        ));
        let first = tokens.issue("desk", "/osc/").unwrap();
        match tokens.validate(&first) {
            ValidationResult::Valid(info) => {
                assert_eq!(info.subject.as_deref(), Some("bridge:desk"));
                assert!(info.has_scope(Action::Write, "/osc/fader"));
                assert!(info.has_scope(Action::Read, "/osc/fader"));
                assert!(!info.has_scope(Action::Write, "/lights/1"));
            }
            other => panic!("{other:?}"),
        }
        let second = tokens.issue("desk", "/osc").unwrap();
        assert_ne!(first, second);
        assert!(matches!(
            tokens.validate(&first),
            ValidationResult::Invalid(_)
        ));
        tokens.revoke("desk");
        assert!(matches!(
            tokens.validate(&second),
            ValidationResult::Invalid(_)
        ));

        let kept = tokens.issue("kept", "/a").unwrap();
        let dropped = tokens.issue("dropped", "/b").unwrap();
        tokens.keep_only(&["kept"]);
        assert!(matches!(tokens.validate(&kept), ValidationResult::Valid(_)));
        assert!(matches!(
            tokens.validate(&dropped),
            ValidationResult::Invalid(_)
        ));
    }
}
