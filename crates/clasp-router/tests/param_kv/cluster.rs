//! Pods sharing one set of param buckets, for the key-value tests. Each
//! test gets buckets, a namespace and pod ids of its own.

#![allow(dead_code)]

use clasp_bus::{async_nats, NatsSignalBus, ParamKv, ParamKvConfig};
use clasp_client::Clasp;
use clasp_core::Value;
use clasp_router::{Router, RouterConfig, RouterStateConfig};
use clasp_test_utils::{wait_for, TestRouter};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const WAIT: Duration = Duration::from_secs(10);

pub fn nats_url() -> String {
    std::env::var("TEST_NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".to_string())
}

/// Buckets, a namespace and pod ids of its own per test.
pub struct Cluster {
    pub tag: String,
    pub kv: Arc<ParamKv>,
}

impl Cluster {
    pub async fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let tag = format!(
            "{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        );
        let client = async_nats::connect(nats_url()).await.expect("NATS");
        let kv = ParamKv::open(
            client,
            ParamKvConfig {
                prefix: format!("clasp-params-rt-{tag}"),
                memory: true,
                ..Default::default()
            },
        )
        .await
        .expect("buckets");
        Self {
            tag,
            kv: Arc::new(kv),
        }
    }

    /// An address in this test's namespace.
    pub fn addr(&self, rest: &str) -> String {
        format!("/kv{}/{rest}", self.tag.replace('-', "_"))
    }

    pub async fn pod(&self, name: &str) -> TestRouter {
        self.pod_with(name, RouterStateConfig::default()).await
    }

    pub async fn pod_with(&self, name: &str, state_config: RouterStateConfig) -> TestRouter {
        TestRouter::start_with_shared_router(self.router(name, state_config).await).await
    }

    pub async fn router(&self, name: &str, state_config: RouterStateConfig) -> Arc<Router> {
        Arc::new(self.builder(name, state_config).await)
    }

    /// A pod's router before it is served, to set more on it.
    pub async fn builder(&self, name: &str, state_config: RouterStateConfig) -> Router {
        let name = format!("{name}-{}", self.tag);
        let (bus, inbound) = NatsSignalBus::connect(&nats_url(), &name)
            .await
            .expect("NATS bus");
        Router::new(RouterConfig {
            rate_limit_burst: 0,
            rate_limiting_enabled: false,
            state_config,
            ..Default::default()
        })
        .with_pod_id(&name)
        .with_signal_bus(Arc::new(bus), inbound)
        .with_bus_state_sync(false)
        .with_param_kv(Arc::clone(&self.kv))
    }

    /// Wait until the buckets hold `value` for `address`.
    pub async fn stored(&self, address: &str, value: Value) -> bool {
        wait_for(
            || async {
                let Ok(Some(stored)) = self.kv.get(address).await else {
                    return false;
                };
                matches!(
                    clasp_core::codec::decode(&stored.frame),
                    Ok((clasp_core::Message::Set(set), _)) if set.value == value
                )
            },
            Duration::from_millis(20),
            WAIT,
        )
        .await
    }

    /// Wait until the buckets hold nothing for `address`.
    pub async fn expired(&self, address: &str) -> bool {
        wait_for(
            || async { matches!(self.kv.get(address).await, Ok(None)) },
            Duration::from_millis(100),
            WAIT,
        )
        .await
    }

    pub async fn remove(self) {
        let client = async_nats::connect(nats_url()).await.unwrap();
        let context = async_nats::jetstream::new(client);
        for name in self.kv.bucket_names() {
            let _ = context.delete_key_value(name).await;
        }
    }
}

pub async fn client(pod: &TestRouter) -> Clasp {
    pod.connect_client().await.expect("client")
}
