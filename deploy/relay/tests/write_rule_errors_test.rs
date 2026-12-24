//! A write a rule refuses because of state the writer cannot see gets the
//! same error whether that state exists or not, and the error does not
//! name the address the rule looked up. Otherwise a write probes for
//! hidden state, such as whether a private room exists.

use clasp_core::Value;
use clasp_relay::app_config::{AppConfig, RuleWriteValidator, RULE_DENIED};
use clasp_router::{RouterState, Session, WriteValidator};
use std::collections::HashMap;

fn validator() -> RuleWriteValidator {
    let config: AppConfig = serde_json::from_str(include_str!("../config/chat.json")).unwrap();
    RuleWriteValidator::new(config.write_rules)
}

fn ban(state: &RouterState, room: &str, writer: &str) -> String {
    let address = format!("/chat/room/{room}/bans/mallory");
    validator()
        .validate_write(
            &address,
            &Value::Bool(true),
            &Session::stub(Some(writer.to_string())),
            state,
        )
        .unwrap_err()
}

#[test]
fn a_missing_room_and_someone_elses_room_refuse_alike() {
    let state = RouterState::new();
    let mut meta = HashMap::new();
    meta.insert("creatorId".to_string(), Value::String("alice".into()));
    state
        .set(
            "/chat/room/secret/meta",
            Value::Map(meta),
            &"alice".to_string(),
            None,
            false,
            false,
            None,
        )
        .unwrap();

    let existing = ban(&state, "secret", "eve");
    let missing = ban(&state, "nothing-here", "eve");
    assert_eq!(existing, missing);
    assert_eq!(existing, RULE_DENIED);
    assert!(!existing.contains("/chat/room/"), "{existing}");
}
