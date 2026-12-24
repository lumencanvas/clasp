//! `clasp-compare`: the same load against CLASP, MQTT brokers and
//! Centrifugo, measured by the same code.
//!
//! Every message body is 64 bytes: the send time, the publisher and a
//! sequence number, then padding. Publishers and subscribers share this
//! process, so latency needs no clock sync. A publisher's own copy of a
//! message (MQTT and Centrifugo send it one when it is subscribed to the
//! topic it publishes on) is not counted.

pub mod mqtt;
pub mod wire;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use serde::Serialize;

use crate::stats::{self, ClientUsage, Shards, Summary};
use wire::{Endpoint, Link, Proto};

/// The load shapes, as in `scenarios/` for clasp-bench.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Connections that subscribe to a topic each and stay quiet.
    Idle,
    /// One publisher, every other connection subscribed to its topic.
    Fanout,
    /// Rooms of `room` connections; each publishes to its room every
    /// `1 / rate` seconds and hears the others.
    Rooms,
    /// Every connection but one publishes to its own topic; the last one
    /// subscribes to all of them.
    Fanin,
}

#[derive(Debug, Clone, Serialize)]
pub struct Options {
    pub proto: Proto,
    pub url: String,
    pub kind: Kind,
    pub connections: usize,
    pub room: usize,
    /// Messages a second from each publisher.
    pub rate: f64,
    pub warmup_secs: f64,
    pub secs: f64,
    pub connect_rate: f64,
    pub connect_timeout_secs: f64,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub options: Options,
    pub connected: u64,
    pub failures: BTreeMap<String, u64>,
    pub connect_us: Summary,
    pub open_at_end: u64,
    pub sent: u64,
    pub not_sent: u64,
    pub expected: u64,
    pub delivered: u64,
    pub delivery_ratio: f64,
    pub delivered_per_sec: f64,
    pub latency_us: Summary,
    pub client: ClientUsage,
}

const BODY: usize = 64;

struct Plan {
    subscribe: Vec<String>,
    publish: Option<String>,
}

fn plan(o: &Options, i: usize) -> Plan {
    let p = o.proto;
    match o.kind {
        Kind::Idle => Plan {
            subscribe: vec![p.topic(&format!("idle/{i}"))],
            publish: None,
        },
        Kind::Fanout if i == 0 => Plan {
            subscribe: vec![],
            publish: Some(p.topic("fan")),
        },
        Kind::Fanout => Plan {
            subscribe: vec![p.topic("fan")],
            publish: None,
        },
        Kind::Rooms => {
            let room = p.topic(&format!("room/{}", i / o.room.max(1)));
            Plan {
                subscribe: vec![room.clone()],
                publish: Some(room),
            }
        }
        Kind::Fanin if i + 1 == o.connections => Plan {
            subscribe: match p.wildcard("fanin") {
                Some(pattern) => vec![pattern],
                None => (0..i).map(|n| p.topic(&format!("fanin/{n}"))).collect(),
            },
            publish: None,
        },
        Kind::Fanin => Plan {
            subscribe: vec![],
            publish: Some(p.topic(&format!("fanin/{i}"))),
        },
    }
}

/// Copies of one message that count: everyone on the topic but the sender.
fn receivers(o: &Options) -> u64 {
    match o.kind {
        Kind::Idle => 0,
        Kind::Fanout => o.connections.saturating_sub(1) as u64,
        Kind::Rooms => o.room.saturating_sub(1) as u64,
        Kind::Fanin => 1,
    }
}

struct Shared {
    clock: Instant,
    /// The measured window, in nanoseconds since `clock`.
    window: Mutex<(u64, u64)>,
    latency: Shards,
    delivered: AtomicU64,
    sent: AtomicU64,
    not_sent: AtomicU64,
    stop: AtomicBool,
}

impl Shared {
    fn now_ns(&self) -> u64 {
        self.clock.elapsed().as_nanos() as u64
    }
    fn in_window(&self, ns: u64) -> bool {
        let (from, to) = *self.window.lock().unwrap();
        from > 0 && ns >= from && ns < to
    }
}

fn body(sent_ns: u64, publisher: u32, seq: u64) -> [u8; BODY] {
    let mut b = [0x5a; BODY];
    b[..8].copy_from_slice(&sent_ns.to_be_bytes());
    b[8..12].copy_from_slice(&publisher.to_be_bytes());
    b[12..20].copy_from_slice(&seq.to_be_bytes());
    b
}

pub async fn run(o: Options) -> Result<Report> {
    let end = Endpoint::resolve(o.proto, &o.url).await?;
    let shared = Arc::new(Shared {
        clock: Instant::now(),
        window: Mutex::new((0, 0)),
        latency: Shards::new(o.connections.max(1)),
        delivered: AtomicU64::new(0),
        sent: AtomicU64::new(0),
        not_sent: AtomicU64::new(0),
        stop: AtomicBool::new(false),
    });
    let started = Instant::now();

    // Connect at `connect_rate`, each in its own task.
    let mut connects = Vec::with_capacity(o.connections);
    let gap = Duration::from_secs_f64(1.0 / o.connect_rate.max(1.0));
    let mut tick = tokio::time::interval(gap);
    for i in 0..o.connections {
        tick.tick().await;
        let shared = shared.clone();
        let end = end.clone();
        let timeout = Duration::from_secs_f64(o.connect_timeout_secs);
        let me = i as u32;
        connects.push(tokio::spawn(async move {
            let s = shared.clone();
            let on: wire::OnBody = Arc::new(move |b: &[u8]| {
                if b.len() < 20 {
                    return;
                }
                let sent_ns = u64::from_be_bytes(b[..8].try_into().unwrap());
                let publisher = u32::from_be_bytes(b[8..12].try_into().unwrap());
                if publisher == me || !s.in_window(sent_ns) {
                    return;
                }
                let us = s.now_ns().saturating_sub(sent_ns) / 1000;
                s.latency.record(me as usize, us);
                s.delivered.fetch_add(1, Ordering::Relaxed);
            });
            let t0 = Instant::now();
            let link = Link::connect(&end, &format!("bench-{i}"), timeout, on).await;
            (link, t0.elapsed())
        }));
    }
    let mut links = Vec::with_capacity(o.connections);
    let mut failures = BTreeMap::new();
    let mut connect_h = stats::histogram();
    for c in connects {
        match c.await? {
            (Ok(link), took) => {
                let _ = connect_h.record(took.as_micros() as u64);
                links.push(Some(link));
            }
            (Err(e), _) => {
                *failures.entry(crate::conn::failure_kind(&e)).or_insert(0) += 1;
                links.push(None);
            }
        }
    }
    let connected = links.iter().filter(|l| l.is_some()).count() as u64;

    for (i, link) in links.iter().enumerate() {
        if let Some(link) = link {
            for pattern in plan(&o, i).subscribe {
                let _ = link.subscribe(&pattern).await;
            }
        }
    }
    tokio::time::sleep(Duration::from_secs(2)).await;

    // Publishers start at a random phase so rooms do not send in step.
    let links: Arc<Vec<Option<Link>>> = Arc::new(links);
    let mut publishers = Vec::new();
    if o.rate > 0.0 {
        for i in 0..o.connections {
            let Some(topic) = plan(&o, i).publish else {
                continue;
            };
            if links[i].is_none() {
                continue;
            }
            let (links, shared) = (links.clone(), shared.clone());
            let every = Duration::from_secs_f64(1.0 / o.rate);
            let phase = every.mul_f64((i as f64 * 0.618_034) % 1.0);
            publishers.push(tokio::spawn(async move {
                tokio::time::sleep(phase).await;
                let mut tick = tokio::time::interval(every);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut seq = 0u64;
                while !shared.stop.load(Ordering::Relaxed) {
                    tick.tick().await;
                    let now = shared.now_ns();
                    seq += 1;
                    let link = links[i].as_ref().unwrap();
                    let counted = shared.in_window(now);
                    if link.publish(&topic, &body(now, i as u32, seq)) {
                        if counted {
                            shared.sent.fetch_add(1, Ordering::Relaxed);
                        }
                    } else if counted {
                        shared.not_sent.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }));
        }
    }

    tokio::time::sleep(Duration::from_secs_f64(o.warmup_secs)).await;
    let from = shared.now_ns();
    let to = from + (o.secs * 1e9) as u64;
    *shared.window.lock().unwrap() = (from, to);
    tokio::time::sleep(Duration::from_secs_f64(o.secs)).await;
    // Let what was sent in the window arrive.
    tokio::time::sleep(Duration::from_secs(3)).await;
    shared.stop.store(true, Ordering::Relaxed);
    for p in publishers {
        p.abort();
    }

    let open_at_end = links.iter().flatten().filter(|l| !l.is_closed()).count() as u64;
    let sent = shared.sent.load(Ordering::Relaxed);
    let expected = sent * receivers(&o);
    let delivered = shared.delivered.load(Ordering::Relaxed);
    let latency = shared.latency.merged();
    Ok(Report {
        connected,
        failures,
        connect_us: Summary::of(&connect_h),
        open_at_end,
        sent,
        not_sent: shared.not_sent.load(Ordering::Relaxed),
        expected,
        delivered,
        delivery_ratio: if expected > 0 {
            delivered as f64 / expected as f64
        } else {
            0.0
        },
        delivered_per_sec: delivered as f64 / o.secs,
        latency_us: Summary::of(&latency),
        client: ClientUsage::now(started.elapsed().as_secs_f64()),
        options: o,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(kind: Kind, proto: Proto) -> Options {
        Options {
            proto,
            url: String::new(),
            kind,
            connections: 101,
            room: 50,
            rate: 1.0,
            warmup_secs: 0.0,
            secs: 1.0,
            connect_rate: 1.0,
            connect_timeout_secs: 1.0,
        }
    }

    #[test]
    fn plans_and_receivers() {
        let o = options(Kind::Fanin, Proto::Centrifugo);
        assert_eq!(
            plan(&o, 100).subscribe.len(),
            100,
            "no wildcards: every topic"
        );
        assert_eq!(plan(&o, 3).publish.as_deref(), Some("bench/fanin/3"));
        let o = options(Kind::Fanin, Proto::Clasp);
        assert_eq!(plan(&o, 100).subscribe, vec!["/bench/fanin/**".to_string()]);
        let o = options(Kind::Rooms, Proto::Mqtt);
        assert_eq!(plan(&o, 49).subscribe, vec!["bench/room/0".to_string()]);
        assert_eq!(plan(&o, 50).publish.as_deref(), Some("bench/room/1"));
        assert_eq!(receivers(&o), 49);
        assert_eq!(receivers(&options(Kind::Fanout, Proto::Mqtt)), 100);
    }

    #[test]
    fn a_body_carries_its_stamp() {
        let b = body(123, 7, 9);
        assert_eq!(u64::from_be_bytes(b[..8].try_into().unwrap()), 123);
        assert_eq!(u32::from_be_bytes(b[8..12].try_into().unwrap()), 7);
        assert_eq!(b.len(), BODY);
    }
}
