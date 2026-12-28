//! How a hosted bridge reaches the router: a client over an in-process
//! connection, with a token for its namespace when the relay checks tokens.

use std::sync::Arc;

use clasp_bridge_host::{bridge_features, BridgeTokens, Connect, Identity};
use clasp_client::{Clasp, Dialer};
use clasp_router::Router;

/// Clients for the bridges, connected to `router`.
pub(super) fn connect(router: Arc<Router>, tokens: Option<Arc<BridgeTokens>>) -> Connect {
    Arc::new(move |who: Identity| {
        let router = Arc::clone(&router);
        let tokens = tokens.clone();
        Box::pin(async move {
            let dial = Dialer::new(move || {
                let opened = router.connect_local();
                async move { opened }
            });
            let mut builder = Clasp::builder("local")
                .name(&format!("bridge {}", who.id))
                .features(bridge_features())
                .reconnect_interval(1000)
                .dialer(dial);
            if let Some(tokens) = &tokens {
                builder = builder.token(&tokens.issue(&who.id, &who.namespace)?);
            }
            let client = Arc::new(builder.connect().await.map_err(|e| e.to_string())?);
            client.start_reconnect_loop();
            Ok(client)
        })
    })
}
