//! What the router says about itself in WELCOME, kept per connection.

use clasp_client::Clasp;
use clasp_test_utils::TestRouter;

#[test]
fn server_is_none_before_connecting() {
    let unconnected = Clasp::new("ws://127.0.0.1:1", "c".into(), vec![], None, false, 1000);
    assert_eq!(unconnected.server(), None);
}

#[tokio::test]
async fn server_holds_the_routers_welcome() {
    let router = TestRouter::start().await;
    let client = Clasp::connect_to(&router.url()).await.unwrap();
    let server = client.server().expect("connected");
    assert!(!server.name.is_empty());
    assert_eq!(server.version, clasp_core::PROTOCOL_VERSION);
    assert!(server.has("getid"), "{:?}", server.features);
    // The test router keeps no event log.
    assert!(!server.has("resume"), "{:?}", server.features);
    client.close().await;
}
