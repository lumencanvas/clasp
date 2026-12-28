//! The search of a bus by secondary address, whole and in steps.

use super::link::Bus;
use super::settings::Settings;
use super::tests::sim;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Line = Arc<Mutex<sim::Line>>;

/// A bus at 9600 baud, whose waits are short.
async fn bus() -> (Bus, Line, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let line = Arc::new(Mutex::new(sim::Line::standard()));
    let server = sim::serve(listener, Arc::clone(&line));
    let options = json!({ "baud": 9600, "slack_ms": 20 });
    let settings = Settings::from_options(&format!("tcp://{addr}"), &options).unwrap();
    (Bus::open(&settings).await.unwrap(), line, server)
}

fn ids(meters: &[mbus_kit::Address]) -> Vec<u32> {
    let mut ids: Vec<u32> = meters.iter().filter_map(|m| m.id_number()).collect();
    ids.sort_unstable();
    ids
}

#[tokio::test]
async fn a_search_goes_on_from_digits() {
    let (mut bus, _, server) = bus().await;
    let long = Duration::from_secs(120);
    let whole = bus.search(&[], long).await.unwrap();
    assert_eq!(
        ids(&whole.meters),
        [11_223_344, 12_345_678, 55_667_788, 87_654_321]
    );
    assert!(whole.complete);
    assert_eq!(whole.stopped_at, None);
    // From 5: what starts 5 to 9.
    let from_5 = bus.search(&[5], long).await.unwrap();
    assert_eq!(ids(&from_5.meters), [55_667_788, 87_654_321]);
    assert!(from_5.complete);
    // From 12: 11223344 comes before it.
    let from_12 = bus.search(&[1, 2], long).await.unwrap();
    assert_eq!(ids(&from_12.meters), [12_345_678, 55_667_788, 87_654_321]);
    // Digits that are not a place to go on from are the start.
    let odd = bus
        .search(&[1, 2, 3, 4, 5, 6, 7, 8, 9], long)
        .await
        .unwrap();
    assert_eq!(ids(&odd.meters).len(), 4);
    server.abort();
}

#[tokio::test]
async fn a_search_in_steps_finds_each_meter_once() {
    let (mut bus, line, server) = bus().await;
    let mut from = Vec::new();
    let mut all = Vec::new();
    let mut steps = 0;
    loop {
        steps += 1;
        assert!(steps < 200, "the steps go nowhere");
        // No time at all: each step tries one run of digits to the end.
        let step = bus.search(&from, Duration::ZERO).await.unwrap();
        all.extend(step.meters);
        // Each step leaves no meter selected.
        assert!(line.lock().unwrap().meters.iter().all(|m| !m.is_selected()));
        match step.stopped_at {
            Some(at) => {
                assert_ne!(at, from, "a step got no further");
                from = at;
            }
            None => {
                assert!(step.complete);
                break;
            }
        }
    }
    assert!(steps > 10, "{steps} steps");
    assert_eq!(ids(&all), [11_223_344, 12_345_678, 55_667_788, 87_654_321]);
    server.abort();
}
