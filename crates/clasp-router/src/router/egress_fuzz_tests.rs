//! Long randomized runs of the egress test: a structured fuzzer for router
//! message sequences, run nightly in CI (`.github/workflows/fuzz.yml`).
//!
//! Each seed drives clients with different scopes through random
//! SUBSCRIBE, SET, PUBLISH, BUNDLE, GET, QUERY, ANNOUNCE, P2P and gesture
//! traffic (see [`super::egress_tests`]). A seed fails when the egress
//! oracle saw a frame a session may not see, or when any thread panicked,
//! including tasks the router spawned, whose panics a test does not see
//! otherwise. A failing seed is printed and reproduces with
//! `CLASP_FUZZ_SEED_START=<seed> CLASP_FUZZ_SEEDS=1`.
//!
//! ```text
//! CLASP_FUZZ_SEEDS=200 CLASP_FUZZ_STEPS=2000 \
//!   cargo test -p clasp-router --lib -- --ignored --exact \
//!   router::egress_fuzz_tests::random_traffic_long_run
//! ```

use super::egress_tests::run;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn env_u64(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Ok(v) => v
            .parse()
            .unwrap_or_else(|_| panic!("{name} must be a number, got {v:?}")),
        Err(_) => default,
    }
}

/// Counts panics on any thread while it is installed, and keeps the
/// default report (message and location) on stderr.
fn panic_counter() -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        seen.fetch_add(1, Ordering::SeqCst);
        default(info);
    }));
    count
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "long run for the nightly fuzz job; see the module docs"]
async fn random_traffic_long_run() {
    let start = env_u64("CLASP_FUZZ_SEED_START", {
        // A different range every night unless one is asked for.
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(1)
    });
    let seeds = env_u64("CLASP_FUZZ_SEEDS", 50);
    let steps = env_u64("CLASP_FUZZ_STEPS", 1000);
    let panics = panic_counter();
    eprintln!(
        "egress fuzz: seeds {start}..{} with {steps} steps",
        start + seeds
    );
    for seed in start..start + seeds {
        eprintln!("egress fuzz: seed {seed}");
        let outcome = tokio::spawn(run(seed, steps)).await;
        let panicked = panics.load(Ordering::SeqCst);
        assert!(
            outcome.is_ok() && panicked == 0,
            "egress fuzz: seed {seed} failed ({panicked} panic(s), see above); \
             reproduce with CLASP_FUZZ_SEED_START={seed} CLASP_FUZZ_SEEDS=1 \
             CLASP_FUZZ_STEPS={steps}"
        );
    }
}
