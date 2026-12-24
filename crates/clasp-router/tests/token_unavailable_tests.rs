//! A token the validator cannot check right now is answered with ERROR 503,
//! which clients retry, not 300, which they take as final.

use clasp_core::security::{TokenValidator, ValidationResult};
use clasp_core::{codec, HelloMessage, Message, SecurityMode};
use clasp_router::{Router, RouterConfig};
use clasp_test_utils::TestRouter;
use clasp_transport::{
    Transport, TransportEvent, TransportReceiver, TransportSender, WebSocketTransport,
};
use std::time::Duration;

struct StoreDown;

impl TokenValidator for StoreDown {
    fn validate(&self, _token: &str) -> ValidationResult {
        ValidationResult::Unavailable("store error: database is locked".to_string())
    }
    fn name(&self) -> &str {
        "store-down"
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[tokio::test]
async fn a_token_that_cannot_be_checked_gets_503() {
    let router = Router::new(RouterConfig {
        security_mode: SecurityMode::Authenticated,
        ..RouterConfig::default()
    })
    .with_validator(StoreDown);
    let router = TestRouter::start_with_router(router).await;

    let (sender, mut receiver) = WebSocketTransport::connect(&router.url()).await.unwrap();
    let hello = Message::Hello(HelloMessage {
        version: 2,
        name: "raw".to_string(),
        features: vec![],
        capabilities: None,
        token: Some("ent_anything".to_string()),
    });
    sender.send(codec::encode(&hello).unwrap()).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while let Ok(Some(event)) = tokio::time::timeout_at(deadline, receiver.recv()).await {
        if let TransportEvent::Data(data) = event {
            match codec::decode(&data).unwrap().0 {
                Message::Error(e) => {
                    assert_eq!(e.code, 503, "{}", e.message);
                    return;
                }
                other => panic!("expected an ERROR, got {other:?}"),
            }
        }
    }
    panic!("no ERROR");
}
