//! `Clasp::close` writes what is already queued before it closes the
//! connection. `set` returns once its frame is queued, and `close` used to
//! close the transport at once, so the last values a program set before it
//! closed never reached the router.

use clasp_client::Clasp;
use clasp_core::Value;
use clasp_test_utils::TestRouter;

#[tokio::test]
async fn close_sends_every_queued_set_first() {
    let router = TestRouter::start().await;

    let writer = Clasp::connect_to(&router.url())
        .await
        .expect("writer connects");
    const LAST: i64 = 2_000;
    for i in 1..=LAST {
        writer.set("/flush/value", i).await.expect("set queued");
    }
    writer.close().await;

    let reader = Clasp::connect_to(&router.url())
        .await
        .expect("reader connects");
    let value = reader
        .get("/flush/value")
        .await
        .expect("value on the router");
    assert_eq!(value, Value::Int(LAST), "the last sets were lost on close");
    reader.close().await;
}
