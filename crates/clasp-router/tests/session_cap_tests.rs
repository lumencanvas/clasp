//! `max_sessions` holds under concurrent connects. The cap used to compare
//! the number of sessions, which a connection only joins after its HELLO,
//! so connections that arrived together all passed it.

use clasp_client::Clasp;
use clasp_router::RouterConfig;
use clasp_test_utils::TestRouter;
use std::time::Duration;
use tokio::time::timeout;

const MAX: usize = 3;

async fn connect(url: String) -> Option<Clasp> {
    match timeout(Duration::from_secs(3), Clasp::connect_to(&url)).await {
        Ok(Ok(client)) if client.session_id().is_some() => Some(client),
        _ => None,
    }
}

async fn connect_many(url: &str, n: usize) -> Vec<Clasp> {
    let tasks: Vec<_> = (0..n)
        .map(|_| tokio::spawn(connect(url.to_string())))
        .collect();
    let mut clients = Vec::new();
    for task in tasks {
        if let Some(client) = task.await.unwrap() {
            clients.push(client);
        }
    }
    clients
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_connects_do_not_overshoot_the_cap() {
    let router = TestRouter::start_with_config(RouterConfig {
        max_sessions: MAX,
        ..Default::default()
    })
    .await;

    let clients = connect_many(&router.url(), 20).await;
    assert_eq!(clients.len(), MAX, "sessions past max_sessions");

    // A closed connection frees its place.
    let mut clients = clients;
    clients.pop().unwrap().close().await;
    let mut again = None;
    for _ in 0..50 {
        if let Some(client) = connect(router.url()).await {
            again = Some(client);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(again.is_some(), "a freed place is not given out again");
    assert!(
        connect(router.url()).await.is_none(),
        "one more than the cap"
    );
}
