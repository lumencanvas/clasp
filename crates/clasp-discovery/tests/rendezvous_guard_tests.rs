//! Who may change a rendezvous registration, and the limits on registering.

#![cfg(feature = "rendezvous")]

use clasp_core::security::{CpskValidator, TokenInfo};
use clasp_discovery::rendezvous::{
    DeviceRegistration, RendezvousClient, RendezvousConfig, RendezvousServer,
};
use reqwest::StatusCode;
use std::sync::Arc;
use std::time::Duration;

async fn start(server: RendezvousServer) -> (String, tokio::task::JoinHandle<()>) {
    let port = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let serving = addr.clone();
    let handle = tokio::spawn(async move {
        let _ = server.serve(&serving).await;
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    (format!("http://{addr}"), handle)
}

fn device(name: &str) -> DeviceRegistration {
    DeviceRegistration {
        name: name.to_string(),
        endpoints: [("ws".to_string(), "ws://device.local:7330".to_string())].into(),
        ..Default::default()
    }
}

/// Discovery shows device ids, so an id alone must not unregister or
/// refresh a device; only its registrant's secret does.
#[tokio::test]
async fn only_the_registrant_can_unregister_or_refresh() {
    let (url, server) = start(RendezvousServer::new(RendezvousConfig::default())).await;
    let owner = RendezvousClient::new(&url);
    let other = RendezvousClient::new(&url);
    let registered = owner.register(device("owned")).await.unwrap();
    assert!(!registered.secret.is_empty());

    let id = other.discover(None).await.unwrap()[0].id.clone();
    assert_eq!(id, registered.id);
    assert!(!other.unregister(&id).await.unwrap());
    assert!(!other.refresh(&id).await.unwrap());

    // The raw API with a wrong secret: 404, as for no such device.
    let http = reqwest::Client::new();
    let status = http
        .delete(format!("{url}/api/v1/unregister/{id}"))
        .bearer_auth("not-the-secret")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(other.discover(None).await.unwrap().len(), 1);

    assert!(owner.refresh(&id).await.unwrap());
    assert!(owner.unregister(&id).await.unwrap());
    assert!(other.discover(None).await.unwrap().is_empty());
    server.abort();
}

#[tokio::test]
async fn registrations_are_capped_per_source() {
    let config = RendezvousConfig {
        max_devices_per_source: 3,
        ..Default::default()
    };
    let (url, server) = start(RendezvousServer::new(config)).await;
    let client = RendezvousClient::new(&url);
    for i in 0..3 {
        client.register(device(&format!("d{i}"))).await.unwrap();
    }
    let refused = client.register(device("d3")).await.unwrap_err();
    assert_eq!(refused.status(), Some(StatusCode::TOO_MANY_REQUESTS));
    server.abort();
}

#[tokio::test]
async fn an_oversized_registration_is_refused() {
    let (url, server) = start(RendezvousServer::new(RendezvousConfig::default())).await;
    let client = RendezvousClient::new(&url);
    let mut big = device("big");
    big.metadata.insert("blob".into(), "x".repeat(8 * 1024));
    let refused = client.register(big).await.unwrap_err();
    assert_eq!(refused.status(), Some(StatusCode::PAYLOAD_TOO_LARGE));
    assert!(client.discover(None).await.unwrap().is_empty());
    server.abort();
}

#[tokio::test]
async fn with_a_validator_registering_and_discovering_need_a_token() {
    let token = "cpsk_rendezvousrendezvousrendezvous12";
    let cpsk = CpskValidator::new();
    cpsk.register(token.to_string(), TokenInfo::new(token.to_string(), vec![]));
    let server = RendezvousServer::new(RendezvousConfig::default()).with_validator(Arc::new(cpsk));
    let (url, server) = start(server).await;

    let anonymous = RendezvousClient::new(&url);
    let refused = anonymous.register(device("anon")).await.unwrap_err();
    assert_eq!(refused.status(), Some(StatusCode::UNAUTHORIZED));
    let refused = anonymous.discover(None).await.unwrap_err();
    assert_eq!(refused.status(), Some(StatusCode::UNAUTHORIZED));
    let wrong = RendezvousClient::new(&url).with_token("cpsk_wrong");
    assert!(wrong.register(device("wrong")).await.is_err());

    let member = RendezvousClient::new(&url).with_token(token);
    let registered = member.register(device("member")).await.unwrap();
    assert_eq!(member.discover(None).await.unwrap().len(), 1);
    assert!(member.unregister(&registered.id).await.unwrap());
    server.abort();
}
