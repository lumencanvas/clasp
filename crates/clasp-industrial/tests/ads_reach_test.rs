//! Reaching a TwinCAT PLC: a route it needs and says so, a runtime that is
//! not on the AMS port given, a port that is not ADS at all, gateways that
//! share the one connection the PLC takes from a computer, and browsing
//! its symbols.

#![cfg(feature = "ads")]

mod ads_support;

use ads_support::device::Plc;
use ads_support::{spec, Seen};
use clasp_core::Value;
use clasp_industrial::Found;
use serde_json::json;
use tokio::io::AsyncWriteExt;

const PLC: [u8; 6] = [5, 80, 201, 7, 1, 1];
const ROUTED: [u8; 6] = [10, 0, 0, 9, 1, 1];

async fn first_error(addr: &str, options: serde_json::Value) -> String {
    let mut bridge = clasp_industrial::create_bridge(spec("reach", addr, options)).unwrap();
    let mut seen = Seen::start(&mut bridge, "/ads").await;
    assert!(
        seen.until(|s| !s.error().is_empty()).await,
        "{:?}",
        seen.values
    );
    bridge.stop().await.unwrap();
    seen.error()
}

#[tokio::test]
async fn a_route_and_the_runtime_port_are_said_when_wrong() {
    let plc = Plc::start("127.0.0.1:0", PLC, Some(vec![ROUTED])).await;
    let addr = plc.addr.to_string();
    let points = json!([{"name": "temp", "source": "MAIN.fTemp"}]);

    let why = first_error(
        &addr,
        json!({"ams_net_id": "10.0.0.7.1.1", "target_net_id": "5.80.201.7.1.1",
               "points": points}),
    )
    .await;
    assert!(
        why.contains("no route") && why.contains("10.0.0.7.1.1"),
        "{why}"
    );

    let why = first_error(
        &addr,
        json!({"ams_net_id": "10.0.0.9", "target_net_id": "5.80.201.8.1.1",
               "points": points}),
    )
    .await;
    assert!(
        why.contains("does not know 5.80.201.8.1.1") && why.contains("target_net_id"),
        "{why}"
    );

    let why = first_error(
        &addr,
        json!({"ams_net_id": "10.0.0.9", "target_net_id": "5.80.201.7.1.1",
               "ams_port": 852, "points": points}),
    )
    .await;
    assert!(why.contains("no runtime on AMS port 852"), "{why}");

    // With the route the PLC has, it is read.
    let mut bridge = clasp_industrial::create_bridge(spec(
        "routed",
        &addr,
        json!({"namespace": "/routed", "ams_net_id": "10.0.0.9.1.1",
               "target_net_id": "5.80.201.7.1.1", "points": points}),
    ))
    .unwrap();
    let mut seen = Seen::start(&mut bridge, "/routed").await;
    assert!(
        seen.until(|s| s.at("temp") == Some(&Value::Float(21.5)))
            .await,
        "{:?}",
        seen.values
    );
    bridge.stop().await.unwrap();
}

#[tokio::test]
async fn a_port_that_is_not_ads_is_said() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                // What a web server says to bytes it cannot read.
                let _ = socket
                    .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                    .await;
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            });
        }
    });
    let points = json!([{"name": "temp", "source": "MAIN.fTemp"}]);
    for options in [
        json!({"ams_net_id": "10.0.0.9", "target_net_id": "5.80.201.7.1.1", "points": points}),
        // A router on this computer is asked for a port first.
        json!({"points": points}),
    ] {
        let why = first_error(&addr, options).await;
        assert!(why.contains("does not speak ADS"), "{why}");
    }
    server.abort();
}

#[tokio::test]
async fn gateways_to_one_plc_share_its_connection() {
    let plc = Plc::start("127.0.0.1:0", PLC, Some(vec![ROUTED])).await;
    let addr = plc.addr.to_string();
    let options = |namespace: &str, source: &str| {
        json!({"namespace": namespace, "ams_net_id": source,
               "target_net_id": "5.80.201.7.1.1", "interval_ms": 20,
               "points": [{"name": "count", "source": "MAIN.nCount"}]})
    };
    let mut first =
        clasp_industrial::create_bridge(spec("a", &addr, options("/a", "10.0.0.9"))).unwrap();
    let mut second =
        clasp_industrial::create_bridge(spec("b", &addr, options("/b", "10.0.0.9.1.1"))).unwrap();
    let mut a = Seen::start(&mut first, "/a").await;
    let mut b = Seen::start(&mut second, "/b").await;
    assert!(a.until(|s| s.at("count").is_some()).await);
    assert!(b.until(|s| s.at("count").is_some()).await);
    // Both keep reading, and neither takes the PLC from the other.
    plc.set("MAIN.nCount", &12i32.to_le_bytes());
    assert!(a.until(|s| s.at("count") == Some(&Value::Int(12))).await);
    assert!(b.until(|s| s.at("count") == Some(&Value::Int(12))).await);
    assert_eq!(plc.kicked(), 0);

    // Another NetId for the same PLC would take its connection: refused.
    let mut third =
        clasp_industrial::create_bridge(spec("c", &addr, options("/c", "10.0.0.8"))).unwrap();
    let mut c = Seen::start(&mut third, "/c").await;
    assert!(c.until(|s| !s.error().is_empty()).await);
    assert!(c.error().contains("same ams_net_id"), "{}", c.error());
    third.stop().await.unwrap();
    assert_eq!(plc.kicked(), 0);

    // When both let go, the connection closes; a new NetId may then come.
    first.stop().await.unwrap();
    second.stop().await.unwrap();
    drop((first, second));
    let mut fourth =
        clasp_industrial::create_bridge(spec("d", &addr, options("/d", "10.0.0.9.1.1"))).unwrap();
    let mut d = Seen::start(&mut fourth, "/d").await;
    assert!(d.until(|s| s.at("count").is_some()).await, "{}", d.error());
    fourth.stop().await.unwrap();
}

fn find(found: &[Found], source: &str) -> Found {
    found
        .iter()
        .find(|f| f.source == source)
        .cloned()
        .unwrap_or_else(|| panic!("no {source} in {found:?}"))
}

#[tokio::test]
async fn a_plc_is_looked_through_for_points() {
    let plc = Plc::start("127.0.0.1:0", PLC, None).await;
    let spec = spec("look", &plc.addr.to_string(), json!({}));
    assert!(clasp_industrial::browses("ads"));

    let top = clasp_industrial::browse(&spec, None).await.unwrap();
    let main = find(&top.found, "MAIN");
    assert_eq!((main.class, main.opens), ("folder", true));
    assert!(top.found.iter().any(|f| f.source == "GVL"));
    assert_eq!(top.found.len(), 2, "{:?}", top.found);

    let main = clasp_industrial::browse(&spec, Some("MAIN")).await.unwrap();
    let temp = find(&main.found, "MAIN.fTemp");
    assert_eq!(
        (temp.class, temp.data_type.as_deref(), temp.opens),
        ("variable", Some("REAL"), false)
    );
    assert_eq!(temp.value, Some(Value::Float(21.5)));
    assert!(temp.readable && temp.writable);
    let name = find(&main.found, "MAIN.sName");
    assert_eq!(name.value, Some(Value::String("Line 1".into())));
    let motor = find(&main.found, "MAIN.stMotor");
    assert_eq!((motor.class, motor.opens), ("object", true));
    assert_eq!(motor.value, None);
    let speeds = find(&main.found, "MAIN.aSpeeds");
    assert!(speeds.opens);

    let members = clasp_industrial::browse(&spec, Some("MAIN.stMotor"))
        .await
        .unwrap();
    let amps = find(&members.found, "MAIN.stMotor.fAmps");
    assert_eq!(amps.value, Some(Value::Float(3.25)));
    assert_eq!(amps.name, "fAmps");
    let on = find(&members.found, "MAIN.stMotor.bOn");
    assert_eq!(on.value, Some(Value::Bool(true)));

    let elements = clasp_industrial::browse(&spec, Some("MAIN.aSpeeds"))
        .await
        .unwrap();
    let sources: Vec<&str> = elements.found.iter().map(|f| f.source.as_str()).collect();
    assert_eq!(
        sources,
        [
            "MAIN.aSpeeds[0]",
            "MAIN.aSpeeds[1]",
            "MAIN.aSpeeds[2]",
            "MAIN.aSpeeds[3]"
        ]
    );
    assert_eq!(elements.found[2].value, Some(Value::Int(3)));
    assert_eq!(elements.found[2].data_type.as_deref(), Some("INT"));

    let gvl = clasp_industrial::browse(&spec, Some("gvl")).await.unwrap();
    let label = find(&gvl.found, "GVL.wsLabel");
    assert_eq!(label.value, Some(Value::String("Ventil".into())));

    let missing = clasp_industrial::browse(&spec, Some("MAIN.nothing")).await;
    assert!(
        missing.as_ref().is_err_and(|e| e.contains("no symbol")),
        "{missing:?}"
    );
}
