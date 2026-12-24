//! The chat config's rule on `/chat/room/{roomId}/meta`: only the creator
//! named in the stored meta may write it, and every write must keep naming
//! the writer as `creatorId`. A meta written without it would lock the
//! creator out of every later admin change, so the relay refuses it.

use clasp_core::Value;
use clasp_relay::app_config::{AppConfig, RuleWriteValidator};
use clasp_router::{RouterState, Session, WriteValidator};
use std::collections::HashMap;

fn validator() -> RuleWriteValidator {
    let config: AppConfig =
        serde_json::from_str(include_str!("../config/chat.json")).expect("chat.json parses");
    RuleWriteValidator::new(config.write_rules)
}

fn meta(fields: &[(&str, &str)]) -> Value {
    let map: HashMap<String, Value> = fields
        .iter()
        .map(|(k, v)| (k.to_string(), Value::String(v.to_string())))
        .collect();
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

const META: &str = "/chat/room/r1/meta";

#[test]
fn a_new_room_meta_must_name_its_writer_as_creator() {
    let state = RouterState::new();
    assert!(write(
        META,
        &meta(&[("name", "r"), ("creatorId", "alice")]),
        "alice",
        &state
    ));
    assert!(!write(META, &meta(&[("name", "r")]), "alice", &state));
    assert!(!write(
        META,
        &meta(&[("name", "r"), ("creatorId", "bob")]),
        "alice",
        &state
    ));
}

#[test]
fn the_creator_cannot_drop_or_hand_over_creatorid() {
    let state = RouterState::new();
    store(&state, META, meta(&[("name", "r"), ("creatorId", "alice")]));
    assert!(write(
        META,
        &meta(&[("name", "renamed"), ("creatorId", "alice")]),
        "alice",
        &state
    ));
    assert!(!write(META, &meta(&[("name", "renamed")]), "alice", &state));
    assert!(!write(
        META,
        &meta(&[("name", "renamed"), ("creatorId", "bob")]),
        "alice",
        &state
    ));
}

#[test]
fn another_member_cannot_write_the_meta_even_naming_themselves() {
    let state = RouterState::new();
    store(&state, META, meta(&[("name", "r"), ("creatorId", "alice")]));
    assert!(!write(
        META,
        &meta(&[("name", "mine"), ("creatorId", "eve")]),
        "eve",
        &state
    ));
}
