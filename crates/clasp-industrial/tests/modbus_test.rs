//! The Modbus gateway against a Modbus TCP server in this process: values,
//! a refused register, writes, and a device that drops off and comes back.

#![cfg(feature = "modbus")]

use clasp_bridge::{BridgeEvent, BridgeSpec};
use clasp_core::{Message, SetMessage, Value};
use serde_json::json;
use std::collections::HashMap;
use std::future::Ready;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_modbus::{ExceptionCode, Request, Response};

/// Registers and coils 0 to 19 exist; the rest refuse.
#[derive(Clone, Default)]
struct Plc {
    registers: Arc<Mutex<HashMap<u16, u16>>>,
    coils: Arc<Mutex<HashMap<u16, bool>>>,
}

const SIZE: u16 = 20;

impl tokio_modbus::server::Service for Plc {
    type Request = Request<'static>;
    type Response = Response;
    type Exception = ExceptionCode;
    type Future = Ready<Result<Response, ExceptionCode>>;

    fn call(&self, request: Request<'static>) -> Self::Future {
        let inside = |at: u16, n: u16| u32::from(at) + u32::from(n) <= u32::from(SIZE);
        let mut registers = self.registers.lock().unwrap();
        let mut coils = self.coils.lock().unwrap();
        std::future::ready(match request {
            Request::ReadHoldingRegisters(at, n) if inside(at, n) => {
                Ok(Response::ReadHoldingRegisters(
                    (at..at + n)
                        .map(|a| *registers.get(&a).unwrap_or(&0))
                        .collect(),
                ))
            }
            Request::ReadCoils(at, n) if inside(at, n) => Ok(Response::ReadCoils(
                (at..at + n)
                    .map(|a| *coils.get(&a).unwrap_or(&false))
                    .collect(),
            )),
            Request::WriteSingleRegister(at, word) if inside(at, 1) => {
                registers.insert(at, word);
                Ok(Response::WriteSingleRegister(at, word))
            }
            Request::WriteMultipleRegisters(at, words) if inside(at, words.len() as u16) => {
                for (i, word) in words.iter().enumerate() {
                    registers.insert(at + i as u16, *word);
                }
                Ok(Response::WriteMultipleRegisters(at, words.len() as u16))
            }
            Request::WriteSingleCoil(at, on) if inside(at, 1) => {
                coils.insert(at, on);
                Ok(Response::WriteSingleCoil(at, on))
            }
            Request::MaskWriteRegister(at, and, or) if inside(at, 1) => {
                let word = registers.entry(at).or_insert(0);
                *word = (*word & and) | (or & !and);
                Ok(Response::MaskWriteRegister(at, and, or))
            }
            Request::ReadHoldingRegisters(..)
            | Request::ReadCoils(..)
            | Request::WriteSingleRegister(..)
            | Request::WriteMultipleRegisters(..)
            | Request::WriteSingleCoil(..)
            | Request::MaskWriteRegister(..) => Err(ExceptionCode::IllegalDataAddress),
            _ => Err(ExceptionCode::IllegalFunction),
        })
    }
}

fn serve(listener: TcpListener, plc: Plc) -> JoinHandle<()> {
    tokio::spawn(async move {
        let server = tokio_modbus::server::tcp::Server::new(listener);
        let on_connected = move |stream, socket_addr| {
            let plc = plc.clone();
            async move {
                tokio_modbus::server::tcp::accept_tcp_connection(stream, socket_addr, move |_| {
                    Ok(Some(plc.clone()))
                })
            }
        };
        let _ = server.serve(&on_connected, |_| {}).await;
    })
}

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
                    let sets = match *message {
                        Message::Set(set) => vec![Message::Set(set)],
                        Message::Bundle(bundle) => bundle.messages,
                        _ => vec![],
                    };
                    for message in sets {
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

    fn state(&self) -> Option<&str> {
        match self.values.get("/press/_status") {
            Some(Value::Map(map)) => match map.get("state") {
                Some(Value::String(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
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

#[tokio::test]
async fn a_modbus_device_reads_writes_and_comes_back() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let plc = Plc::default();
    {
        let mut registers = plc.registers.lock().unwrap();
        registers.insert(0, 1234);
        let temp = 21.5f32.to_be_bytes();
        registers.insert(2, u16::from_be_bytes([temp[0], temp[1]]));
        registers.insert(3, u16::from_be_bytes([temp[2], temp[3]]));
        registers.insert(4, 0b100);
        plc.coils.lock().unwrap().insert(0, true);
    }
    let server = serve(listener, plc.clone());

    let mut bridge = clasp_industrial::create_bridge(BridgeSpec {
        id: "press".into(),
        protocol: "modbus".into(),
        addr: addr.to_string(),
        options: Some(json!({
            "namespace": "/press",
            "interval_ms": 50,
            "writes": true,
            "timeout_ms": 500,
            "points": [
                {"name": "count", "source": "40001"},
                {"name": "temp", "source": "hr:2", "type": "float32", "unit": "C"},
                {"name": "door", "source": "40005.2"},
                {"name": "run", "source": "coil:0", "access": "rw"},
                {"name": "speed", "source": "40011", "type": "int32", "order": "CDAB",
                 "access": "rw", "scale": {"gain": 0.1}},
                {"name": "lamp", "source": "40005.0", "access": "rw"},
                {"name": "gone", "source": "hr:30"}
            ]
        })),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(bridge.namespace(), "/press");
    assert!(!bridge.sends_held_values());
    let events = bridge.start().await.unwrap();
    let mut seen = Seen {
        events,
        values: HashMap::new(),
        errors: Vec::new(),
    };

    assert!(
        seen.until(|s| s.values.contains_key("/press/temp")
            && s.values.contains_key("/press/_quality/gone")
            && s.state() == Some("up"))
            .await,
        "{:?}",
        seen.values
    );
    assert_eq!(seen.values["/press/count"], Value::Int(1234));
    assert_eq!(seen.values["/press/temp"], Value::Float(21.5));
    assert_eq!(seen.values["/press/door"], Value::Bool(true));
    assert_eq!(seen.values["/press/run"], Value::Bool(true));
    assert_eq!(
        seen.values["/press/_quality/gone"],
        Value::String("exception 2: Illegal data address".into())
    );

    // A scaled 32-bit value in swapped word order, a coil and one bit of
    // a register written.
    bridge
        .send(set("/press/speed", Value::Float(1234.5)))
        .await
        .unwrap();
    bridge
        .send(set("/press/run", Value::Bool(false)))
        .await
        .unwrap();
    bridge
        .send(set("/press/lamp", Value::Bool(true)))
        .await
        .unwrap();
    assert!(
        seen.until(
            |s| s.values.get("/press/speed") == Some(&Value::Float(1234.5))
                && s.values.get("/press/run") == Some(&Value::Bool(false))
                && s.values.get("/press/lamp") == Some(&Value::Bool(true))
        )
        .await,
        "{:?} {:?}",
        seen.values,
        seen.errors
    );
    {
        let registers = plc.registers.lock().unwrap();
        // 12345 is 0x00003039; CDAB puts the low word first.
        assert_eq!((registers[&10], registers[&11]), (0x3039, 0x0000));
        assert_eq!(registers[&4], 0b101, "only bit 0 was set");
    }
    assert!(!plc.coils.lock().unwrap()[&0]);

    // The device drops off: down, then up again when it is back.
    server.abort();
    let _ = server.await;
    assert!(seen.until(|s| s.state() == Some("down")).await);
    let listener = TcpListener::bind(addr).await.unwrap();
    let server = serve(listener, plc.clone());
    plc.registers.lock().unwrap().insert(0, 1300);
    assert!(
        seen.until(
            |s| s.state() == Some("up") && s.values.get("/press/count") == Some(&Value::Int(1300))
        )
        .await
    );
    bridge.stop().await.unwrap();
    server.abort();
}
