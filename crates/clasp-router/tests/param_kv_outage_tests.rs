//! Routers keeping params in NATS key-value buckets through NATS trouble: the
//! server restarting, the buckets missing for a while, one pod cut off.
//!
//! Ignored by default. Each test runs its own `nats-server` (2.11 or later,
//! from `PATH` or `TEST_NATS_SERVER`) with file storage. A pod opens the
//! buckets on its own bus connection, as the relay does. To run:
//!
//! ```bash
//! cargo test -p clasp-router --features nats --test param_kv_outage_tests -- --ignored
//! ```

#![cfg(feature = "nats")]

#[path = "support/raw_set.rs"]
mod raw_set;

use clasp_bus::{async_nats, NatsSignalBus, ParamKv, ParamKvConfig};
use clasp_client::Clasp;
use clasp_core::address::Pattern;
use clasp_core::{Message, SetMessage, Value};
use clasp_router::{Router, RouterConfig};
use clasp_test_utils::{wait_for, TestRouter, ValueCollector};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Long enough for the NATS clients' reconnect backoff after a restart.
const WAIT: Duration = Duration::from_secs(30);

/// A `nats-server` with JetStream on a port and store of its own.
struct NatsServer {
    port: u16,
    store: PathBuf,
    child: Option<Child>,
}

impl NatsServer {
    fn start() -> Self {
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("free port")
            .port();
        let store =
            std::env::temp_dir().join(format!("clasp-kv-outage-{}-{port}", std::process::id()));
        let mut server = Self {
            port,
            store,
            child: None,
        };
        server.resume();
        server
    }

    fn url(&self) -> String {
        format!("nats://127.0.0.1:{}", self.port)
    }

    /// Start the server process again on the same port and store.
    fn resume(&mut self) {
        let bin = std::env::var("TEST_NATS_SERVER").unwrap_or_else(|_| "nats-server".into());
        let child = Command::new(bin)
            .args(["-js", "-a", "127.0.0.1", "-p"])
            .arg(self.port.to_string())
            .arg("-sd")
            .arg(&self.store)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("nats-server on PATH or in TEST_NATS_SERVER");
        self.child = Some(child);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::net::TcpStream::connect(("127.0.0.1", self.port)).is_err() {
            assert!(
                std::time::Instant::now() < deadline,
                "nats-server did not start"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Stop the server process; the store stays.
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for NatsServer {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.store);
    }
}

async fn open_kv(url: &str) -> Arc<ParamKv> {
    let client = async_nats::connect(url).await.expect("NATS");
    let kv = ParamKv::open(client, ParamKvConfig::default())
        .await
        .expect("buckets");
    Arc::new(kv)
}

/// A TCP proxy in front of the NATS server that can cut every connection
/// through it and refuse new ones, as if the pod behind it lost its network.
struct CutProxy {
    port: u16,
    cut: Arc<AtomicBool>,
    links: Arc<Mutex<Vec<tokio::task::AbortHandle>>>,
}

impl CutProxy {
    async fn start(upstream: u16) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("proxy port");
        let port = listener.local_addr().expect("proxy address").port();
        let cut = Arc::new(AtomicBool::new(false));
        let links: Arc<Mutex<Vec<tokio::task::AbortHandle>>> = Arc::default();
        let (refuse, held) = (Arc::clone(&cut), Arc::clone(&links));
        tokio::spawn(async move {
            while let Ok((mut inbound, _)) = listener.accept().await {
                if refuse.load(Ordering::SeqCst) {
                    continue;
                }
                let link = tokio::spawn(async move {
                    if let Ok(mut outbound) =
                        tokio::net::TcpStream::connect(("127.0.0.1", upstream)).await
                    {
                        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                    }
                });
                held.lock().unwrap().push(link.abort_handle());
            }
        });
        Self { port, cut, links }
    }

    fn url(&self) -> String {
        format!("nats://127.0.0.1:{}", self.port)
    }

    /// Close every connection through the proxy and refuse new ones.
    fn cut(&self) {
        self.cut.store(true, Ordering::SeqCst);
        for link in self.links.lock().unwrap().drain(..) {
            link.abort();
        }
    }

    fn heal(&self) {
        self.cut.store(false, Ordering::SeqCst);
    }
}

/// A pod on the bus at `url` with the buckets opened on its bus connection.
async fn pod(url: &str, name: &str) -> TestRouter {
    strict_pod(url, name, Vec::new()).await
}

/// [`pod`], with writes under `strict` strict.
async fn strict_pod(url: &str, name: &str, strict: Vec<Pattern>) -> TestRouter {
    let (bus, inbound) = NatsSignalBus::connect(url, name).await.expect("NATS bus");
    let kv = Arc::new(
        ParamKv::open(bus.client(), ParamKvConfig::default())
            .await
            .expect("buckets"),
    );
    let router = Arc::new(
        Router::new(RouterConfig {
            rate_limit_burst: 0,
            rate_limiting_enabled: false,
            ..Default::default()
        })
        .with_pod_id(name)
        .with_signal_bus(Arc::new(bus), inbound)
        .with_bus_state_sync(false)
        .with_param_kv(kv)
        .with_strict_params(strict),
    );
    TestRouter::start_with_shared_router(router).await
}

async fn client(pod: &TestRouter) -> Clasp {
    pod.connect_client().await.expect("client")
}

/// Wait until the buckets hold `value` for `address`.
async fn stored(kv: &ParamKv, address: &str, value: &Value) -> bool {
    wait_for(
        || async {
            let Ok(Some(stored)) = kv.get(address).await else {
                return false;
            };
            matches!(
                clasp_core::codec::decode(&stored.frame),
                Ok((clasp_core::Message::Set(set), _)) if &set.value == value
            )
        },
        Duration::from_millis(50),
        WAIT,
    )
    .await
}

/// A value set while NATS is down reaches the buckets once it is back, a
/// subscriber on another pod ends up with it, and a pod started afterwards
/// answers it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs its own nats-server (2.11 or later) from PATH or TEST_NATS_SERVER"]
async fn a_value_set_during_an_outage_is_stored_and_delivered_after_it() {
    let mut nats = NatsServer::start();
    let url = nats.url();
    let kv = open_kv(&url).await;
    let a = pod(&url, "outage-a").await;
    let b = pod(&url, "outage-b").await;

    let writer = client(&a).await;
    let reader = client(&b).await;
    let got = ValueCollector::new();
    reader
        .subscribe("/room/**", got.callback_ref())
        .await
        .unwrap();
    // The subscription reaches the bus before the first value is set.
    tokio::time::sleep(Duration::from_millis(200)).await;

    writer.set("/room/light", Value::Int(1)).await.unwrap();
    assert!(
        got.wait_for_count(1, WAIT).await,
        "delivered before the outage"
    );
    assert!(stored(&kv, "/room/light", &Value::Int(1)).await);

    nats.stop();
    // The pods notice the lost connection.
    tokio::time::sleep(Duration::from_millis(500)).await;
    writer.set("/room/light", Value::Int(2)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    nats.resume();

    assert!(
        stored(&kv, "/room/light", &Value::Int(2)).await,
        "the write-back keeps a value it could not store and stores it after the outage"
    );
    let reached = wait_for(
        || async {
            got.values()
                .last()
                .is_some_and(|(_, v)| *v == Value::Int(2))
        },
        Duration::from_millis(50),
        WAIT,
    )
    .await;
    assert!(
        reached,
        "the subscriber on pod B ends up with the value set during the outage"
    );
    assert_eq!(reader.get("/room/light").await.unwrap(), Value::Int(2));

    let c = pod(&url, "outage-c").await;
    let late = client(&c).await;
    assert_eq!(late.get("/room/light").await.unwrap(), Value::Int(2));
}

/// A value whose bucket write failed is written again until it is stored:
/// here the buckets are gone for a while and then made again.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs its own nats-server (2.11 or later) from PATH or TEST_NATS_SERVER"]
async fn a_failed_bucket_write_is_retried_until_it_is_stored() {
    let nats = NatsServer::start();
    let url = nats.url();
    let kv = open_kv(&url).await;
    let a = pod(&url, "missing-a").await;
    let writer = client(&a).await;
    writer.set("/room/light", Value::Int(1)).await.unwrap();
    assert!(stored(&kv, "/room/light", &Value::Int(1)).await);

    let context = async_nats::jetstream::new(async_nats::connect(&url).await.expect("NATS"));
    for name in kv.bucket_names() {
        context.delete_key_value(name).await.expect("delete bucket");
    }
    writer.set("/room/light", Value::Int(2)).await.unwrap();
    // Several flushes fail meanwhile.
    tokio::time::sleep(Duration::from_millis(400)).await;

    let kv = open_kv(&url).await;
    assert!(
        stored(&kv, "/room/light", &Value::Int(2)).await,
        "the value whose writes failed is stored once the buckets are back"
    );
}

/// A pod cut off from NATS misses what other pods set meanwhile; when it is
/// back it reads those values from the buckets, and its subscribers get
/// them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs its own nats-server (2.11 or later) from PATH or TEST_NATS_SERVER"]
async fn a_pod_cut_off_from_nats_catches_up_from_the_buckets() {
    let nats = NatsServer::start();
    let url = nats.url();
    let kv = open_kv(&url).await;
    let proxy = CutProxy::start(nats.port).await;
    let a = pod(&url, "cut-a").await;
    let b = pod(&proxy.url(), "cut-b").await;

    let writer = client(&a).await;
    let reader = client(&b).await;
    let got = ValueCollector::new();
    reader
        .subscribe("/room/**", got.callback_ref())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    writer.set("/room/light", Value::Int(1)).await.unwrap();
    assert!(
        got.wait_for_count(1, WAIT).await,
        "delivered before the cut"
    );

    proxy.cut();
    tokio::time::sleep(Duration::from_millis(500)).await;
    writer.set("/room/light", Value::Int(2)).await.unwrap();
    writer.set("/room/door", Value::Int(3)).await.unwrap();
    assert!(stored(&kv, "/room/light", &Value::Int(2)).await);
    assert!(stored(&kv, "/room/door", &Value::Int(3)).await);
    assert_eq!(
        got.count(),
        1,
        "pod B was cut off and got nothing meanwhile"
    );

    proxy.heal();
    let caught_up = wait_for(
        || async {
            let values = got.values();
            values.contains(&("/room/light".to_string(), Value::Int(2)))
                && values.contains(&("/room/door".to_string(), Value::Int(3)))
        },
        Duration::from_millis(50),
        WAIT,
    )
    .await;
    assert!(
        caught_up,
        "pod B's subscriber gets what was set while it was cut off"
    );
}

/// A pod cut off from NATS answers a GET with its own value at once: the
/// bucket read could only time out.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs its own nats-server (2.11 or later) from PATH or TEST_NATS_SERVER"]
async fn a_get_on_a_pod_cut_off_from_nats_does_not_wait() {
    let nats = NatsServer::start();
    let kv = open_kv(&nats.url()).await;
    let proxy = CutProxy::start(nats.port).await;
    let b = pod(&proxy.url(), "cut-get").await;
    let reader = client(&b).await;
    reader.set("/room/light", Value::Int(1)).await.unwrap();
    assert!(stored(&kv, "/room/light", &Value::Int(1)).await);

    proxy.cut();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let asked = std::time::Instant::now();
    assert_eq!(reader.get("/room/light").await.unwrap(), Value::Int(1));
    assert!(
        asked.elapsed() < Duration::from_millis(500),
        "the GET took {:?}",
        asked.elapsed()
    );
}

/// A strict write on a pod cut off from NATS is refused with ERROR 501 at
/// once, never decided in the pod's memory instead; other writes go on, and
/// strict ones are taken again once NATS is back.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs its own nats-server (2.11 or later) from PATH or TEST_NATS_SERVER"]
async fn a_strict_write_on_a_pod_cut_off_from_nats_is_refused() {
    let set = |address: &str, value: i64| {
        Message::Set(SetMessage {
            address: address.to_string(),
            value: Value::Int(value),
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })
    };
    let nats = NatsServer::start();
    let proxy = CutProxy::start(nats.port).await;
    let strict = vec![Pattern::compile("/locks/**").unwrap()];
    let b = strict_pod(&proxy.url(), "cut-strict", strict).await;
    let mut writer = raw_set::RawSession::open(&b.url()).await;
    assert!(writer.set(&set("/locks/door", 1)).await.is_ok());

    proxy.cut();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let asked = std::time::Instant::now();
    assert_eq!(writer.set(&set("/locks/door", 2)).await, Err(501));
    assert!(
        asked.elapsed() < Duration::from_millis(500),
        "the refusal took {:?}",
        asked.elapsed()
    );
    assert!(writer.set(&set("/room/light", 1)).await.is_ok());

    proxy.heal();
    let deadline = std::time::Instant::now() + WAIT;
    while writer.set(&set("/locks/door", 3)).await.is_err() {
        assert!(std::time::Instant::now() < deadline, "still refused");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    writer.close().await;
}
