//! The operator handle: what it lists, and that its actions go the way a
//! client's would.

use super::*;
use crate::router::egress_harness::{oracle_router, OraclePeer, Violations, GRANTS};
use crate::RouterConfig;
use clasp_core::{Message, SetMessage, SubscribeMessage};

const ALICE: usize = 0;
const BOB: usize = 1;

fn router() -> Router {
    oracle_router(RouterConfig::default())
}

async fn peer(router: &Router, who: usize) -> OraclePeer {
    let violations: Violations = Default::default();
    OraclePeer::connect(router, GRANTS[who].token, vec![], &violations).await
}

fn subscribe(id: u32, pattern: &str) -> Message {
    Message::Subscribe(SubscribeMessage {
        id,
        pattern: pattern.to_string(),
        types: vec![],
        options: None,
    })
}

fn set(address: &str, value: i64) -> Message {
    Message::Set(SetMessage {
        address: address.to_string(),
        value: Value::Int(value),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

/// Wait until `peer` has been sent a message `pick` accepts.
async fn sent<T>(peer: &OraclePeer, pick: impl Fn(&Message) -> Option<T>) -> T {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if let Some(found) = peer.sent.lock().iter().find_map(&pick) {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never sent: {:?}", peer.sent.lock());
}

/// Wait until `check` holds.
async fn eventually(check: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("condition never held");
}

#[tokio::test]
async fn lists_sessions_with_subject_scopes_and_peer_but_no_token() {
    let router = router();
    let alice = peer(&router, ALICE).await;
    let admin = router.admin();

    let sessions = admin.sessions();
    assert_eq!(sessions.len(), 1);
    let info = &sessions[0];
    assert_eq!(info.id, alice.session_id);
    assert_eq!(info.subject.as_deref(), Some("alice"));
    assert!(info.authenticated);
    assert!(info.scopes.iter().any(|s| s == "read:/**"));
    let peer = info.peer.expect("the accept path records the peer");
    assert_eq!(peer.transport, "internal");
    assert_eq!(peer.addr, Some("127.0.0.1:1".parse().unwrap()));
    assert!(!info.internal);
    let debug = format!("{info:?}");
    assert!(
        !debug.contains(GRANTS[ALICE].token),
        "the token never leaves"
    );

    assert_eq!(admin.stats().sessions, 1);
    assert!(admin.session(&alice.session_id).is_some());
    assert!(admin.session("nobody").is_none());
}

#[tokio::test]
async fn lists_a_sessions_subscriptions() {
    let router = router();
    let bob = peer(&router, BOB).await;
    bob.send(subscribe(7, "/pub/**")).await;
    let admin = router.admin();
    eventually(|| !admin.subscriptions_of(&bob.session_id).is_empty()).await;

    let subscriptions = admin.subscriptions_of(&bob.session_id);
    assert_eq!(subscriptions.len(), 1);
    assert_eq!(subscriptions[0].id, 7);
    assert_eq!(subscriptions[0].pattern, "/pub/**");
    assert_eq!(admin.session(&bob.session_id).unwrap().subscriptions, 1);
}

#[tokio::test]
async fn disconnect_tells_the_client_why_and_releases_the_session() {
    let router = router();
    let bob = peer(&router, BOB).await;
    bob.send(subscribe(1, "/pub/**")).await;
    let admin = router.admin();
    eventually(|| admin.stats().subscriptions == 1).await;

    assert!(
        admin
            .disconnect(&bob.session_id, "Disconnected by an operator")
            .await
    );
    let message = sent(&bob, |m| match m {
        Message::Error(e) if e.code == DISCONNECT_CODE => Some(e.message.clone()),
        _ => None,
    })
    .await;
    assert_eq!(message, "Disconnected by an operator");
    assert!(admin.session(&bob.session_id).is_none());
    assert_eq!(admin.stats().subscriptions, 0);
    assert!(!admin.disconnect(&bob.session_id, "again").await);
}

#[tokio::test]
async fn set_is_stored_and_delivered_like_a_clients() {
    let router = router();
    let bob = peer(&router, BOB).await;
    bob.send(subscribe(1, "/pub/**")).await;
    let admin = router.admin();
    eventually(|| admin.stats().subscriptions == 1).await;

    let revision = admin
        .set("/pub/level", Value::Float(0.5), "ops")
        .await
        .unwrap();
    assert!(revision > 0);
    let delivered = sent(&bob, |m| match m {
        Message::Set(s) if s.address == "/pub/level" => Some((s.value.clone(), s.revision)),
        _ => None,
    })
    .await;
    assert_eq!(delivered, (Value::Float(0.5), Some(revision)));

    let (params, total) = admin.params("/pub/**", 10).unwrap();
    assert_eq!(total, 1);
    assert_eq!(params[0].address, "/pub/level");
    assert_eq!(params[0].writer, "console:ops");
    assert_eq!(params[0].revision, revision);
}

#[tokio::test]
async fn a_value_too_large_for_a_frame_is_refused_not_stored() {
    let router = router();
    let admin = router.admin();
    let huge = Value::Array((0..40_000).map(Value::Int).collect());
    assert!(matches!(
        admin.set("/pub/huge", huge, "ops").await,
        Err(AdminError::TooLarge(_))
    ));
    assert_eq!(admin.params("/pub/**", 10).unwrap().1, 0);
}

#[tokio::test]
async fn params_are_sorted_limited_and_counted() {
    let router = router();
    let admin = router.admin();
    for address in ["/b/2", "/a/1", "/b/1"] {
        admin.set(address, Value::Int(1), "ops").await.unwrap();
    }
    let (params, total) = admin.params("/**", 2).unwrap();
    assert_eq!(total, 3);
    let addresses: Vec<&str> = params.iter().map(|p| p.address.as_str()).collect();
    assert_eq!(addresses, ["/a/1", "/b/1"]);
}

#[tokio::test]
async fn invalid_addresses_are_refused() {
    let admin = router().admin();
    assert!(matches!(
        admin.set("", Value::Int(1), "ops").await,
        Err(AdminError::InvalidAddress(_))
    ));
    assert!(matches!(
        admin.params("", 10),
        Err(AdminError::InvalidAddress(_))
    ));
}

fn read(pattern: &str) -> clasp_core::Scope {
    clasp_core::Scope::parse(&format!("read:{pattern}")).unwrap()
}

fn tap_options(pattern: &str, scope: &str) -> TapOptions {
    TapOptions {
        patterns: vec![pattern.to_string()],
        types: vec![],
        actor: "ops".to_string(),
        scopes: vec![read(scope)],
        buffer: 64,
    }
}

async fn next_set(tap: &mut Tap) -> SetMessage {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(2), tap.recv())
            .await
            .expect("tap saw nothing")
            .expect("tap closed");
        if let Message::Set(set) = message {
            return set;
        }
    }
}

#[tokio::test]
async fn a_tap_sees_client_writes_and_ends_with_its_session() {
    let router = router();
    let alice = peer(&router, ALICE).await;
    let admin = router.admin();
    let mut tap = admin.tap(tap_options("/pub/**", "/**")).await.unwrap();
    let tap_id = tap.session_id().to_string();
    let info = admin.session(&tap_id).unwrap();
    assert!(info.internal);
    assert_eq!(info.subject.as_deref(), Some("console:ops"));

    alice.send(set("/pub/fader", 3)).await;
    let seen = next_set(&mut tap).await;
    assert_eq!(seen.address, "/pub/fader");
    assert_eq!(seen.value, Value::Int(3));

    drop(tap);
    eventually(|| admin.session(&tap_id).is_none()).await;
    assert_eq!(admin.stats().subscriptions, 0);
}

#[tokio::test]
async fn a_tap_sees_only_what_its_scopes_allow() {
    let router = router();
    let alice = peer(&router, ALICE).await;
    let admin = router.admin();
    let mut tap = admin.tap(tap_options("/**", "/pub/**")).await.unwrap();

    alice.send(set("/secret/key", 1)).await;
    alice.send(set("/pub/open", 2)).await;
    let seen = next_set(&mut tap).await;
    assert_eq!(
        seen.address, "/pub/open",
        "the /secret write never reaches the tap"
    );
}

#[tokio::test]
async fn a_tap_with_a_bad_pattern_is_refused_and_leaves_nothing() {
    let router = router();
    let admin = router.admin();
    let result = admin.tap(tap_options("", "/**")).await;
    assert!(matches!(result, Err(AdminError::InvalidAddress(_))));
    eventually(|| admin.stats().sessions == 0).await;
}

#[tokio::test]
async fn counts_the_frames_a_client_sends_and_is_sent() {
    let router = router();
    let alice = peer(&router, ALICE).await;
    let admin = router.admin();
    let before = admin.session(&alice.session_id).unwrap();
    alice.send(subscribe(1, "/pub/**")).await;
    alice.send(set("/pub/a", 1)).await;
    eventually(|| {
        let now = admin.session(&alice.session_id).unwrap();
        now.frames_in >= before.frames_in + 2 && now.frames_out > before.frames_out
    })
    .await;
}

#[tokio::test]
async fn names_who_listens_to_an_address_and_who_may_write_it() {
    let router = router();
    let alice = peer(&router, ALICE).await;
    let bob = peer(&router, BOB).await;
    bob.send(subscribe(3, "/pub/**")).await;
    let admin = router.admin();
    eventually(|| admin.listeners("/pub/a", 10).unwrap().1 == 1).await;

    let (listeners, total) = admin.listeners("/pub/a", 10).unwrap();
    assert_eq!(total, 1);
    assert_eq!(listeners[0].session, bob.session_id);
    assert_eq!(listeners[0].pattern, "/pub/**");
    assert_eq!(admin.listeners("/other", 10).unwrap().1, 0);

    let writers = admin.writers("/pub/a", 10).unwrap();
    assert!(!writers.open);
    // Both hold write:/**.
    let ids: Vec<&str> = writers.sessions.iter().map(|s| s.0.as_str()).collect();
    assert!(ids.contains(&alice.session_id.as_str()));
    assert!(ids.contains(&bob.session_id.as_str()));
    assert_eq!(writers.total, 2);
    // Dave may write only /room and /clasp.
    let dave = peer(&router, 3).await;
    let room = admin.writers("/room/x", 10).unwrap();
    assert!(room.sessions.iter().any(|s| s.0 == dave.session_id));
    assert!(!admin
        .writers("/pub/a", 10)
        .unwrap()
        .sessions
        .iter()
        .any(|s| s.0 == dave.session_id));

    let (patterns, distinct) = admin.patterns(10);
    assert_eq!(distinct, 1);
    assert_eq!(patterns[0].holders, 1);
    assert!(admin.listeners("no slash [", 10).is_err());
}

#[tokio::test]
async fn a_conditional_set_applies_only_at_its_revision() {
    let admin = router().admin();
    let first = admin
        .set_if("/pub/c", Value::Int(1), "ops", None)
        .await
        .unwrap();
    let second = admin
        .set_if("/pub/c", Value::Int(2), "ops", Some(first))
        .await
        .unwrap();
    assert!(second > first);
    assert!(matches!(
        admin
            .set_if("/pub/c", Value::Int(3), "ops", Some(first))
            .await,
        Err(AdminError::Refused(_))
    ));
    assert_eq!(
        admin.writer_of("/pub/c", second).as_deref(),
        Some("console:ops")
    );
    assert_eq!(admin.writer_of("/pub/c", first), None);
    assert!(matches!(
        admin.set_if("/pub/*", Value::Int(1), "ops", None).await,
        Err(AdminError::InvalidAddress(_))
    ));
}

#[tokio::test]
async fn a_published_event_reaches_subscribers_and_is_not_stored() {
    let router = router();
    let bob = peer(&router, BOB).await;
    bob.send(subscribe(4, "/pub/**")).await;
    let admin = router.admin();
    eventually(|| admin.listeners("/pub/go", 10).unwrap().1 == 1).await;
    let reached = admin
        .publish("/pub/go", Value::Int(7), "ops")
        .await
        .unwrap();
    assert_eq!(reached, 1);
    sent(&bob, |m| match m {
        Message::Publish(p) if p.address == "/pub/go" => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(admin.params("/pub/go", 10).unwrap().1, 0);
}

#[tokio::test]
async fn check_as_names_the_scope_that_decides() {
    let router = router();
    let dave = peer(&router, 3).await;
    let admin = router.admin();
    let yes = admin
        .check_as(&dave.session_id, CheckAction::Set, "/room/a", None)
        .unwrap()
        .unwrap();
    assert!(yes.allowed);
    assert_eq!(yes.scope.as_deref(), Some("write:/room/**"));
    let no = admin
        .check_as(&dave.session_id, CheckAction::Read, "/pub/a", None)
        .unwrap()
        .unwrap();
    assert!(!no.allowed && no.scope.is_none() && !no.open);
    assert!(admin
        .check_as("nobody", CheckAction::Read, "/a", None)
        .unwrap()
        .is_none());
}

/// Refuses the value 13, naming the writer.
struct Unlucky;

impl crate::WriteValidator for Unlucky {
    fn validate_write(
        &self,
        _: &str,
        value: &Value,
        session: &crate::Session,
        _: &crate::RouterState,
    ) -> Result<(), String> {
        match value {
            Value::Int(13) => Err(format!(
                "{} may not write 13",
                session.subject.as_deref().unwrap_or("?")
            )),
            _ => Ok(()),
        }
    }
}

#[tokio::test]
async fn check_as_puts_a_write_to_the_write_rules() {
    let mut router = router();
    router.set_write_validator(Unlucky);
    let dave = peer(&router, 3).await;
    let admin = router.admin();
    let ask = |v: i64| {
        admin
            .check_as(
                &dave.session_id,
                CheckAction::Set,
                "/room/a",
                Some(&Value::Int(v)),
            )
            .unwrap()
            .unwrap()
    };
    let fine = ask(1);
    assert!(fine.allowed);
    assert_eq!(fine.write_rules, Some(Ok(())));
    let refused = ask(13);
    assert!(!refused.allowed, "the scope allows it, the rules do not");
    assert_eq!(refused.scope.as_deref(), Some("write:/room/**"));
    assert!(matches!(refused.write_rules, Some(Err(ref why)) if why.contains("13")));
    let read = admin
        .check_as(
            &dave.session_id,
            CheckAction::Read,
            "/room/a",
            Some(&Value::Int(13)),
        )
        .unwrap()
        .unwrap();
    assert_eq!(read.write_rules, None, "a read is not a write");
}

#[tokio::test]
async fn the_admin_reads_one_value() {
    let router = router();
    let admin = router.admin();
    assert_eq!(admin.value("/room/a"), None);
    admin
        .set_if("/room/a", Value::Int(7), "test", None)
        .await
        .unwrap();
    assert_eq!(admin.value("/room/a"), Some(Value::Int(7)));
}

#[tokio::test]
async fn disconnecting_holders_closes_only_sessions_with_that_token() {
    let router = router();
    let alice = peer(&router, ALICE).await;
    let bob = peer(&router, BOB).await;
    let admin = router.admin();
    let alice_token = GRANTS[ALICE].token;
    let closed = admin
        .disconnect_holders(|t| t == alice_token, "key revoked")
        .await;
    assert_eq!(closed, 1);
    assert!(admin.session(&alice.session_id).is_none());
    assert!(admin.session(&bob.session_id).is_some());
}
