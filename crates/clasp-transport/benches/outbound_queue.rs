//! Cost of a coalescing push: on a queue that keeps up (a few entries) and
//! on one that is full (a slow client), where the cost matters most.

use std::sync::Arc;

use clasp_transport::{DropPolicy, OutboundQueue};
use criterion::{black_box, criterion_group, criterion_main, Criterion};

fn keys(n: usize) -> Vec<Arc<str>> {
    (0..n)
        .map(|i| Arc::from(format!("/app/room/{i}/param").as_str()))
        .collect()
}

fn queue(capacity: usize, keys: &[Arc<str>]) -> OutboundQueue<u64> {
    let mut q = OutboundQueue::new(capacity);
    for (i, key) in keys.iter().enumerate() {
        q.push(i as u64, DropPolicy::Coalesce, Some(Arc::clone(key)));
    }
    q
}

fn bench(c: &mut Criterion) {
    let few = keys(4);
    c.bench_function("coalesce: push and drain, queue keeps up", |b| {
        let mut q: OutboundQueue<u64> = OutboundQueue::new(1000);
        let mut i = 0usize;
        b.iter(|| {
            q.push(
                i as u64,
                DropPolicy::Coalesce,
                Some(Arc::clone(&few[i % 4])),
            );
            black_box(q.pop_front());
            i += 1;
        })
    });

    let full = keys(1000);
    c.bench_function("coalesce: full queue, key at the back", |b| {
        let mut q = queue(1000, &full);
        let last = Arc::clone(&full[999]);
        b.iter(|| black_box(q.push(1, DropPolicy::Coalesce, Some(Arc::clone(&last)))))
    });

    let more = keys(2000);
    c.bench_function("coalesce: full queue, new key", |b| {
        let mut q = queue(1000, &more[..1000]);
        let mut i = 1000usize;
        b.iter(|| {
            let key = Arc::clone(&more[i % 2000]);
            black_box(q.push(1, DropPolicy::Coalesce, Some(key)));
            i += 1;
        })
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
