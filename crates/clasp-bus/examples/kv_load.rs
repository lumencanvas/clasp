//! Load on the param buckets the way relay pods put it there, without the
//! relays: how many param writes a second one bucket (one JetStream stream,
//! one Raft group) takes, against the same load spread over every bucket,
//! and how long a room-sized scan takes meanwhile.
//!
//! Each simulated pod has its own NATS connection and, like a pod's
//! write-back flush, keeps up to `--inflight` `put_if_newer` calls running
//! (a read, then a compare-and-set publish). A scanner reads one room's
//! params at a time with `scan`, as a pod does when a client subscribes.
//!
//! ```text
//! cargo run --release -p clasp-bus --features nats --example kv_load -- \
//!     --url nats://127.0.0.1:14221 --replicas 3 --buckets 1 --pods 5 --secs 30
//! ```
//!
//! Options: `--url`, `--replicas` (of new buckets), `--buckets` (how many
//! buckets the namespaces land in, 1 to 16), `--pods`, `--inflight` (writes
//! in flight per pod, 32 like the relay), `--rate` (writes a second in all;
//! 0 for as fast as they go), `--keys` (params), `--room` (params a room, so
//! a scan reads this many), `--secs`, `--prefix` (bucket name prefix; a
//! fresh one each run unless given). The buckets are deleted at the end.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use clasp_bus::param_kv::{bucket_of, kv_key, KvValue, ParamKv, ParamKvConfig, KV_BUCKETS};
use std::sync::Mutex;

struct Opts {
    url: String,
    replicas: usize,
    buckets: usize,
    pods: usize,
    inflight: usize,
    rate: u64,
    keys: usize,
    room: usize,
    secs: u64,
    prefix: String,
}

fn opts() -> Opts {
    let mut o = Opts {
        url: "nats://127.0.0.1:4222".into(),
        replicas: 1,
        buckets: 1,
        pods: 5,
        inflight: 32,
        rate: 0,
        keys: 10_000,
        room: 10,
        secs: 30,
        prefix: format!(
            "kvload{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
        ),
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    for pair in args.chunks(2) {
        let value = pair.get(1).cloned().unwrap_or_default();
        let num = || value.parse::<u64>().expect("a number");
        match pair[0].as_str() {
            "--url" => o.url = value.clone(),
            "--replicas" => o.replicas = num() as usize,
            "--buckets" => o.buckets = (num() as usize).clamp(1, KV_BUCKETS),
            "--pods" => o.pods = num() as usize,
            "--inflight" => o.inflight = num() as usize,
            "--rate" => o.rate = num(),
            "--keys" => o.keys = num() as usize,
            "--room" => o.room = num() as usize,
            "--secs" => o.secs = num(),
            "--prefix" => o.prefix = value.clone(),
            other => panic!("unknown option {other}"),
        }
    }
    o
}

/// One namespace per bucket for the first `n` buckets.
fn namespaces(n: usize) -> Vec<String> {
    let mut found: Vec<Option<String>> = vec![None; KV_BUCKETS];
    for i in 0.. {
        let ns = format!("ns{i}");
        let b = bucket_of(&kv_key(&format!("/{ns}/x")).unwrap()).unwrap();
        found[b].get_or_insert(ns);
        if found.iter().filter(|f| f.is_some()).count() == KV_BUCKETS {
            break;
        }
    }
    found.into_iter().flatten().take(n).collect()
}

/// Param `i`: rooms of `room` params, the rooms dealt round the namespaces.
fn address(ns: &[String], room: usize, i: usize) -> String {
    let r = i / room;
    format!("/{}/r{}/p{}", ns[r % ns.len()], r, i % room)
}

fn pct(sorted: &[u32], p: f64) -> u32 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() - 1) as f64 * p) as usize]
}

#[derive(Default)]
struct Tally {
    put_us: Vec<u32>,
    put_errors: u64,
    scan_us: Vec<u32>,
    scan_all: Vec<u32>,
    scan_errors: u64,
    scanned: u64,
}

#[tokio::main]
async fn main() {
    let o = Arc::new(opts());
    let ns = Arc::new(namespaces(o.buckets));
    let mut kvs = Vec::new();
    for _ in 0..o.pods + 1 {
        let client = async_nats::connect(&o.url).await.expect("connect");
        let config = ParamKvConfig {
            prefix: o.prefix.clone(),
            replicas: o.replicas,
            memory: false,
        };
        kvs.push(Arc::new(ParamKv::open(client, config).await.expect("open")));
    }
    eprintln!(
        "{} pods x {} in flight, {} params in rooms of {}, namespaces {:?}, buckets {}-*",
        o.pods, o.inflight, o.keys, o.room, ns, o.prefix
    );
    let revision = Arc::new(AtomicU64::new(1));
    let next = Arc::new(AtomicU64::new(0));
    let tally = Arc::new(Mutex::new(Tally::default()));
    let start = Instant::now();
    let end = start + Duration::from_secs(o.secs);
    let frame = Bytes::from(vec![0u8; 64]);
    let workers = o.pods * o.inflight;
    let mut tasks = Vec::new();
    for w in 0..workers {
        let (o, ns, kv) = (o.clone(), ns.clone(), kvs[w % o.pods].clone());
        let (revision, next, tally, frame) =
            (revision.clone(), next.clone(), tally.clone(), frame.clone());
        tasks.push(tokio::spawn(async move {
            let gap = (o.rate > 0).then(|| Duration::from_secs_f64(workers as f64 / o.rate as f64));
            let mut due = Instant::now();
            while Instant::now() < end {
                if let Some(gap) = gap {
                    due += gap;
                    tokio::time::sleep_until(due.into()).await;
                }
                let i = next.fetch_add(1, Ordering::Relaxed) as usize % o.keys;
                let value = KvValue {
                    revision: revision.fetch_add(1, Ordering::Relaxed),
                    origin: format!("pod{}", w % o.pods),
                    frame: frame.clone(),
                    lock: None,
                };
                let t = Instant::now();
                let ok = kv
                    .put_if_newer(&address(&ns, o.room, i), &value, None)
                    .await
                    .is_ok();
                let us = t.elapsed().as_micros().min(u32::MAX as u128) as u32;
                let mut tally = tally.lock().unwrap();
                tally.put_us.push(us);
                tally.put_errors += u64::from(!ok);
            }
        }));
    }
    {
        let (o, ns, kv, tally) = (o.clone(), ns.clone(), kvs[o.pods].clone(), tally.clone());
        tasks.push(tokio::spawn(async move {
            let mut room = 0usize;
            while Instant::now() < end {
                let first = address(&ns, o.room, room * o.room);
                let filter = kv_key(&first).unwrap();
                let filter = format!("{}.*", &filter[..filter.rfind('.').unwrap()]);
                let t = Instant::now();
                let scan = kv.scan(&filter).await;
                let us = t.elapsed().as_micros().min(u32::MAX as u128) as u32;
                {
                    let mut tally = tally.lock().unwrap();
                    tally.scan_us.push(us);
                    tally.scan_all.push(us);
                    if let Some(e) = scan.errors.first() {
                        if tally.scan_errors == 0 {
                            eprintln!("first scan error: {e}");
                        }
                        tally.scan_errors += 1;
                    }
                    tally.scanned += scan.values.len() as u64;
                }
                room = (room + 1) % (o.keys / o.room).max(1);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }));
    }
    let mut last = 0usize;
    while Instant::now() < end {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let mut tally = tally.lock().unwrap();
        let mut window: Vec<u32> = tally.put_us[last..].to_vec();
        last = tally.put_us.len();
        window.sort_unstable();
        let mut scans = tally.scan_us.clone();
        scans.sort_unstable();
        eprintln!(
            "t={:>3}s puts/s {:>6} p50 {:>6} p99 {:>7} us  errors {}  scans {} p99 {} us errors {}",
            start.elapsed().as_secs(),
            window.len() / 5,
            pct(&window, 0.5),
            pct(&window, 0.99),
            tally.put_errors,
            scans.len(),
            pct(&scans, 0.99),
            tally.scan_errors
        );
        tally.scan_us.clear();
    }
    for t in tasks {
        let _ = t.await;
    }
    // Leave no buckets behind: idle streams still cost the servers Raft
    // heartbeats and would weigh on the next run.
    let client = async_nats::connect(&o.url).await.expect("connect");
    let js = async_nats::jetstream::new(client);
    for name in kvs[0].bucket_names() {
        let _ = js.delete_key_value(name).await;
    }
    let mut tally = tally.lock().unwrap();
    tally.put_us.sort_unstable();
    tally.scan_all.sort_unstable();
    let secs = start.elapsed().as_secs_f64();
    println!(
        "{{\"buckets\":{},\"pods\":{},\"inflight\":{},\"rate\":{},\"puts_per_sec\":{:.0},\"put_p50_us\":{},\"put_p99_us\":{},\"put_errors\":{},\"scan_p99_us\":{},\"scan_max_us\":{},\"scan_errors\":{},\"scanned\":{}}}",
        o.buckets,
        o.pods,
        o.inflight,
        o.rate,
        tally.put_us.len() as f64 / secs,
        pct(&tally.put_us, 0.5),
        pct(&tally.put_us, 0.99),
        tally.put_errors,
        pct(&tally.scan_all, 0.99),
        tally.scan_all.last().copied().unwrap_or(0),
        tally.scan_errors,
        tally.scanned
    );
}
