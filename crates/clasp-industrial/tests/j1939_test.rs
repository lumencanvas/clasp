//! The J1939 gateway against an slcan adapter behind a TCP serial server,
//! played here by a task: messages matched by parameter group from any
//! node or from one, values a node sends as not available, trouble codes
//! from a broadcast transfer and a single frame, requests for messages
//! sent only on request, the VIN put back together, the nodes on the bus
//! from their address claims, a write from the gateway's own address,
//! and the settings a gateway refuses.

#![cfg(feature = "can")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const DBC: &str = r#"VERSION ""

NS_ :

BS_:

BU_: Engine Gateway

BO_ 2364540158 EEC1: 8 Engine
 SG_ ActualTorque : 16|8@1+ (1,-125) [-125|125] "%" Gateway
 SG_ EngineSpeed : 24|16@1+ (0.125,0) [0|8031.875] "rpm" Gateway

BO_ 2566844158 ET1: 8 Engine
 SG_ CoolantTemp : 0|8@1+ (1,-40) [-40|210] "degC" Gateway

BO_ 2566841854 HOURS: 8 Engine
 SG_ EngineTotalHours : 0|32@1+ (0.05,0) [0|210554060.75] "h" Gateway

BO_ 2348810494 TSC1: 8 Gateway
 SG_ OverrideControlMode : 0|2@1+ (1,0) [0|3] "" Engine
 SG_ RequestedSpeed : 8|16@1+ (0.125,0) [0|8031.875] "rpm" Engine
"#;

struct Seen {
    events: mpsc::Receiver<BridgeEvent>,
    values: HashMap<String, Value>,
    errors: Vec<String>,
}

impl Seen {
    async fn until(&mut self, check: impl Fn(&Seen) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        while !check(self) {
            let Ok(Some(event)) = tokio::time::timeout_at(deadline, self.events.recv()).await
            else {
                return false;
            };
            match event {
                BridgeEvent::ToClasp(message) => {
                    let messages = match *message {
                        Message::Bundle(bundle) => bundle.messages,
                        other => vec![other],
                    };
                    for message in messages {
                        if let Message::Set(set) = message {
                            self.values.insert(set.address, set.value);
                        }
                    }
                }
                BridgeEvent::Error(e) => self.errors.push(e),
                _ => {}
            }
        }
        true
    }

    fn at(&self, address: &str) -> Option<&Value> {
        self.values.get(address)
    }

    fn state(&self) -> Option<&str> {
        match self.values.get("/truck/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }
}

/// An slcan adapter: answers commands, acknowledges frames it is sent
/// (or refuses them once `refuse` is set), and puts on the line the
/// frames given to it.
struct Adapter {
    addr: String,
    commands: Arc<Mutex<Vec<String>>>,
    frames: mpsc::UnboundedSender<String>,
    refuse: Arc<Mutex<bool>>,
    task: tokio::task::JoinHandle<()>,
}

impl Adapter {
    async fn bind(addr: &str) -> Adapter {
        let listener = TcpListener::bind(addr).await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let commands = Arc::new(Mutex::new(Vec::new()));
        let refuse = Arc::new(Mutex::new(false));
        let (frames, mut to_send) = mpsc::unbounded_channel::<String>();
        let (seen, refusing) = (Arc::clone(&commands), Arc::clone(&refuse));
        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read);
            let mut line = Vec::new();
            loop {
                tokio::select! {
                    n = lines.read_until(b'\r', &mut line) => {
                        if n.unwrap_or(0) == 0 { return; }
                        let text = String::from_utf8_lossy(&line).trim().to_string();
                        line.clear();
                        if text.is_empty() { continue; }
                        seen.lock().unwrap().push(text.clone());
                        let answer: &[u8] = if text.starts_with('t') || text.starts_with('T') {
                            if *refusing.lock().unwrap() { b"\x07" } else { b"z\r" }
                        } else {
                            b"\r"
                        };
                        if write.write_all(answer).await.is_err() { return; }
                    }
                    Some(frame) = to_send.recv() => {
                        if write.write_all(format!("{frame}\r").as_bytes()).await.is_err() { return; }
                    }
                }
            }
        });
        Adapter {
            addr,
            commands,
            frames,
            refuse,
            task,
        }
    }

    fn put(&self, frame: &str) {
        self.frames.send(frame.to_string()).unwrap();
    }

    fn sent(&self) -> Vec<String> {
        self.commands
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with('t') || c.starts_with('T'))
            .cloned()
            .collect()
    }
}

fn set(address: &str, value: Value) -> Message {
    Message::Set(SetMessage {
        address: address.into(),
        value,
        revision: None,
        lock: false,
        unlock: false,
        ttl: None,
    })
}

fn status(seen: &Seen, key: &str) -> Option<Value> {
    match seen.at("/truck/_status") {
        Some(Value::Map(m)) => m.get(key).cloned(),
        _ => None,
    }
}

/// An extended frame as an slcan line.
fn frame(id: u32, data: &[u8]) -> String {
    let hex: String = data.iter().map(|b| format!("{b:02X}")).collect();
    format!("T{id:08X}{}{hex}", data.len())
}

/// A message from `sa` to every node through the transport protocol.
fn bam(sa: u8, pgn: u32, data: &[u8]) -> Vec<String> {
    let packets = data.len().div_ceil(7);
    let size = (data.len() as u16).to_le_bytes();
    let mut out = vec![frame(
        0x1CEC_FF00 | u32::from(sa),
        &[
            32,
            size[0],
            size[1],
            packets as u8,
            0xFF,
            pgn as u8,
            (pgn >> 8) as u8,
            (pgn >> 16) as u8,
        ],
    )];
    for (i, chunk) in data.chunks(7).enumerate() {
        let mut packet = vec![(i + 1) as u8];
        packet.extend_from_slice(chunk);
        packet.resize(8, 0xFF);
        out.push(frame(0x1CEB_FF00 | u32::from(sa), &packet));
    }
    out
}

fn map(v: Option<&Value>) -> HashMap<String, Value> {
    match v {
        Some(Value::Map(m)) => m.clone(),
        _ => HashMap::new(),
    }
}

fn codes(v: &Value) -> usize {
    match v {
        Value::Map(m) => match m.get("codes") {
            Some(Value::Array(a)) => a.len(),
            _ => 0,
        },
        _ => 0,
    }
}

async fn start(
    adapter: &Adapter,
    options: serde_json::Value,
) -> (Box<dyn clasp_bridge::Bridge>, Seen) {
    let mut options = options;
    options["namespace"] = json!("/truck");
    options["dbc"] = json!(DBC);
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "truck".into(),
        protocol: "j1939".into(),
        addr: format!("tcp://{}", adapter.addr),
        options: Some(options),
        ..Default::default()
    })
    .unwrap();
    let mut seen = Seen {
        events: bridge.start().await.unwrap(),
        values: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(
        seen.until(|s| s.state() == Some("up")).await,
        "{:?}",
        seen.errors
    );
    (bridge, seen)
}

#[tokio::test]
async fn messages_from_any_node_and_their_trouble_codes() {
    let adapter = Adapter::bind("127.0.0.1:0").await;
    let (_bridge, mut seen) = start(&adapter, json!({})).await;
    // J1939 runs at 250 kbit/s unless told.
    assert_eq!(
        adapter.commands.lock().unwrap().clone(),
        vec!["C", "S5", "O"]
    );
    // EEC1 from the engine, 1500 rpm at 30% torque.
    adapter.put(&frame(
        0x0CF0_0400,
        &[0xFF, 0xFF, 155, 0xE0, 0x2E, 0xFF, 0xFF, 0xFF],
    ));
    // ET1, its temperature not available.
    adapter.put(&frame(0x18FE_EE00, &[0xFF; 8]));
    // DM1 from the engine with two codes, broadcast in two packets, and
    // from the transmission with none, in one frame.
    for f in bam(0, 0xFECA, &[0x04, 0xFF, 110, 0, 0, 1, 100, 0, 1, 2]) {
        adapter.put(&f);
    }
    adapter.put(&frame(0x18FE_CA03, &[0x00, 0xFF, 0, 0, 0, 0, 0xFF, 0xFF]));
    assert!(
        seen.until(|s| {
            let dm1 = map(s.at("/truck/dm1"));
            s.at("/truck/eec1/enginespeed") == Some(&Value::Float(1500.0))
                && s.at("/truck/eec1/actualtorque") == Some(&Value::Int(30))
                && s.at("/truck/_quality/et1_coolanttemp").is_some()
                && dm1.get("0").map(codes) == Some(2)
                && dm1.get("3").map(codes) == Some(0)
        })
        .await,
        "{:?}",
        seen.values
    );
    let dm1 = map(seen.at("/truck/dm1"));
    assert_eq!(
        map(dm1.get("0")).get("amber_warning"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        seen.at("/truck/_quality/et1_coolanttemp"),
        Some(&Value::String("the node sends it as not available".into()))
    );
    // A second engine's EEC1 is the same message.
    adapter.put(&frame(
        0x0CF0_0401,
        &[0xFF, 0xFF, 155, 0x40, 0x1F, 0xFF, 0xFF, 0xFF],
    ));
    adapter.put(&frame(
        0x18FE_EE00,
        &[125, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
    ));
    assert!(
        seen.until(
            |s| s.at("/truck/eec1/enginespeed") == Some(&Value::Float(1000.0))
                && s.at("/truck/et1/coolanttemp") == Some(&Value::Int(85))
        )
        .await,
        "{:?}",
        seen.values
    );
    adapter.task.abort();
}

#[tokio::test]
async fn requests_vin_nodes_and_a_write_from_the_gateway_s_address() {
    let adapter = Adapter::bind("127.0.0.1:0").await;
    let (bridge, mut seen) = start(
        &adapter,
        json!({
            "writes": true,
            "request_s": 1,
            "points": [
                {"name": "hours", "source": "HOURS.EngineTotalHours from 0 request"},
                {"name": "vin", "source": "VIN"},
                {"name": "nodes", "source": "nodes"},
                {"name": "speed", "source": "EEC1.EngineSpeed from 0"},
                {"name": "set_speed", "source": "TSC1.RequestedSpeed from 0", "access": "write"}
            ]
        }),
    )
    .await;
    let asked = vec![
        "T18EAFFF93E5FE00".to_string(),
        "T18EAFFF93ECFE00".to_string(),
        // Address claims are asked for from no address.
        "T18EAFFFE300EE00".to_string(),
    ];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while adapter.sent().len() < 3 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(adapter.sent(), asked);
    // Engine hours from the engine, and from another node, not asked for.
    adapter.put(&frame(
        0x18FE_E500,
        &[0xE8, 0x03, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF],
    ));
    adapter.put(&frame(
        0x18FE_E503,
        &[0xE8, 0x07, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF],
    ));
    for f in bam(0, 0xFEEC, b"1FUJGLDR12LM12345*") {
        adapter.put(&f);
    }
    let engine: u64 = 12345 | (145 << 21) | (1 << 63);
    let gearbox: u64 = 777 | (145 << 21) | (3 << 40);
    adapter.put(&frame(0x18EE_FF00, &engine.to_le_bytes()));
    adapter.put(&frame(0x18EE_FF03, &gearbox.to_le_bytes()));
    adapter.put(&frame(
        0x0CF0_0401,
        &[0xFF, 0xFF, 155, 0x40, 0x1F, 0xFF, 0xFF, 0xFF],
    ));
    adapter.put(&frame(
        0x0CF0_0400,
        &[0xFF, 0xFF, 155, 0xE0, 0x2E, 0xFF, 0xFF, 0xFF],
    ));
    assert!(
        seen.until(|s| {
            let nodes = map(s.at("/truck/nodes"));
            s.at("/truck/hours") == Some(&Value::Float(50.0))
                && s.at("/truck/vin") == Some(&Value::String("1FUJGLDR12LM12345".into()))
                && s.at("/truck/speed") == Some(&Value::Float(1500.0))
                && nodes.len() == 2
        })
        .await,
        "{:?}",
        seen.values
    );
    let nodes = map(seen.at("/truck/nodes"));
    assert_eq!(map(nodes.get("3")).get("function"), Some(&Value::Int(3)));
    assert_eq!(
        map(nodes.get("0")).get("identity"),
        Some(&Value::Int(12345))
    );
    bridge
        .send(set("/truck/set_speed", Value::Float(1200.0)))
        .await
        .unwrap();
    // To the engine, from the gateway, the rest of the message not
    // available.
    assert!(
        seen.until(|s| status(s, "writes") == Some(Value::Int(1)))
            .await,
        "{:?}",
        seen.values
    );
    assert!(adapter
        .sent()
        .contains(&"T0C0000F98FF8025FFFFFFFFFF".to_string()));
    // Hours are asked for again every second.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while adapter.sent().iter().filter(|f| **f == asked[0]).count() < 2
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(adapter.sent().iter().filter(|f| **f == asked[1]).count(), 1);
    assert!(adapter.sent().iter().filter(|f| **f == asked[0]).count() >= 2);
    // A bus gone off: the adapter refuses the write, and the requests.
    *adapter.refuse.lock().unwrap() = true;
    bridge
        .send(set("/truck/set_speed", Value::Float(900.0)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| status(s, "refused") == Some(Value::Int(1)))
            .await,
        "{:?}",
        seen.values
    );
    adapter.task.abort();
}

#[test]
fn what_a_j1939_gateway_refuses() {
    let make = |options: serde_json::Value| {
        clasp_industrial::create_bridge(BridgeSpec {
            id: "truck".into(),
            protocol: "j1939".into(),
            addr: "tcp://127.0.0.1:4001".into(),
            options: Some(options),
            ..Default::default()
        })
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default()
    };
    assert!(
        make(json!({"listen_only": true, "points": [{"name": "vin", "source": "VIN"}]}))
            .contains("listen_only")
    );
    assert!(make(
        json!({"writes": true, "points": [{"name": "dm1", "source": "DM1", "access": "readwrite"}]})
    )
    .contains("read only"));
    assert!(make(json!({"address": 254})).contains("source address"));
    assert!(
        make(json!({"points": [{"name": "x", "source": "nodes from 3"}]})).contains("every node")
    );
}
