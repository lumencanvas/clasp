//! Signals through a real clasp-service process: OSC bundles in, send_signal
//! replies, and the port of a deleted bridge.

use std::net::UdpSocket;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

struct Service {
    _child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Service {
    async fn start() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_clasp-service"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut service = Self {
            _child: child,
            stdin,
            lines,
        };
        service.next(|m| m["type"] == "ready").await;
        service
    }

    async fn send(&mut self, message: Value) {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    /// The next message `wanted` accepts. Every line must be one JSON value,
    /// as the app reads them.
    async fn next(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let line = self.lines.next_line().await.unwrap().expect("a line");
                let message: Value = serde_json::from_str(&line)
                    .unwrap_or_else(|e| panic!("not one message per line: {line:?}: {e}"));
                if wanted(&message) {
                    return message;
                }
            }
        })
        .await
        .expect("a matching message")
    }

    async fn reply(&mut self) -> Value {
        self.next(|m| m["type"] == "ok" || m["type"] == "error")
            .await
    }

    async fn osc_bridge(&mut self, id: &str, port: u16, output: Option<String>) -> Value {
        let (target, target_addr) = match output {
            Some(addr) => ("osc", addr),
            None => ("clasp", "internal".to_string()),
        };
        self.send(json!({
            "type": "create_bridge", "id": id, "source": "osc",
            "source_addr": format!("127.0.0.1:{port}"),
            "target": target, "target_addr": target_addr,
        }))
        .await;
        self.reply().await
    }
}

fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// `address` padded as OSC wants, then one int32 argument.
fn osc_message(address: &str, value: i32) -> Vec<u8> {
    let mut out = address.as_bytes().to_vec();
    out.resize((out.len() / 4 + 1) * 4, 0);
    out.extend_from_slice(b",i\0\0");
    out.extend_from_slice(&value.to_be_bytes());
    out
}

fn osc_bundle(messages: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"#bundle\0\0\0\0\0\0\0\0\x01".to_vec();
    for message in messages {
        out.extend_from_slice(&(message.len() as u32).to_be_bytes());
        out.extend_from_slice(message);
    }
    out
}

#[tokio::test]
async fn an_osc_bundle_arrives_as_its_signals() {
    let mut service = Service::start().await;
    let port = free_port();
    assert_eq!(service.osc_bridge("in", port, None).await["type"], "ok");
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender
        .send_to(
            &osc_bundle(&[osc_message("/1/fader1", 7), osc_message("/1/fader2", 8)]),
            ("127.0.0.1", port),
        )
        .unwrap();
    let first = service.next(|m| m["type"] == "signal").await;
    let second = service.next(|m| m["type"] == "signal").await;
    assert_eq!(
        (&first["address"], &first["value"]),
        (&json!("/osc/1/fader1"), &json!(7))
    );
    assert_eq!(
        (&second["address"], &second["value"]),
        (&json!("/osc/1/fader2"), &json!(8))
    );
}

#[tokio::test]
async fn send_signal_replies_name_the_request_and_the_failure() {
    let mut service = Service::start().await;
    let device = UdpSocket::bind("127.0.0.1:0").unwrap();
    device
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let output = device.local_addr().unwrap().to_string();
    service.osc_bridge("out", free_port(), Some(output)).await;
    service.osc_bridge("in-only", free_port(), None).await;

    let signal = |bridge: &str, id: &str| {
        json!({
            "type": "send_signal", "bridge_id": bridge, "address": "/osc/x",
            "value": 1, "request_id": id,
        })
    };
    service.send(signal("out", "r1")).await;
    let sent = service.reply().await;
    assert_eq!(
        (&sent["type"], &sent["request_id"]),
        (&json!("ok"), &json!("r1"))
    );
    let mut packet = [0u8; 64];
    let (len, _) = device.recv_from(&mut packet).unwrap();
    assert!(packet[..len].starts_with(b"/x\0\0"));

    service.send(signal("in-only", "r2")).await;
    let refused = service.reply().await;
    assert_eq!(
        (&refused["type"], &refused["request_id"]),
        (&json!("error"), &json!("r2"))
    );
    assert!(refused["message"].as_str().unwrap().contains("remote"));
}

/// Editing a connection deletes its bridge and creates it again on the same
/// port, with no packet in between.
#[tokio::test]
async fn a_deleted_bridge_gives_its_port_back() {
    let mut service = Service::start().await;
    let port = free_port();
    for _ in 0..3 {
        let created = service.osc_bridge("edited", port, None).await;
        assert_eq!(created["type"], "ok", "{created}");
        service
            .send(json!({"type": "delete_bridge", "id": "edited"}))
            .await;
        assert_eq!(service.reply().await["type"], "ok");
    }
}
