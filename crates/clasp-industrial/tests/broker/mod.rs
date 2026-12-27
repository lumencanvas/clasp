//! A small MQTT 3.1.1 broker for tests and the Sparkplug simulator: QoS 0
//! and 1, retained messages, `+` and `#` filters, last wills. Built on
//! rumqttc's packet codec. `cut` drops every client at once, as a broker
//! that goes away does, so their wills go out.

#![allow(dead_code)]

use bytes::BytesMut;
use rumqttc::mqttbytes::v4::{
    ConnAck, ConnectReturnCode, Packet, PingResp, PubAck, Publish, SubAck, SubscribeReasonCode,
};
use rumqttc::mqttbytes::QoS;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

const MOST: usize = 1 << 20;

/// A client: where its messages go, and the filters it subscribed.
type Client = (mpsc::UnboundedSender<Publish>, Vec<(String, QoS)>);

#[derive(Default)]
struct State {
    next: u64,
    clients: HashMap<u64, Client>,
    retained: HashMap<String, Publish>,
}

pub struct Broker {
    pub port: u16,
    state: Arc<Mutex<State>>,
    cut: broadcast::Sender<()>,
    task: JoinHandle<()>,
}

impl Broker {
    /// A broker on `addr` (`127.0.0.1:0` for any free port).
    pub async fn start(addr: &str) -> Broker {
        let listener = TcpListener::bind(addr).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State::default()));
        let (cut, _) = broadcast::channel(4);
        let task = tokio::spawn({
            let state = Arc::clone(&state);
            let cut = cut.clone();
            async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let id = {
                        let mut s = state.lock().unwrap();
                        s.next += 1;
                        s.next
                    };
                    tokio::spawn(serve(stream, id, Arc::clone(&state), cut.subscribe()));
                }
            }
        });
        Broker {
            port,
            state,
            cut,
            task,
        }
    }

    /// Drop every client, as if the network went.
    pub fn cut(&self) {
        let _ = self.cut.send(());
    }

    pub fn stop(self) {
        self.cut();
        self.task.abort();
    }
}

/// Whether the topic filter `filter` takes `topic`.
pub fn matches(filter: &str, topic: &str) -> bool {
    let mut f = filter.split('/');
    let mut t = topic.split('/');
    loop {
        match (f.next(), t.next()) {
            (Some("#"), _) => return true,
            (Some("+"), Some(_)) => {}
            (Some(a), Some(b)) if a == b => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

fn route(state: &Mutex<State>, publish: Publish) {
    let mut s = state.lock().unwrap();
    if publish.retain {
        if publish.payload.is_empty() {
            s.retained.remove(&publish.topic);
        } else {
            s.retained.insert(publish.topic.clone(), publish.clone());
        }
    }
    for (tx, filters) in s.clients.values() {
        if let Some((_, qos)) = filters.iter().find(|(f, _)| matches(f, &publish.topic)) {
            let mut copy = publish.clone();
            copy.retain = false;
            copy.qos = lower(*qos, publish.qos);
            let _ = tx.send(copy);
        }
    }
}

fn lower(a: QoS, b: QoS) -> QoS {
    if (a as u8) < (b as u8) {
        a
    } else {
        b
    }
}

async fn serve(
    stream: TcpStream,
    id: u64,
    state: Arc<Mutex<State>>,
    mut cut: broadcast::Receiver<()>,
) {
    let (mut reader, mut writer) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Publish>();
    let mut input = BytesMut::new();
    let mut will = None;
    let mut clean = false;
    let mut pkid: u16 = 0;
    'outer: loop {
        // Every whole packet in hand.
        loop {
            let packet = match Packet::read(&mut input, MOST) {
                Ok(packet) => packet,
                Err(rumqttc::mqttbytes::Error::InsufficientBytes(_)) => break,
                Err(_) => break 'outer,
            };
            let mut out = BytesMut::new();
            match packet {
                Packet::Connect(connect) => {
                    will = connect.last_will;
                    state
                        .lock()
                        .unwrap()
                        .clients
                        .insert(id, (tx.clone(), vec![]));
                    ConnAck::new(ConnectReturnCode::Success, false)
                        .write(&mut out)
                        .unwrap();
                }
                Packet::Subscribe(subscribe) => {
                    let mut codes = vec![];
                    let mut retained = vec![];
                    {
                        let mut s = state.lock().unwrap();
                        for filter in &subscribe.filters {
                            codes.push(SubscribeReasonCode::Success(filter.qos));
                            retained.extend(
                                s.retained
                                    .values()
                                    .filter(|p| matches(&filter.path, &p.topic))
                                    .cloned(),
                            );
                        }
                        if let Some((_, filters)) = s.clients.get_mut(&id) {
                            filters
                                .extend(subscribe.filters.iter().map(|f| (f.path.clone(), f.qos)));
                        }
                    }
                    SubAck::new(subscribe.pkid, codes).write(&mut out).unwrap();
                    for p in retained {
                        let _ = tx.send(p);
                    }
                }
                Packet::Publish(publish) => {
                    if publish.qos == QoS::AtLeastOnce {
                        PubAck::new(publish.pkid).write(&mut out).unwrap();
                    }
                    route(&state, publish);
                }
                Packet::PingReq => {
                    PingResp.write(&mut out).unwrap();
                }
                Packet::Disconnect => {
                    clean = true;
                    break 'outer;
                }
                _ => {}
            }
            if !out.is_empty() && writer.write_all(&out).await.is_err() {
                break 'outer;
            }
        }
        let mut chunk = [0u8; 4096];
        tokio::select! {
            read = reader.read(&mut chunk) => match read {
                Ok(0) | Err(_) => break,
                Ok(n) => input.extend_from_slice(&chunk[..n]),
            },
            Some(mut publish) = rx.recv() => {
                if publish.qos != QoS::AtMostOnce {
                    pkid = pkid % u16::MAX + 1;
                    publish.pkid = pkid;
                }
                let mut out = BytesMut::new();
                publish.write(&mut out).unwrap();
                if writer.write_all(&out).await.is_err() {
                    break;
                }
            }
            _ = cut.recv() => break,
        }
    }
    state.lock().unwrap().clients.remove(&id);
    if !clean {
        if let Some(will) = will {
            let mut publish = Publish::new(will.topic, will.qos, will.message);
            publish.retain = will.retain;
            route(&state, publish);
        }
    }
}
