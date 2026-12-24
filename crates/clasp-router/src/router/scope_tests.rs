//! What a token's scopes let a session read, announce and write.

use super::peer_harness::*;
use super::*;
use clasp_core::SubscribeMessage;

/// Addresses in every SNAPSHOT `peer` has been sent.
fn snapshot_addresses(peer: &Peer) -> Vec<String> {
    let mut addresses: Vec<String> = peer
        .sent
        .lock()
        .iter()
        .filter_map(|m| match m {
            Message::Snapshot(s) => Some(s.params.iter().map(|p| p.address.clone())),
            _ => None,
        })
        .flatten()
        .collect();
    addresses.sort();
    addresses
}

fn signal(address: &str, signal_type: clasp_core::SignalType) -> clasp_core::SignalDefinition {
    clasp_core::SignalDefinition {
        address: address.to_string(),
        signal_type,
        datatype: None,
        access: None,
        meta: None,
    }
}

fn announce(signals: Vec<clasp_core::SignalDefinition>) -> Message {
    Message::Announce(clasp_core::AnnounceMessage {
        namespace: "/ns".to_string(),
        signals,
        meta: None,
    })
}

fn acks(peer: &Peer) -> usize {
    peer.sent
        .lock()
        .iter()
        .filter(|m| matches!(m, Message::Ack(_)))
        .count()
}

fn set_msg(address: &str) -> Message {
    Message::Set(clasp_core::SetMessage {
        address: address.to_string(),
        value: clasp_core::Value::Int(1),
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

/// A subscription wider than the token's read scope is refused, even when
/// the scope matches the pattern as if it were an address.
#[tokio::test]
async fn a_subscription_wider_than_the_read_scope_is_refused() {
    let router = authenticated_router(&[(TOKEN_A, "read:/public/*", None)]);
    let seed: SessionId = "seed".to_string();
    router
        .state
        .set(
            "/public/x/private",
            clasp_core::Value::Int(1),
            &seed,
            None,
            false,
            false,
            None,
        )
        .unwrap();
    let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    let subscribe = |id: u32, pattern: &str| {
        Message::Subscribe(clasp_core::SubscribeMessage {
            id,
            pattern: pattern.to_string(),
            types: vec![],
            options: None,
        })
    };

    let refused = |pattern: &str| {
        peer.sent.lock().iter().any(|m| {
            matches!(m, Message::Error(e) if e.code == 301 && e.address.as_deref() == Some(pattern))
        })
    };

    // `x**` is one segment to the trie, but its snapshot and replay are
    // expanded by glob_match, where it crosses segments.
    for (id, pattern) in [(1, "/public/**"), (3, "/public/x**")] {
        peer.send(subscribe(id, pattern)).await;
        assert!(eventually(|| refused(pattern)).await, "{pattern}");
    }
    assert_eq!(router.subscriptions.len(), 0);
    assert!(snapshot_addresses(&peer).is_empty(), "nothing leaked");

    peer.send(subscribe(2, "/public/*")).await;
    assert!(eventually(|| router.subscriptions.len() == 1).await);
}

/// A REPLAY pattern wider than the token's read scope is refused.
#[cfg(feature = "journal")]
#[tokio::test]
async fn a_replay_wider_than_the_read_scope_is_refused() {
    let router = authenticated_router(&[(TOKEN_A, "read:/public/*", None)]);
    let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    let replay = |pattern: &str| {
        Message::Replay(clasp_core::ReplayMessage {
            pattern: pattern.to_string(),
            from: None,
            to: None,
            limit: None,
            types: vec![],
        })
    };
    let refused = |pattern: &str| {
        peer.sent.lock().iter().any(|m| {
            matches!(m, Message::Error(e) if e.code == 301 && e.address.as_deref() == Some(pattern))
        })
    };

    for pattern in ["/public/**", "/public/x**"] {
        peer.send(replay(pattern)).await;
        assert!(eventually(|| refused(pattern)).await, "{pattern}");
    }

    peer.send(replay("/public/*")).await;
    peer.send(Message::Ping).await;
    assert!(eventually(|| peer.sent.lock().iter().any(|m| matches!(m, Message::Pong))).await);
    assert!(!refused("/public/*"));
}

/// A federation peer may declare only namespaces its read scope covers,
/// however wide its federation scope.
#[cfg(feature = "federation")]
#[tokio::test]
async fn a_namespace_wider_than_the_read_scope_is_refused() {
    let router = authenticated_router(&[(TOKEN_A, "read:/site-a/*,federation:/**", None)]);
    let peer = Peer::connect_with(
        &router,
        vec!["federation".to_string()],
        Some(TOKEN_A.to_string()),
    )
    .await;
    let declare = |pattern: &str| {
        Message::FederationSync(clasp_core::FederationSyncMessage {
            op: clasp_core::FederationOp::DeclareNamespaces,
            patterns: vec![pattern.to_string()],
            revisions: std::collections::HashMap::new(),
            since_revision: None,
            origin: Some("site-a".to_string()),
        })
    };

    peer.send(declare("/site-a/**")).await;
    assert!(eventually(|| last_error(&peer) == Some(403)).await);
    assert_eq!(router.subscriptions.len(), 0);

    peer.send(declare("/site-a/*")).await;
    assert!(eventually(|| router.subscriptions.len() == 1).await);
}

/// Each announced signal needs a scope that may write it, signal type
/// included; one without refuses the whole announcement.
#[tokio::test]
async fn an_announcement_needs_a_write_scope_for_each_signal() {
    use clasp_core::SignalType;
    let router = authenticated_router(&[(TOKEN_A, "write[param]:/mine/**,read:/**", None)]);
    let peer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    let refused_at = |address: &str| {
        peer.sent.lock().iter().any(|m| {
            matches!(m, Message::Error(e) if e.code == 301 && e.address.as_deref() == Some(address))
        })
    };

    peer.send(announce(vec![
        signal("/mine/level", SignalType::Param),
        signal("/mine/hit", SignalType::Event),
    ]))
    .await;
    assert!(eventually(|| refused_at("/mine/hit")).await);
    assert_eq!(router.state.signal_count(), 0, "none of it registered");

    peer.send(announce(vec![signal("/theirs/level", SignalType::Param)]))
        .await;
    assert!(eventually(|| refused_at("/theirs/level")).await);

    peer.send(announce(vec![signal("/mine/level", SignalType::Param)]))
        .await;
    assert!(eventually(|| acks(&peer) == 1).await);
    assert_eq!(router.state.signal_count(), 1);
}

/// QUERY answers with the announced signals the token may read only.
#[tokio::test]
async fn a_query_returns_only_signals_the_token_may_read() {
    use clasp_core::SignalType;
    let router = authenticated_router(&[
        (TOKEN_A, "read:/public/**", None),
        (TOKEN_B, "admin:/**", None),
    ]);
    assert!(router.state.register_signals(vec![
        signal("/public/level", SignalType::Param),
        signal("/secret/level", SignalType::Param),
    ]));
    let addresses = |peer: &Peer| {
        peer.sent.lock().iter().rev().find_map(|m| match m {
            Message::Result(r) => {
                let mut found: Vec<String> = r.signals.iter().map(|s| s.address.clone()).collect();
                found.sort();
                Some(found)
            }
            _ => None,
        })
    };
    let query = Message::Query(clasp_core::QueryMessage {
        pattern: "/**".to_string(),
    });

    let reader = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    reader.send(query.clone()).await;
    assert!(eventually(|| addresses(&reader).is_some()).await);
    assert_eq!(addresses(&reader).unwrap(), vec!["/public/level"]);

    let admin = Peer::connect_with_token(&router, Some(TOKEN_B.to_string())).await;
    admin.send(query).await;
    assert!(eventually(|| addresses(&admin).is_some()).await);
    assert_eq!(
        addresses(&admin).unwrap(),
        vec!["/public/level", "/secret/level"]
    );
}

/// An announcement past the registry's limit gets ERROR 429.
#[tokio::test]
async fn an_announcement_past_the_signal_limit_is_refused() {
    use clasp_core::SignalType;
    let router = Router::new(RouterConfig {
        state_config: crate::state::RouterStateConfig {
            max_signals: Some(1),
            ..Default::default()
        },
        ..RouterConfig::default()
    });
    let peer = Peer::connect(&router).await;

    peer.send(announce(vec![
        signal("/a", SignalType::Param),
        signal("/b", SignalType::Param),
    ]))
    .await;
    assert!(eventually(|| last_error(&peer) == Some(429)).await);
    assert_eq!(router.state.signal_count(), 0);

    peer.send(announce(vec![signal("/a", SignalType::Param)]))
        .await;
    assert!(eventually(|| acks(&peer) == 1).await);
}

/// The snapshot that follows WELCOME holds only what the token may read,
/// by the rule SUBSCRIBE applies: a read or admin scope, not a write
/// scope. It used to hold every parameter on the router.
#[tokio::test]
async fn the_connect_snapshot_holds_only_what_the_token_may_read() {
    let router = authenticated_router(&[
        (TOKEN_A, "read:/public/**,write:/drafts/**", None),
        (TOKEN_B, "admin:/**", None),
    ]);
    let seed: SessionId = "seed".to_string();
    for address in ["/public/a", "/drafts/b", "/secret/c"] {
        router
            .state
            .set(
                address,
                clasp_core::Value::Int(1),
                &seed,
                None,
                false,
                false,
                None,
            )
            .unwrap();
    }

    let scoped = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;
    assert_eq!(snapshot_addresses(&scoped), ["/public/a"]);

    let admin = Peer::connect_with_token(&router, Some(TOKEN_B.to_string())).await;
    assert_eq!(
        snapshot_addresses(&admin),
        ["/drafts/b", "/public/a", "/secret/c"]
    );
}

/// A write scope limited to signal types holds on every write path: a
/// SET is a param, a PUBLISH has the type it declares (event if none),
/// and a BUNDLE with any part outside the scopes is refused whole.
#[tokio::test]
async fn write_scopes_limited_to_signal_types_are_enforced() {
    let router = authenticated_router(&[
        (
            TOKEN_A,
            "write[event|stream]:/in/**,write[param]:/mix/**",
            None,
        ),
        (TOKEN_B, "read:/**", None),
    ]);
    let reader = Peer::connect_with_token(&router, Some(TOKEN_B.to_string())).await;
    reader
        .send(Message::Subscribe(SubscribeMessage {
            id: 1,
            pattern: "/**".to_string(),
            types: vec![],
            options: None,
        }))
        .await;
    assert!(eventually(|| router.subscriptions.len() == 1).await);
    let writer = Peer::connect_with_token(&router, Some(TOKEN_A.to_string())).await;

    // Allowed: each must arrive without an error
    writer.send(set_msg("/mix/a")).await;
    writer.send(publish_as("/in/untyped", None)).await;
    writer
        .send(publish_as("/in/event", Some(SignalType::Event)))
        .await;
    writer
        .send(publish_as("/in/stream", Some(SignalType::Stream)))
        .await;
    writer
        .send(Message::Bundle(clasp_core::BundleMessage {
            timestamp: None,
            messages: vec![
                set_msg("/mix/bundled"),
                publish_as("/in/bundled", Some(SignalType::Event)),
            ],
        }))
        .await;
    assert!(eventually(|| router.state().get("/mix/bundled").is_some()).await);
    assert!(eventually(|| published(&reader).len() == 4).await);
    assert!(router.state().get("/mix/a").is_some());
    assert_eq!(errors(&writer), 0, "allowed writes were refused");

    // Refused: a param where only events and streams may go, a type the
    // scope does not list, an event where only params may go
    writer.send(set_msg("/in/a")).await;
    writer
        .send(publish_as("/in/gesture", Some(SignalType::Gesture)))
        .await;
    writer.send(publish_as("/mix/event", None)).await;
    writer
        .send(Message::Bundle(clasp_core::BundleMessage {
            timestamp: None,
            messages: vec![
                set_msg("/mix/refused"),
                publish_as("/in/refused", Some(SignalType::Timeline)),
            ],
        }))
        .await;
    let refused = eventually(|| errors(&writer) == 4).await;
    let codes: Vec<(u16, String)> = writer
        .sent
        .lock()
        .iter()
        .filter_map(|m| match m {
            Message::Error(e) => Some((e.code, e.message.clone())),
            _ => None,
        })
        .collect();
    assert!(refused, "expected four refusals, got {codes:?}");
    assert!(router.state().get("/in/a").is_none());
    assert!(router.state().get("/mix/refused").is_none());
    let seen = published(&reader);
    assert_eq!(
        seen.len(),
        4,
        "refused publishes reached a subscriber: {seen:?}"
    );
}
