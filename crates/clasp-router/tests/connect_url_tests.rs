//! What a client may put in the URL it connects to. A load balancer can
//! send the clients of one namespace to one pod by hashing on a query
//! parameter (see "Namespace affinity" in the cluster guide), so the router
//! must take any path and query.

use clasp_client::Clasp;
use clasp_core::Value;
use clasp_test_utils::TestRouter;

#[tokio::test]
async fn a_url_with_a_path_and_query_connects() {
    let router = TestRouter::start().await;
    // `host:port?ns=x` has an empty path, which URL parsing makes `/`.
    for suffix in ["?ns=studio-a", "/?ns=studio-a", "/clasp?ns=studio-a&v=5"] {
        let url = format!("{}{}", router.url().trim_end_matches('/'), suffix);
        let client = Clasp::connect_to(&url)
            .await
            .unwrap_or_else(|e| panic!("{url}: {e}"));
        client.set("/studio-a/level", 1).await.unwrap();
        assert_eq!(client.get("/studio-a/level").await.unwrap(), Value::Int(1));
    }
}
