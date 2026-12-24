//! Cross-version check: one CLASP Rust client build against one router.
//! rs-compat <ws url> <label>
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clasp_client::Clasp;
use clasp_core::Value;

type Seen = Arc<Mutex<HashMap<String, Vec<Value>>>>;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let url = args.next().unwrap();
    let label = args.next().unwrap();
    let ns = format!("/compat/{label}");
    let mut results: Vec<(String, bool, String)> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| results.push((name.into(), ok, detail));

    let a = Clasp::connect_to(&url).await.expect("connect a");
    let b = Clasp::connect_to(&url).await.expect("connect b");
    let seen: Seen = Default::default();
    let s = seen.clone();
    b.subscribe(&format!("{ns}/**"), move |value, address| {
        s.lock().unwrap().entry(address.to_string()).or_default().push(value);
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.set(&format!("{ns}/p"), 1i64).await.unwrap();
    a.set(&format!("{ns}/p"), 2i64).await.unwrap();
    a.set(&format!("{ns}/text"), "hello").await.unwrap();
    a.emit(&format!("{ns}/e"), 5i64).await.unwrap();
    a.stream(&format!("{ns}/s"), 0.5f64).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    {
        let seen = seen.lock().unwrap();
        let last = |k: &str| seen.get(&format!("{ns}/{k}")).and_then(|v| v.last().cloned());
        check("set delivered, last value wins", last("p") == Some(Value::Int(2)), format!("{:?}", seen.get(&format!("{ns}/p"))));
        check("string value", last("text") == Some(Value::String("hello".into())), String::new());
        check("event delivered", last("e").is_some(), String::new());
        check("stream delivered", last("s").is_some(), String::new());
        check("trailing ** does not match the parent", !seen.contains_key(&ns), String::new());
    }
    let got = a.get(&format!("{ns}/p")).await;
    check("get by the writer", matches!(got, Ok(Value::Int(2))), format!("{got:?}"));
    let fresh = Clasp::connect_to(&url).await.expect("connect fresh");
    let got = fresh.get(&format!("{ns}/text")).await;
    check("get by another client", matches!(&got, Ok(Value::String(s)) if s == "hello"), format!("{got:?}"));
    let t0 = Instant::now();
    let missing = tokio::time::timeout(Duration::from_secs(8), fresh.get(&format!("{ns}/missing"))).await;
    check(
        "get of a missing address ends",
        missing.is_ok(),
        format!("{missing:?} after {} ms", t0.elapsed().as_millis()),
    );
    let late = Clasp::connect_to(&url).await.expect("connect late");
    let late_seen: Seen = Default::default();
    let l = late_seen.clone();
    late.subscribe(&format!("{ns}/**"), move |value, address| {
        l.lock().unwrap().entry(address.to_string()).or_default().push(value);
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    {
        let ls = late_seen.lock().unwrap();
        check(
            "late joiner gets current values",
            ls.get(&format!("{ns}/p")).and_then(|v| v.last()) == Some(&Value::Int(2)),
            format!("{:?}", ls.keys().collect::<Vec<_>>()),
        );
        check("late joiner gets no events", !ls.contains_key(&format!("{ns}/e")), String::new());
    }
    for c in [&a, &b, &fresh, &late] {
        c.close().await;
    }
    let out: Vec<String> = results
        .iter()
        .map(|(n, ok, d)| format!("{{\"name\":{n:?},\"ok\":{ok},\"detail\":{d:?}}}"))
        .collect();
    println!("{{\"label\":{label:?},\"url\":{url:?},\"results\":[{}]}}", out.join(","));
}
