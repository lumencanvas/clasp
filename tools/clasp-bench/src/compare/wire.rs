//! One connection to a CLASP router, an MQTT broker or Centrifugo, behind
//! the same three calls: subscribe, publish, and a callback for every
//! message body that arrives. A writer task owns the socket's write half,
//! so a reader can answer pings and a publisher never waits on a read.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use clasp_core::{Message, PublishMessage, SignalType, SubscribeMessage, Value};
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::mqtt;
use crate::conn::{self, Target};

/// The protocol a run speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Clasp,
    Mqtt,
    Centrifugo,
}

impl Proto {
    /// The protocol's name for the logical topic `topic` (`room/3`).
    pub fn topic(self, topic: &str) -> String {
        match self {
            Proto::Clasp => format!("/bench/{topic}"),
            Proto::Mqtt | Proto::Centrifugo => format!("bench/{topic}"),
        }
    }

    /// A pattern for every topic under `prefix`, if the protocol has one.
    pub fn wildcard(self, prefix: &str) -> Option<String> {
        match self {
            Proto::Clasp => Some(format!("/bench/{prefix}/**")),
            Proto::Mqtt => Some(format!("bench/{prefix}/#")),
            Proto::Centrifugo => None,
        }
    }
}

/// Called with the body of every message that arrives.
pub type OnBody = Arc<dyn Fn(&[u8]) + Send + Sync>;

/// Where to connect: a resolved address and, for WebSocket, the URL.
#[derive(Clone)]
pub struct Endpoint {
    pub proto: Proto,
    pub ws: Option<Target>,
    pub addr: SocketAddr,
}

impl Endpoint {
    /// `ws://` for CLASP and Centrifugo (Centrifugo's is usually
    /// `ws://host:8000/connection/websocket`), `mqtt://host:port` for MQTT.
    pub async fn resolve(proto: Proto, url: &str) -> Result<Self> {
        if proto == Proto::Mqtt {
            let hostport = url
                .strip_prefix("mqtt://")
                .ok_or_else(|| anyhow!("an MQTT URL starts with mqtt://"))?;
            let addr = tokio::net::lookup_host(hostport)
                .await?
                .next()
                .ok_or_else(|| anyhow!("{hostport} resolved to nothing"))?;
            return Ok(Self {
                proto,
                ws: None,
                addr,
            });
        }
        let target = Target::resolve(url, false).await?;
        Ok(Self {
            proto,
            addr: target.addr,
            ws: Some(target),
        })
    }
}

enum Out {
    Ws(WsMessage),
    Raw(Vec<u8>),
}

/// An open connection.
pub struct Link {
    proto: Proto,
    tx: mpsc::Sender<Out>,
    closed: Arc<AtomicBool>,
    next_id: std::sync::atomic::AtomicU32,
}

/// Messages a connection's writer holds before a publish counts as not
/// sent.
const QUEUE: usize = 1024;

impl Link {
    pub async fn connect(
        end: &Endpoint,
        name: &str,
        timeout: Duration,
        on: OnBody,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::channel(QUEUE);
        let closed = Arc::new(AtomicBool::new(false));
        tokio::time::timeout(timeout, open(end, name, tx.clone(), rx, closed.clone(), on))
            .await
            .map_err(|_| anyhow!("handshake timed out"))??;
        Ok(Self {
            proto: end.proto,
            tx,
            closed,
            next_id: 10.into(),
        })
    }

    /// Whether the server has closed the connection.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed) || self.tx.is_closed()
    }

    pub async fn subscribe(&self, pattern: &str) -> Result<()> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let out = match self.proto {
            Proto::Clasp => Out::Ws(clasp_frame(&Message::Subscribe(SubscribeMessage {
                id,
                pattern: pattern.to_string(),
                types: vec![],
                options: None,
            }))?),
            Proto::Mqtt => Out::Raw(mqtt::subscribe(id as u16, pattern)),
            Proto::Centrifugo => Out::Ws(WsMessage::text(
                serde_json::json!({"id": id, "subscribe": {"channel": pattern}}).to_string(),
            )),
        };
        self.tx.send(out).await.map_err(|_| anyhow!("closed"))
    }

    /// Queue `body` for `topic`. False when the connection's queue is full
    /// or closed: the message is not sent.
    pub fn publish(&self, topic: &str, body: &[u8]) -> bool {
        let out = match self.proto {
            Proto::Clasp => match clasp_frame(&Message::Publish(PublishMessage {
                address: topic.to_string(),
                signal: Some(SignalType::Event),
                value: None,
                payload: Some(Value::Bytes(body.to_vec())),
                samples: None,
                rate: None,
                id: None,
                phase: None,
                timestamp: None,
                timeline: None,
            })) {
                Ok(frame) => Out::Ws(frame),
                Err(_) => return false,
            },
            Proto::Mqtt => Out::Raw(mqtt::publish(topic, body)),
            Proto::Centrifugo => {
                let id = self.next_id.fetch_add(1, Ordering::Relaxed);
                Out::Ws(WsMessage::text(
                    serde_json::json!({"id": id, "publish": {"channel": topic, "data": {"b": hex(body)}}})
                        .to_string(),
                ))
            }
        };
        self.tx.try_send(out).is_ok()
    }
}

fn clasp_frame(message: &Message) -> Result<WsMessage> {
    Ok(WsMessage::Binary(clasp_core::codec::encode(message)?))
}

async fn open(
    end: &Endpoint,
    name: &str,
    tx: mpsc::Sender<Out>,
    rx: mpsc::Receiver<Out>,
    closed: Arc<AtomicBool>,
    on: OnBody,
) -> Result<()> {
    match end.proto {
        Proto::Clasp => {
            let hello = conn::Hello {
                token: None,
                name: name.to_string(),
                acks: false,
                features: &[],
            };
            let ws = conn::connect(
                end.ws.as_ref().unwrap(),
                None,
                hello,
                Duration::from_secs(3600),
            )
            .await?;
            let (sink, mut stream) = ws.split();
            spawn_ws_writer(sink, rx);
            tokio::spawn(async move {
                while let Some(Ok(frame)) = stream.next().await {
                    let WsMessage::Binary(bytes) = frame else {
                        continue;
                    };
                    match clasp_core::codec::decode(&bytes) {
                        Ok((Message::Publish(p), _)) => {
                            if let Some(Value::Bytes(body)) = p.payload.or(p.value) {
                                on(&body);
                            }
                        }
                        Ok((Message::Ping, _)) => {
                            let _ = tx.try_send(Out::Ws(clasp_frame(&Message::Pong).unwrap()));
                        }
                        _ => {}
                    }
                }
                closed.store(true, Ordering::Relaxed);
            });
        }
        Proto::Mqtt => {
            let mut stream = TcpStream::connect(end.addr).await?;
            stream.set_nodelay(true)?;
            stream.write_all(&mqtt::connect(name)).await?;
            let mut buf = Vec::with_capacity(4096);
            loop {
                let mut chunk = [0u8; 64];
                let n = stream.read(&mut chunk).await?;
                if n == 0 {
                    bail!("closed before CONNACK");
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some((packet, used)) = mqtt::parse(&buf)? {
                    match packet {
                        mqtt::Incoming::ConnAck { code: 0 } => {}
                        mqtt::Incoming::ConnAck { code } => bail!("CONNACK refused ({code})"),
                        _ => bail!("expected CONNACK"),
                    }
                    buf.drain(..used);
                    break;
                }
            }
            let (mut read, mut write) = stream.into_split();
            tokio::spawn(async move {
                let mut rx = rx;
                while let Some(out) = rx.recv().await {
                    let Out::Raw(bytes) = out else { continue };
                    if write.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
            });
            tokio::spawn(async move {
                let mut chunk = vec![0u8; 16 * 1024];
                loop {
                    while let Ok(Some((packet, used))) = mqtt::parse(&buf) {
                        if let mqtt::Incoming::Publish { payload } = packet {
                            on(payload);
                        }
                        buf.drain(..used);
                    }
                    match read.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                closed.store(true, Ordering::Relaxed);
            });
        }
        Proto::Centrifugo => {
            let target = end.ws.as_ref().unwrap();
            let stream = TcpStream::connect(target.addr).await?;
            stream.set_nodelay(true)?;
            let (mut ws, _) = tokio_tungstenite::client_async(target.url.as_str(), stream)
                .await
                .context("WebSocket upgrade")?;
            ws.send(WsMessage::text(
                serde_json::json!({"id": 1, "connect": {"name": name}}).to_string(),
            ))
            .await?;
            loop {
                match ws.next().await {
                    Some(Ok(WsMessage::Text(text))) => {
                        let reply: serde_json::Value =
                            serde_json::from_str(text.lines().next().unwrap_or("{}"))?;
                        if reply.get("id").and_then(|v| v.as_u64()) == Some(1) {
                            if let Some(error) = reply.get("error") {
                                bail!("connect refused: {error}");
                            }
                            break;
                        }
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(e.into()),
                    None => bail!("closed during connect"),
                }
            }
            let (sink, mut stream) = ws.split();
            spawn_ws_writer(sink, rx);
            tokio::spawn(async move {
                while let Some(Ok(frame)) = stream.next().await {
                    let WsMessage::Text(text) = frame else {
                        continue;
                    };
                    for line in text.lines() {
                        if line == "{}" {
                            // The server's ping.
                            let _ = tx.try_send(Out::Ws(WsMessage::text("{}")));
                            continue;
                        }
                        let Ok(push) = serde_json::from_str::<serde_json::Value>(line) else {
                            continue;
                        };
                        let body = push
                            .pointer("/push/pub/data/b")
                            .and_then(|b| b.as_str())
                            .and_then(unhex);
                        if let Some(body) = body {
                            on(&body);
                        }
                    }
                }
                closed.store(true, Ordering::Relaxed);
            });
        }
    }
    Ok(())
}

fn spawn_ws_writer<S>(mut sink: S, mut rx: mpsc::Receiver<Out>)
where
    S: futures::Sink<WsMessage> + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        while let Some(out) = rx.recv().await {
            let Out::Ws(message) = out else { continue };
            if sink.send(message).await.is_err() {
                break;
            }
        }
    });
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn hex_round_trips() {
        let bytes = [0u8, 1, 0xab, 0xff];
        assert_eq!(super::unhex(&super::hex(&bytes)).unwrap(), bytes);
    }
}
