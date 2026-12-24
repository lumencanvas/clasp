//! Chat room moderation in `config/chat.json`: a ban recorded at
//! `/chat/room/{roomId}/bans/{userId}` refuses the member's writes under the
//! room (clearing their own presence still works) and hides the room's data
//! from them; a kick record may be written by the creator or an admin only,
//! and a banned admin moderates no one.

use clasp_core::{ParamValue, Value};
use clasp_relay::app_config::{AppConfig, RuleSnapshotFilter, RuleWriteValidator};
use clasp_router::{RouterState, Session, SnapshotFilter, Visibility, WriteValidator};
use std::collections::HashMap;

fn config() -> AppConfig {
    serde_json::from_str(include_str!("../config/chat.json")).expect("chat.json parses")
}

fn session(subject: &str) -> Session {
    Session::stub(Some(subject.to_string()))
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

fn map(fields: &[(&str, &str)]) -> Value {
    let map: HashMap<String, Value> = fields
        .iter()
        .map(|(k, v)| (k.to_string(), Value::String(v.to_string())))
        .collect();
    Value::Map(map)
}

fn may_write(address: &str, value: &Value, subject: &str, state: &RouterState) -> bool {
    RuleWriteValidator::new(config().write_rules)
        .validate_write(address, value, &session(subject), state)
        .is_ok()
}

fn sees(address: &str, subject: &str, state: &RouterState) -> bool {
    let c = config();
    let pv = ParamValue {
        address: address.to_string(),
        value: Value::String("x".into()),
        revision: 1,
        writer: None,
        timestamp: Some(0),
    };
    !RuleSnapshotFilter::new(c.snapshot_transforms, c.snapshot_visibility)
        .filter_snapshot(vec![pv], &session(subject), state)
        .is_empty()
}

/// Room r1 made by alice, with bob and eve present.
fn room() -> RouterState {
    let state = RouterState::new();
    store(
        &state,
        "/chat/room/r1/meta",
        map(&[("name", "r1"), ("creatorId", "alice")]),
    );
    for user in ["alice", "bob", "eve"] {
        store(
            &state,
            &format!("/chat/room/r1/presence/{user}"),
            map(&[("name", user)]),
        );
    }
    state
}

fn ban(state: &RouterState, user: &str) {
    store(
        state,
        &format!("/chat/room/r1/bans/{user}"),
        map(&[("bannedBy", "alice")]),
    );
}

#[test]
fn a_banned_member_cannot_write_under_the_room_but_can_leave() {
    let state = room();
    ban(&state, "eve");
    let presence = map(&[("name", "eve")]);
    assert!(!may_write(
        "/chat/room/r1/presence/eve",
        &presence,
        "eve",
        &state
    ));
    assert!(!may_write(
        "/chat/room/r1/messages",
        &map(&[("text", "hi")]),
        "eve",
        &state
    ));
    assert!(!may_write(
        "/chat/room/r1/typing/eve",
        &map(&[("on", "1")]),
        "eve",
        &state
    ));
    assert!(may_write(
        "/chat/room/r1/presence/eve",
        &Value::Null,
        "eve",
        &state
    ));
    // Others are unaffected.
    assert!(may_write(
        "/chat/room/r1/messages",
        &map(&[("text", "hi")]),
        "bob",
        &state
    ));
}

#[test]
fn a_banned_member_no_longer_sees_the_room() {
    let state = room();
    assert!(sees("/chat/room/r1/reactions/m1", "eve", &state));
    ban(&state, "eve");
    assert!(!sees("/chat/room/r1/reactions/m1", "eve", &state));
    assert!(!sees("/chat/room/r1/messages", "eve", &state));
    assert!(sees("/chat/room/r1/reactions/m1", "bob", &state));
}

#[test]
fn an_unban_lets_the_member_back() {
    let state = room();
    ban(&state, "eve");
    store(&state, "/chat/room/r1/bans/eve", Value::Null);
    assert!(may_write(
        "/chat/room/r1/presence/eve",
        &map(&[("name", "eve")]),
        "eve",
        &state
    ));
    assert!(sees("/chat/room/r1/reactions/m1", "eve", &state));
}

#[test]
fn only_the_creator_or_an_admin_writes_a_kick() {
    let state = room();
    let kick = map(&[("by", "x")]);
    assert!(may_write("/chat/room/r1/kicks/eve", &kick, "alice", &state));
    assert!(!may_write("/chat/room/r1/kicks/eve", &kick, "bob", &state));
    store(&state, "/chat/room/r1/admin/bob", map(&[("role", "admin")]));
    assert!(may_write("/chat/room/r1/kicks/eve", &kick, "bob", &state));
}

#[test]
fn unless_set_without_a_path_is_refused() {
    let config: AppConfig = serde_json::from_str(
        r#"{"snapshot_visibility": [{"visible": true, "unless_set": "/x/{session}"}]}"#,
    )
    .expect("parses");
    assert!(config.validate().is_err());
}

#[test]
fn no_one_bans_or_kicks_the_creator() {
    let state = room();
    store(&state, "/chat/room/r1/admin/bob", map(&[("role", "admin")]));
    let record = map(&[("by", "bob")]);
    assert!(!may_write(
        "/chat/room/r1/bans/alice",
        &record,
        "bob",
        &state
    ));
    assert!(!may_write(
        "/chat/room/r1/kicks/alice",
        &record,
        "bob",
        &state
    ));
    // Admins still act on everyone else.
    assert!(may_write("/chat/room/r1/bans/eve", &record, "bob", &state));
}

#[test]
fn a_banned_admin_cannot_unban_themselves_or_moderate() {
    let state = room();
    store(&state, "/chat/room/r1/admin/bob", map(&[("role", "admin")]));
    ban(&state, "bob");
    let record = map(&[("by", "bob")]);
    assert!(!may_write(
        "/chat/room/r1/bans/bob",
        &Value::Null,
        "bob",
        &state
    ));
    assert!(!may_write("/chat/room/r1/bans/eve", &record, "bob", &state));
    assert!(!may_write(
        "/chat/room/r1/kicks/eve",
        &record,
        "bob",
        &state
    ));
    // The creator still unbans.
    assert!(may_write(
        "/chat/room/r1/bans/bob",
        &Value::Null,
        "alice",
        &state
    ));
}

#[test]
fn a_banned_member_sends_nothing_valueless_except_leaving() {
    let state = room();
    ban(&state, "eve");
    // A stream sample or an event without a value reaches the rules as null.
    for address in [
        "/chat/room/r1/messages",
        "/chat/room/r1/reactions/m1/eve",
        "/chat/room/r1/video/eve/offer",
        "/chat/room/r1/_e2e/keyex/bob",
    ] {
        assert!(
            !may_write(address, &Value::Null, "eve", &state),
            "{address}"
        );
    }
    assert!(may_write(
        "/chat/room/r1/typing/eve",
        &Value::Null,
        "eve",
        &state
    ));
    assert!(may_write(
        "/chat/room/r1/messages",
        &Value::Null,
        "bob",
        &state
    ));
}

#[test]
fn unless_set_is_decided_per_recipient_even_when_visible() {
    let config: AppConfig = serde_json::from_str(
        r#"{"snapshot_visibility": [{"path": "/app/{r}/**", "visible": true, "unless_set": "/app/{r}/bans/{session}"}]}"#,
    )
    .expect("parses");
    let filter = RuleSnapshotFilter::new(config.snapshot_transforms, config.snapshot_visibility);
    assert_eq!(filter.classify("/app/r1/x"), Visibility::PerRecipient);
}
