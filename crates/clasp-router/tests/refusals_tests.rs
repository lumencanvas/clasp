//! What clients are told no shows on the admin handle: refused handshakes
//! with the name the client gave, and a session's refused writes with the
//! address and code, both counted router wide.

use clasp_client::Clasp;
use clasp_core::security::{Scope, TokenInfo, TokenValidator, ValidationResult};
use clasp_core::{codec, HelloMessage, Message, SecurityMode};
use clasp_router::{Router, RouterConfig};
use clasp_test_utils::TestRouter;
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};
use std::time::Duration;

/// Knows one token, which may read everything and write nothing.
struct Reader;

impl TokenValidator for Reader {
    fn validate(&self, token: &str) -> ValidationResult {
        if token == "reader" {
            let scopes = vec![Scope::parse("read:/**").unwrap()];
            ValidationResult::Valid(TokenInfo::new(token.to_string(), scopes))
        } else {
            ValidationResult::Invalid("unknown key".to_string())
        }
    }
    fn name(&self) -> &str {
        "reader"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn authenticated() -> Router {
    Router::new(RouterConfig {
        security_mode: SecurityMode::Authenticated,
        ..RouterConfig::default()
    })
    .with_validator(Reader)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "timed out: {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_refused_handshake_is_kept_with_its_name() {
    let router = authenticated();
    let admin = router.admin();
    let router = TestRouter::start_with_router(router).await;

    let (sender, mut receiver) = WebSocketTransport::connect(&router.url()).await.unwrap();
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: "sensor-3".to_string(),
        features: vec![],
        capabilities: None,
        token: Some("cpsk_wrong".to_string()),
    });
    sender.send(codec::encode(&hello).unwrap()).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while let Ok(Some(event)) = tokio::time::timeout_at(deadline, receiver.recv()).await {
        if matches!(event, TransportEvent::Data(_)) {
            break;
        }
    }

    let hellos = admin.refused_hellos();
    assert_eq!(hellos.len(), 1);
    assert_eq!(hellos[0].name, "sensor-3");
    assert_eq!(hellos[0].refusal.code, 300);
    assert!(
        hellos[0].refusal.message.contains("unknown key"),
        "{}",
        hellos[0].refusal.message
    );
    assert_eq!(hellos[0].peer.map(|p| p.transport), Some("websocket"));
    let counts: Vec<_> = admin
        .refusals()
        .into_iter()
        .map(|c| (c.code, c.count))
        .collect();
    assert_eq!(counts, [(300, 1)]);
}

#[tokio::test]
async fn a_refused_write_counts_on_its_session() {
    let router = authenticated();
    let admin = router.admin();
    let router = TestRouter::start_with_router(router).await;

    let client = Clasp::builder(&router.url())
        .name("dashboard")
        .token("reader")
        .connect()
        .await
        .unwrap();
    let _ = client.set("/lights/level", 0.5).await;

    until("the refusal is counted", || {
        admin.sessions().iter().any(|s| s.refused == 1)
    })
    .await;
    let session = admin
        .sessions()
        .into_iter()
        .find(|s| s.name == "dashboard")
        .unwrap();
    let last = session.last_refusal.expect("a last refusal");
    assert_eq!(last.address.as_deref(), Some("/lights/level"));
    let counts = admin.refusals();
    assert_eq!(counts.len(), 1);
    assert_eq!((counts[0].code, counts[0].count), (last.code, 1));
    assert_eq!(counts[0].last_message, last.message);
    assert!(admin.refused_hellos().is_empty());
}
