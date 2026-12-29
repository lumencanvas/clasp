//! Bridges the relay runs against itself, through the real binary: OSC in
//! to the router and out again, with tokens on and off, and a clean stop.

#![cfg(all(unix, feature = "bridges"))]

mod common;

use clasp_client::Clasp;
use clasp_core::Value;
use common::RelayProcess;
use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn free_udp_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// An OSC message with one float argument.
fn osc_float(address: &str, value: f32) -> Vec<u8> {
    fn padded(out: &mut Vec<u8>, text: &str) {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    let mut out = Vec::new();
    padded(&mut out, address);
    padded(&mut out, ",f");
    out.extend_from_slice(&value.to_be_bytes());
    out
}

fn write_bridges(dir: &std::path::Path, listen: u16, output: u16) {
    let file = serde_json::json!({ "bridges": [{
        "id": "desk",
        "protocol": "osc",
        "addr": format!("127.0.0.1:{listen}"),
        "output": format!("127.0.0.1:{output}"),
        "options": { "namespace": "/stage" }
    }]});
    std::fs::write(dir.join("bridges.json"), file.to_string()).unwrap();
}

/// Send OSC to the bridge until the client sees it: the bridge starts once
/// the router serves, a moment after the port opens.
async fn osc_reaches(seen: &Arc<Mutex<Vec<(String, Value)>>>, port: u16) {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let started = Instant::now();
    while seen.lock().unwrap().is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no OSC reached the router"
        );
        socket
            .send_to(&osc_float("/fader", 0.5), ("127.0.0.1", port))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        seen.lock().unwrap()[0],
        ("/stage/fader".to_string(), Value::Float(0.5))
    );
}

async fn both_ways(relay: &RelayProcess, token: Option<&str>, listen: u16, output: &UdpSocket) {
    let mut builder = Clasp::builder(&relay.url()).name("app").reconnect(false);
    if let Some(token) = token {
        builder = builder.token(token);
    }
    let app = builder.connect().await.expect("the app connects");
    let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let into = Arc::clone(&seen);
    app.subscribe("/stage/**", move |value, address| {
        into.lock().unwrap().push((address.to_string(), value));
    })
    .await
    .unwrap();
    osc_reaches(&seen, listen).await;

    // A write under the bridge's namespace goes out as OSC.
    app.set("/stage/light", 0.25).await.unwrap();
    output
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut buf = [0u8; 512];
    let (len, _) = output.recv_from(&mut buf).expect("OSC out of the bridge");
    let packet = String::from_utf8_lossy(&buf[..len]).to_string();
    assert!(packet.contains("light"), "{packet:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_osc_bridge_on_the_relay_joins_its_router_both_ways() {
    let (listen, output) = (free_udp_port(), UdpSocket::bind("127.0.0.1:0").unwrap());
    let out_port = output.local_addr().unwrap().port();
    let mut relay = RelayProcess::start_with(&["--bridges", "bridges.json"], |dir| {
        write_bridges(dir, listen, out_port)
    });
    both_ways(&relay, None, listen, &output).await;

    // Stopping the relay stops the bridge first and gives its port back.
    relay.sigterm();
    let (status, _) = relay
        .wait_for_exit(Duration::from_secs(10))
        .expect("the relay stops");
    assert_eq!(status.code(), Some(0), "log:\n{}", relay.log());
    UdpSocket::bind(("127.0.0.1", listen)).expect("the port is free again");
}

#[tokio::test(flavor = "multi_thread")]
async fn with_tokens_on_a_bridge_connects_with_one_of_its_own() {
    let (listen, output) = (free_udp_port(), UdpSocket::bind("127.0.0.1:0").unwrap());
    let out_port = output.local_addr().unwrap().port();
    let auth_port = common::free_port().to_string();
    let relay = RelayProcess::start_with(
        &[
            "--bridges",
            "bridges.json",
            "--auth-port",
            &auth_port,
            "--admin-token",
            "admin.token",
        ],
        |dir| write_bridges(dir, listen, out_port),
    );
    let token_path = relay.dir().join("admin.token");
    let started = Instant::now();
    while !token_path.exists() {
        assert!(started.elapsed() < Duration::from_secs(5), "no admin token");
        std::thread::sleep(Duration::from_millis(25));
    }
    let token = std::fs::read_to_string(&token_path).unwrap();
    both_ways(&relay, Some(token.trim()), listen, &output).await;
    let log = relay.log();
    assert!(!log.contains("bridge desk: the router"), "log:\n{log}");
}
