//! The IEC 61850 gateway watching an IED's directory: the iec61850-kit
//! server serving a directory as its files, with disturbance records
//! written into it while the gateway runs. New files are said at
//! `/bay/_files` and saved; what was there first is not, unless
//! files_from is oldest; a file rewritten is new again.

#![cfg(feature = "iec61850")]

use clasp_bridge::BridgeSpec;
use clasp_core::Value;
use iec61850_kit::server::{DirectoryStore, Ied, Server};
use serde_json::json;
use std::path::{Path, PathBuf};

#[path = "iec61850_support/seen.rs"]
mod seen;
use seen::Seen;

const BAY: &str = include_str!("../examples/iec61850_bay.icd");
const FILES: &str = "/bay/_files";

/// A fresh directory for this test.
fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("clasp-61850-files-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    // The temporary directory is a link on macOS; the store names files
    // by where they really are.
    d.canonicalize().unwrap()
}

fn ied(root: &Path) -> String {
    let mut server =
        Server::bind("127.0.0.1:0", Ied::from_scl(BAY, Some("BAY1")).unwrap()).unwrap();
    server.set_file_store(Box::new(DirectoryStore::new(root)));
    let addr = server.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let _ = server.run();
    });
    addr
}

fn spec(addr: String, files: serde_json::Value) -> BridgeSpec {
    let mut options = json!({
        "namespace": "/bay",
        "interval_ms": 200,
        "timeout_ms": 2000,
        "files_every_ms": 1000,
        "points": [{"name": "breaker", "source": "BAY1LD0/XCBR1.Pos.stVal[ST]"}]
    });
    for (k, v) in files.as_object().unwrap() {
        options[k] = v.clone();
    }
    BridgeSpec {
        id: "bay".into(),
        protocol: "iec61850".into(),
        addr,
        options: Some(options),
        ..Default::default()
    }
}

/// The names said at `_files`, in order.
fn said(seen: &Seen) -> Vec<String> {
    seen.history
        .get(FILES)
        .map(|events| {
            events
                .iter()
                .filter_map(|e| match e {
                    Value::Map(m) => match m.get("name") {
                        Some(Value::String(n)) => Some(n.clone()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn field(seen: &Seen, name: &str, key: &str) -> Option<Value> {
    seen.history.get(FILES)?.iter().rev().find_map(|e| match e {
        Value::Map(m) if m.get("name") == Some(&Value::String(name.into())) => m.get(key).cloned(),
        _ => None,
    })
}

#[tokio::test]
async fn new_records_are_said_and_saved() {
    let root = dir("ied");
    let saved = dir("saved");
    let records = root.join("COMTRADE");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(records.join("OLD_0001.cfg"), "old record").unwrap();
    let addr = ied(&root);
    let mut bridge = clasp_industrial::create_bridge(spec(
        addr.clone(),
        json!({"files": "COMTRADE", "files_to": saved.display().to_string()}),
    ))
    .unwrap();
    let mut seen = Seen::new(bridge.start().await.unwrap());
    // Up: the directory has been listed once.
    assert!(
        seen.until(
            |s| s.state().as_deref() == Some("up") && s.status("files") == Some(Value::Int(0))
        )
        .await
    );

    // A trip writes its record: both files come, and are saved whole.
    let cfg = "BAY1,TRIP,1999\n2,1A,1D\n".repeat(400);
    let dat = vec![7u8; 70_000];
    std::fs::write(records.join("TRIP_0002.cfg"), &cfg).unwrap();
    std::fs::write(records.join("TRIP_0002.dat"), &dat).unwrap();
    assert!(
        seen.until(|s| said(s).len() >= 2).await,
        "{:?}",
        seen.history.get(FILES)
    );
    let mut names = said(&seen);
    names.sort();
    assert_eq!(names, ["COMTRADE/TRIP_0002.cfg", "COMTRADE/TRIP_0002.dat"]);
    assert_eq!(
        std::fs::read_to_string(saved.join("TRIP_0002.cfg")).unwrap(),
        cfg
    );
    assert_eq!(std::fs::read(saved.join("TRIP_0002.dat")).unwrap(), dat);
    assert_eq!(
        field(&seen, "COMTRADE/TRIP_0002.dat", "size"),
        Some(Value::Int(70_000))
    );
    let where_ = saved.join("TRIP_0002.dat").display().to_string();
    assert_eq!(
        field(&seen, "COMTRADE/TRIP_0002.dat", "saved"),
        Some(Value::String(where_))
    );
    assert!(!saved.join("OLD_0001.cfg").exists(), "what was there first");

    // Rewritten, it is new again.
    std::fs::write(records.join("TRIP_0002.cfg"), "rewritten").unwrap();
    assert!(seen.until(|s| said(s).len() >= 3).await);
    assert_eq!(said(&seen)[2], "COMTRADE/TRIP_0002.cfg");
    assert_eq!(
        std::fs::read_to_string(saved.join("TRIP_0002.cfg")).unwrap(),
        "rewritten"
    );
    assert!(
        seen.until(|s| s.status("files") == Some(Value::Int(3)))
            .await
    );
    bridge.stop().await.unwrap();

    // From the oldest, and only said: everything there.
    let mut bridge =
        clasp_industrial::create_bridge(spec(addr, json!({"files": "/", "files_from": "oldest"})))
            .unwrap();
    let mut seen = Seen::new(bridge.start().await.unwrap());
    assert!(seen.until(|s| said(s).len() >= 3).await);
    let mut names = said(&seen);
    names.sort();
    assert_eq!(
        names,
        [
            "COMTRADE/OLD_0001.cfg",
            "COMTRADE/TRIP_0002.cfg",
            "COMTRADE/TRIP_0002.dat"
        ]
    );
    assert_eq!(field(&seen, "COMTRADE/OLD_0001.cfg", "saved"), None);
    bridge.stop().await.unwrap();
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&saved);
}
