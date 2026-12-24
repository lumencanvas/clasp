//! GET answers with the router's current value. The client may answer from
//! its cache only while a subscription keeps that value current: the router
//! sends changes only to subscribers, so a value cached any other way (the
//! snapshot after WELCOME, an earlier GET) goes stale.

use clasp_client::Clasp;
use clasp_core::Value;
use clasp_test_utils::TestRouter;
use std::time::Duration;

async fn settle() {
    tokio::time::sleep(Duration::from_millis(100)).await;
}

#[tokio::test]
async fn get_of_an_unsubscribed_address_sees_a_later_write() {
    let router = TestRouter::start().await;
    let writer = Clasp::connect_to(&router.url()).await.unwrap();
    writer.set("/fresh/x", 1).await.unwrap();
    settle().await;

    // Connects with /fresh/x = 1 in its WELCOME snapshot.
    let reader = Clasp::connect_to(&router.url()).await.unwrap();
    settle().await;
    assert_eq!(reader.get("/fresh/x").await.unwrap(), Value::Int(1));

    writer.set("/fresh/x", 2).await.unwrap();
    settle().await;
    assert_eq!(reader.get("/fresh/x").await.unwrap(), Value::Int(2));
}

#[tokio::test]
async fn get_of_a_subscribed_address_answers_from_the_cache() {
    let router = TestRouter::start().await;
    let writer = Clasp::connect_to(&router.url()).await.unwrap();
    let reader = Clasp::connect_to(&router.url()).await.unwrap();
    reader.subscribe("/fresh/**", |_, _| {}).await.unwrap();
    writer.set("/fresh/y", 1).await.unwrap();
    settle().await;
    writer.set("/fresh/y", 2).await.unwrap();
    settle().await;
    assert_eq!(reader.get("/fresh/y").await.unwrap(), Value::Int(2));
    // Kept current by the subscription, so no round trip is needed.
    assert_eq!(reader.cached("/fresh/y"), Some(Value::Int(2)));
}

#[tokio::test]
async fn a_subscription_with_epsilon_does_not_keep_the_cache_current() {
    let router = TestRouter::start().await;
    let writer = Clasp::connect_to(&router.url()).await.unwrap();
    let reader = Clasp::connect_to(&router.url()).await.unwrap();
    reader
        .subscribe_with(
            "/fresh/**",
            clasp_client::SubscribeLimits::epsilon(0.5),
            |_, _| {},
        )
        .await
        .unwrap();
    writer.set("/fresh/z", 1.0).await.unwrap();
    settle().await;
    // Closer than epsilon to the last value sent: the router skips it.
    writer.set("/fresh/z", 1.1).await.unwrap();
    settle().await;
    assert_eq!(reader.cached("/fresh/z"), Some(Value::Float(1.0)));
    assert_eq!(reader.get("/fresh/z").await.unwrap(), Value::Float(1.1));
}
