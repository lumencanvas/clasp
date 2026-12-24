//! Fanout load test against running routers: P publishers emit events at a
//! fixed rate, N subscribers on `/load/**` count what arrives and how late.
//! Events carry their send time, so client and routers must share a clock
//! (one machine, or synchronized hosts).
//!
//! ```text
//! cargo run --release -p clasp-e2e --bin fanout-load -- \
//!     PUB_URLS SUB_URLS N_SUBS N_PUBS RATE_PER_PUB SECS
//! ```
//!
//! `*_URLS` are comma separated; clients are spread over them round robin,
//! so publishers and subscribers can sit on different pods of a cluster.
//! The router's session limit must allow N_SUBS + N_PUBS connections.
//! Latencies are reported as power-of-two bucket upper bounds.
use clasp_client::Clasp;
use clasp_core::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_micros() as i64
}

struct Stats {
    received: AtomicU64,
    // latency buckets: index = floor(log2(us)), 0..40
    buckets: Vec<AtomicU64>,
    max_us: AtomicU64,
}

impl Stats {
    fn record(&self, sent_us: i64) {
        self.received.fetch_add(1, Ordering::Relaxed);
        let lat = (now_us() - sent_us).max(1) as u64;
        let b = 63 - lat.leading_zeros() as usize;
        self.buckets[b.min(39)].fetch_add(1, Ordering::Relaxed);
        self.max_us.fetch_max(lat, Ordering::Relaxed);
    }
    fn percentile(&self, p: f64) -> u64 {
        let total: u64 = self.buckets.iter().map(|b| b.load(Ordering::Relaxed)).sum();
        let target = (total as f64 * p).ceil() as u64;
        let mut acc = 0;
        for (i, b) in self.buckets.iter().enumerate() {
            acc += b.load(Ordering::Relaxed);
            if acc >= target {
                return 1u64 << (i + 1); // upper bound of the bucket
            }
        }
        0
    }
}

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let pub_urls: Vec<String> = a[1].split(',').map(String::from).collect();
    let sub_urls: Vec<String> = a[2].split(',').map(String::from).collect();
    let n_subs: usize = a[3].parse().unwrap();
    let n_pubs: usize = a[4].parse().unwrap();
    let rate: u64 = a[5].parse().unwrap();
    let secs: u64 = a[6].parse().unwrap();

    let stats = Arc::new(Stats {
        received: AtomicU64::new(0),
        buckets: (0..40).map(|_| AtomicU64::new(0)).collect(),
        max_us: AtomicU64::new(0),
    });
    let mut subs = Vec::new();
    for i in 0..n_subs {
        let url = &sub_urls[i % sub_urls.len()];
        let c = Clasp::builder(url)
            .name("sub")
            .connect()
            .await
            .expect("sub connect");
        let st = Arc::clone(&stats);
        c.subscribe("/load/**", move |v, _| {
            if let Value::Int(t) = v {
                st.record(t);
            }
        })
        .await
        .unwrap();
        subs.push(c);
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;

    let sent = Arc::new(AtomicU64::new(0));
    let start = Instant::now();
    let mut tasks = Vec::new();
    for i in 0..n_pubs {
        let url = pub_urls[i % pub_urls.len()].clone();
        let sent = Arc::clone(&sent);
        tasks.push(tokio::spawn(async move {
            let c = Clasp::builder(&url)
                .name("pub")
                .connect()
                .await
                .expect("pub connect");
            let addr = format!("/load/p{i}");
            let period = Duration::from_nanos(1_000_000_000 / rate.max(1));
            let mut next = Instant::now();
            let end = Instant::now() + Duration::from_secs(secs);
            while Instant::now() < end {
                if c.emit(&addr, Value::Int(now_us())).await.is_ok() {
                    sent.fetch_add(1, Ordering::Relaxed);
                }
                next += period;
                let now = Instant::now();
                if next > now {
                    tokio::time::sleep(next - now).await;
                } else if now - next > Duration::from_millis(100) {
                    next = now; // fell behind; do not burst to catch up
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
            c.close().await;
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    let elapsed = start.elapsed().as_secs_f64() - 2.0;
    let sent = sent.load(Ordering::Relaxed);
    let expected = sent * n_subs as u64;
    let got = stats.received.load(Ordering::Relaxed);
    println!(
        "subs={n_subs} pubs={n_pubs} rate/pub={rate} secs={secs} sent={sent} events/s={:.0} \
         deliveries={got}/{expected} ({:.2}% lost) deliveries/s={:.0} p50<={}us p99<={}us max={}us",
        sent as f64 / elapsed,
        100.0 * (expected.saturating_sub(got)) as f64 / expected.max(1) as f64,
        got as f64 / elapsed,
        stats.percentile(0.50),
        stats.percentile(0.99),
        stats.max_us.load(Ordering::Relaxed),
    );
    for c in subs {
        c.close().await;
    }
}
