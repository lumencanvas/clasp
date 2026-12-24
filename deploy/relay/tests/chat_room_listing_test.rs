//! The chat config's rules on room listings (`/chat/registry/rooms/{roomId}`
//! and `/chat/registry/ns/...`): a listing names its creator, and only that
//! creator may change or delete it.

use clasp_core::Value;
use clasp_relay::app_config::{AppConfig, RuleWriteValidator};
use clasp_router::{RouterState, Session, WriteValidator};
use std::collections::HashMap;

fn validator() -> RuleWriteValidator {
    let config: AppConfig =
        serde_json::from_str(include_str!("../config/chat.json")).expect("chat.json parses");
    RuleWriteValidator::new(config.write_rules)
}

fn listing(creator: &str) -> Value {
    let mut map = HashMap::new();
    map.insert("name".to_string(), Value::String("lobby".to_string()));
    map.insert("creatorId".to_string(), Value::String(creator.to_string()));
    Value::Map(map)
}

fn write(address: &str, value: &Value, subject: &str, state: &RouterState) -> bool {
    validator()
        .validate_write(
            address,
            value,
            &Session::stub(Some(subject.to_string())),
            state,
        )
        .is_ok()
}

fn store(state: &RouterState, address: &str, value: Value) {
    let _ = state.set(
        address,
        value,
        &"test".to_string(),
        None,
        false,
        false,
        None,
    );
}

const LISTINGS: [&str; 3] = [
    "/chat/registry/rooms/r1",
    "/chat/registry/ns/gaming/r1",
    "/chat/registry/ns/gaming/minecraft/r1",
];

#[test]
fn a_new_listing_must_name_its_writer_as_creator() {
    for address in LISTINGS {
        let state = RouterState::new();
        assert!(
            write(address, &listing("alice"), "alice", &state),
            "{address}"
        );
        assert!(
            !write(address, &listing("bob"), "alice", &state),
            "{address}"
        );
    }
}

#[test]
fn only_the_creator_changes_or_deletes_a_listing() {
    for address in LISTINGS {
        let state = RouterState::new();
        store(&state, address, listing("alice"));
        assert!(
            !write(address, &listing("mallory"), "mallory", &state),
            "{address}"
        );
        assert!(
            !write(address, &Value::Null, "mallory", &state),
            "{address}"
        );
        assert!(
            write(address, &listing("alice"), "alice", &state),
            "{address}"
        );
        assert!(
            !write(address, &listing("bob"), "alice", &state),
            "{address}"
        );
        assert!(write(address, &Value::Null, "alice", &state), "{address}");
    }
}
