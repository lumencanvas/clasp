//! `Clasp::close` closes the connection, so the router ends the session at
//! once instead of when it times out. The receive task kept a handle to
//! the send channel, so the socket stayed open after `close`.

use clasp_client::Clasp;
use clasp_router::RouterConfig;
use clasp_test_utils::TestRouter;
use std::time::Duration;
use tokio::time::timeout;

#[tokio::test]
async fn close_frees_the_session_on_the_router() {
    let router = TestRouter::start_with_config(RouterConfig {
        max_sessions: 1,
        ..Default::default()
    })
    .await;

    let first = Clasp::connect_to(&router.url())
        .await
        .expect("first connects");
    first.close().await;
    assert!(!first.is_connected());

    let mut second = None;
    for _ in 0..40 {
        if let Ok(Ok(client)) =
            timeout(Duration::from_secs(1), Clasp::connect_to(&router.url())).await
        {
            second = Some(client);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        second.is_some(),
        "the closed client still holds its session"
    );
}
