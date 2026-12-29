//! The CAN gateway against an slcan adapter behind a TCP serial server,
//! played here by a task: the adapter opened at the bus's bit rate, every
//! DBC signal a point, frames decoded as they arrive, a quiet message
//! made uncertain, writes that keep a message's other signals, a frame
//! the adapter refuses, and an adapter that goes away and comes back.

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

BU_: ECU Gateway

BO_ 256 EngineData: 8 ECU
 SG_ EngineSpeed : 0|16@1+ (0.25,0) [0|16383.75] "rpm" Gateway
 SG_ CoolantTemp : 16|8@1+ (1,-40) [-40|215] "degC" Gateway
 SG_ Running : 24|1@1+ (1,0) [0|1] "" Gateway
 SG_ Gear : 28|4@1+ (1,0) [0|15] "" Gateway
 SG_ Torque : 39|12@0- (0.5,0) [-1024|1023.5] "Nm" Gateway

BO_ 2566844926 Dash: 8 Gateway
 SG_ Mode M : 0|8@1+ (1,0) [0|0] "" ECU
 SG_ Fuel m1 : 8|8@1+ (0.5,0) [0|100] "%" ECU
 SG_ Odometer m2 : 8|32@1+ (0.1,0) [0|0] "km" ECU

CM_ SG_ 256 EngineSpeed "Crankshaft speed";
BA_DEF_ BO_ "GenMsgCycleTime" INT 0 10000;
BA_DEF_DEF_ "GenMsgCycleTime" 0;
BA_ "GenMsgCycleTime" BO_ 256 100;
VAL_ 256 Gear 0 "P" 1 "R" 2 "N" 3 "D" ;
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
        match self.values.get("/car/_status") {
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
    match seen.at("/car/_status") {
        Some(Value::Map(m)) => m.get(key).cloned(),
        _ => None,
    }
}

// EngineData: 2000 rpm, 90 degC, running, gear D, torque 0.
const ENGINE: &str = "t1008401F823100000000";

#[tokio::test]
async fn every_dbc_signal_heard_and_gone_quiet() {
    let adapter = Adapter::bind("127.0.0.1:0").await;
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "car".into(),
        protocol: "can".into(),
        addr: format!("tcp://{}", adapter.addr),
        options: Some(json!({"namespace": "/car", "dbc": DBC, "bitrate": 250000})),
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
    let commands = adapter.commands.lock().unwrap().clone();
    assert_eq!(commands, vec!["C", "S5", "O"]);
    adapter.put(ENGINE);
    // The multiplexed dash frame: mode 1, fuel 40%.
    adapter.put("T18FEF1FE80150000000000000");
    assert!(
        seen.until(
            |s| s.at("/car/enginedata/enginespeed") == Some(&Value::Float(2000.0))
                && s.at("/car/enginedata/coolanttemp") == Some(&Value::Int(90))
                && s.at("/car/enginedata/running") == Some(&Value::Bool(true))
                && s.at("/car/enginedata/gear") == Some(&Value::String("D".into()))
                && s.at("/car/dash/fuel") == Some(&Value::Float(40.0))
        )
        .await,
        "{:?}",
        seen.values
    );
    // Mode 1 carries no odometer.
    assert_eq!(seen.at("/car/dash/odometer"), None);
    // EngineData is sent every 100 ms: after 300 its points are uncertain.
    assert!(
        seen.until(|s| status(s, "uncertain") == Some(Value::Int(5)))
            .await,
        "{:?}",
        seen.values
    );
    adapter.put(ENGINE);
    assert!(
        seen.until(|s| status(s, "uncertain") == Some(Value::Int(0)))
            .await
    );
    adapter.task.abort();
}

#[tokio::test]
async fn writes_keep_the_message_s_other_signals() {
    let adapter = Adapter::bind("127.0.0.1:0").await;
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "car".into(),
        protocol: "can".into(),
        addr: format!("tcp://{}", adapter.addr),
        options: Some(json!({
            "namespace": "/car",
            "dbc": DBC,
            "writes": true,
            "stale_ms": 0,
            "points": [
                {"name": "speed", "source": "EngineData.EngineSpeed"},
                {"name": "gear", "source": "EngineData.Gear", "access": "readwrite"},
                {"name": "fuel", "source": "Dash.Fuel", "access": "readwrite"},
                {"name": "lamp", "source": "0x321 0|1@1+", "access": "readwrite"}
            ]
        })),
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
    adapter.put(ENGINE);
    assert!(
        seen.until(|s| s.at("/car/gear") == Some(&Value::String("D".into())))
            .await
    );
    bridge
        .send(set("/car/gear", Value::String("R".into())))
        .await
        .unwrap();
    bridge
        .send(set("/car/fuel", Value::Float(50.0)))
        .await
        .unwrap();
    bridge
        .send(set("/car/lamp", Value::Bool(true)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| s.at("/car/gear") == Some(&Value::String("R".into()))
            && s.at("/car/fuel") == Some(&Value::Float(50.0))
            && s.at("/car/lamp") == Some(&Value::Bool(true))
            && status(s, "writes") == Some(Value::Int(3)))
            .await,
        "{:?}",
        seen.values
    );
    // Gear R in its nibble, the speed and temperature as last heard; the
    // dash frame with its mode set for fuel.
    assert_eq!(
        adapter.sent(),
        vec![
            "t1008401F821100000000",
            "T18FEF1FE80164000000000000",
            "t32180100000000000000"
        ]
    );
    // A frame the adapter refuses, and a value the signal cannot hold.
    *adapter.refuse.lock().unwrap() = true;
    bridge
        .send(set("/car/lamp", Value::Bool(false)))
        .await
        .unwrap();
    bridge
        .send(set("/car/fuel", Value::Float(150.0)))
        .await
        .unwrap();
    assert!(
        seen.until(|s| status(s, "refused") == Some(Value::Int(2)))
            .await,
        "{:?}",
        seen.values
    );
    adapter.task.abort();
}

#[tokio::test]
async fn an_adapter_that_goes_away_comes_back() {
    let adapter = Adapter::bind("127.0.0.1:0").await;
    let addr = adapter.addr.clone();
    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "car".into(),
        protocol: "can".into(),
        addr: format!("tcp://{addr}"),
        options: Some(json!({"namespace": "/car", "dbc": DBC, "stale_ms": 0, "timeout_ms": 500})),
        ..Default::default()
    })
    .unwrap();
    let mut seen = Seen {
        events: bridge.start().await.unwrap(),
        values: HashMap::new(),
        errors: Vec::new(),
    };
    assert!(seen.until(|s| s.state() == Some("up")).await);
    adapter.task.abort();
    assert!(
        seen.until(|s| s.state() == Some("down")).await,
        "{:?}",
        seen.values
    );
    let again = Adapter::bind(&addr).await;
    assert!(
        seen.until(|s| s.state() == Some("up")).await,
        "{:?}",
        seen.errors
    );
    again.put(ENGINE);
    assert!(
        seen.until(|s| s.at("/car/enginedata/gear") == Some(&Value::String("D".into())))
            .await
    );
    again.task.abort();
}
