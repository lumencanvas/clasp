use super::*;
use std::sync::atomic::Ordering;

async fn free_port() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

/// Wait until at least `at_least` background tasks are alive, then let any
/// straggling duplicates start before reading the settled count.
async fn settled_alive(tasks: &Arc<BackgroundTasks>, at_least: usize) -> usize {
    let start = std::time::Instant::now();
    while tasks.alive.load(Ordering::SeqCst) < at_least && start.elapsed() < Duration::from_secs(3)
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    tasks.alive.load(Ordering::SeqCst)
}

async fn wait_for_alive(tasks: &Arc<BackgroundTasks>, expected: usize) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        if tasks.alive.load(Ordering::SeqCst) == expected {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

/// The default config enables all three tasks: session cleanup, gesture
/// flush and state cleanup.
const ALL_TASKS: usize = 3;

/// serve_all used to start one set itself and a second through the
/// WebSocket serve it spawns.
#[tokio::test]
async fn serve_all_starts_each_background_task_once() {
    let router = Arc::new(Router::default());
    let tasks = Arc::clone(&router.background);
    // The other fields only exist with their transport features enabled.
    #[allow(clippy::needless_update)]
    let config = MultiProtocolConfig {
        websocket_addr: Some(format!("127.0.0.1:{}", free_port().await)),
        ..Default::default()
    };
    let handle = {
        let router = Arc::clone(&router);
        tokio::spawn(async move { router.serve_all(config).await })
    };

    assert_eq!(settled_alive(&tasks, ALL_TASKS).await, ALL_TASKS);

    router.stop();
    let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
}

/// serve_multi used to start one set per transport.
#[tokio::test]
async fn serve_multi_starts_each_background_task_once() {
    let router = Arc::new(Router::default());
    let tasks = Arc::clone(&router.background);
    let transports = vec![
        TransportConfig::WebSocket {
            addr: format!("127.0.0.1:{}", free_port().await),
        },
        TransportConfig::WebSocket {
            addr: format!("127.0.0.1:{}", free_port().await),
        },
    ];
    let handle = {
        let router = Arc::clone(&router);
        tokio::spawn(async move { router.serve_multi(transports).await })
    };

    assert_eq!(settled_alive(&tasks, ALL_TASKS).await, ALL_TASKS);

    router.stop();
    let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
}

/// Two independent serve calls on one router share one set too.
#[tokio::test]
async fn concurrent_serves_share_one_set_of_background_tasks() {
    let router = Arc::new(Router::default());
    let tasks = Arc::clone(&router.background);
    let mut handles = Vec::new();
    for _ in 0..2 {
        let router = Arc::clone(&router);
        let addr = format!("127.0.0.1:{}", free_port().await);
        handles.push(tokio::spawn(
            async move { router.serve_websocket(&addr).await },
        ));
    }

    assert_eq!(settled_alive(&tasks, ALL_TASKS).await, ALL_TASKS);

    router.stop();
    for handle in handles {
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }
}

/// stop() ends the tasks promptly (the state cleanup task used to sleep up
/// to a minute before noticing), and serving again starts exactly one new
/// set rather than none or a second one alongside survivors.
#[tokio::test]
async fn background_tasks_stop_with_the_router_and_restart_on_reserve() {
    let router = Arc::new(Router::default());
    let tasks = Arc::clone(&router.background);

    for round in 0..2 {
        let addr = format!("127.0.0.1:{}", free_port().await);
        let handle = {
            let router = Arc::clone(&router);
            tokio::spawn(async move { router.serve_websocket(&addr).await })
        };
        assert_eq!(
            settled_alive(&tasks, ALL_TASKS).await,
            ALL_TASKS,
            "round {round}"
        );

        router.stop();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
        assert!(
            wait_for_alive(&tasks, 0).await,
            "round {round}: background tasks should exit on stop(), {} still alive",
            tasks.alive.load(Ordering::SeqCst)
        );
    }
}

/// Tasks must not outlive a router that is dropped without stop().
#[tokio::test]
async fn background_tasks_exit_when_the_router_is_dropped() {
    let router = Router::default();
    let tasks = Arc::clone(&router.background);
    let addr = format!("127.0.0.1:{}", free_port().await);
    let handle = tokio::spawn(async move { router.serve_websocket(&addr).await });
    assert_eq!(settled_alive(&tasks, ALL_TASKS).await, ALL_TASKS);

    // Aborting the serve task drops the router it owns.
    handle.abort();
    let _ = handle.await;
    assert!(
        wait_for_alive(&tasks, 0).await,
        "{} background tasks outlived the router",
        tasks.alive.load(Ordering::SeqCst)
    );
}

/// Tasks that the config disables are not started.
#[tokio::test]
async fn disabled_background_tasks_are_not_started() {
    let router = Arc::new(Router::new(RouterConfig {
        session_timeout: 0,
        gesture_coalescing: false,
        ..Default::default()
    }));
    let tasks = Arc::clone(&router.background);
    let addr = format!("127.0.0.1:{}", free_port().await);
    let handle = {
        let router = Arc::clone(&router);
        tokio::spawn(async move { router.serve_websocket(&addr).await })
    };

    // Only state cleanup remains.
    assert_eq!(settled_alive(&tasks, 1).await, 1);

    router.stop();
    let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
}

/// A QUIC-only server used to start no background tasks at all, so
/// buffered gesture moves were never flushed and nothing was cleaned up.
#[cfg(feature = "quic")]
#[tokio::test]
async fn serve_quic_starts_background_tasks() {
    // Throwaway self-signed localhost certificate and its P-256 key,
    // generated only for this test. They protect nothing.
    const TEST_CERT_DER: &str = "3082015d30820104a00302010202147dfd5cc4717adb89af7a7a3ddec1867363c920ad300a06082a8648ce3d04030230143112301006035504030c096c6f63616c686f73743020170d3236313132343034333130335a180f32313236313033313034333130335a30143112301006035504030c096c6f63616c686f73743059301306072a8648ce3d020106082a8648ce3d03010703420004b6b94bcf6405723b1b8f3d66d788959b9bb9c4bc6ad365929b99c324d07a872334b6d78e0cede29d726a4b31666a808a0bed9285cc981a8a5d2acbe003b03db0a3323030301d0603551d0e041604143707387588037a7667a1e8052d34c9f5c4ca2123300f0603551d130101ff040530030101ff300a06082a8648ce3d040302034700304402200e7fe2e1037b3438f77ee86d3571a2b843a7577250dffde0bdcd9fdc13b2c5bf0220303072e42e4b476bb4b4c7fd77d7dd3cfd96466bc2f20b8c0a633f485c2d05af";
    const TEST_KEY_DER: &str = "308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420238528680a22177f292bf1334c655659ab99d0ed064db802b814a57591183890a14403420004b6b94bcf6405723b1b8f3d66d788959b9bb9c4bc6ad365929b99c324d07a872334b6d78e0cede29d726a4b31666a808a0bed9285cc981a8a5d2acbe003b03db0";

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    let router = Arc::new(Router::default());
    let tasks = Arc::clone(&router.background);
    let port = {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.local_addr().unwrap().port()
    };
    let addr: SocketAddr = format!("127.0.0.1:{}", port).parse().unwrap();
    let handle = {
        let router = Arc::clone(&router);
        tokio::spawn(async move {
            router
                .serve_quic(addr, unhex(TEST_CERT_DER), unhex(TEST_KEY_DER))
                .await
        })
    };

    let alive = settled_alive(&tasks, ALL_TASKS).await;
    assert!(
        !handle.is_finished(),
        "QUIC server failed to start: {:?}",
        handle.await
    );
    assert_eq!(alive, ALL_TASKS);

    router.stop();
    let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
}
