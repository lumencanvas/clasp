use super::*;
use serde_json::json;

fn ns(value: serde_json::Value) -> Result<String> {
    let options = json!({ "namespace": value });
    namespace(Options(Some(&options)), "/default")
}

fn universes(options: serde_json::Value) -> Result<Vec<u16>> {
    artnet_universes(Options(Some(&options)))
}

#[test]
fn the_namespace_is_the_option_or_the_default() {
    assert_eq!(namespace(Options(None), "/artnet").unwrap(), "/artnet");
    assert_eq!(ns(json!("")).unwrap(), "/default");
    assert_eq!(ns(json!("lights")).unwrap(), "/lights");
    assert_eq!(ns(json!("/stage/left/")).unwrap(), "/stage/left");
    assert_eq!(ns(json!(" /lights ")).unwrap(), "/lights");
}

#[test]
fn a_namespace_must_be_plain_segments() {
    for bad in ["/", "//", "/a//b", "/a/*", "/a/**", "/a/#", "/a/b?"] {
        assert!(ns(json!(bad)).is_err(), "{bad}");
    }
}

#[test]
fn a_universe_alone_is_the_whole_port_address() {
    assert_eq!(universes(json!({})).unwrap(), Vec::<u16>::new());
    assert_eq!(universes(json!({"universe": 0})).unwrap(), vec![0]);
    assert_eq!(universes(json!({"universe": 300})).unwrap(), vec![300]);
}

#[test]
fn net_subnet_and_universe_make_the_port_address() {
    assert_eq!(
        universes(json!({"subnet": 0, "universe": 0})).unwrap(),
        vec![0]
    );
    assert_eq!(
        universes(json!({"subnet": 1, "universe": 2})).unwrap(),
        vec![0x12]
    );
    assert_eq!(
        universes(json!({"subnet": "15", "universe": 15})).unwrap(),
        vec![0xFF]
    );
    assert_eq!(
        universes(json!({"net": 3, "subnet": 1, "universe": 2})).unwrap(),
        vec![0x312]
    );
    assert_eq!(universes(json!({"net": 1})).unwrap(), vec![0x100]);
    for bad in [
        json!({"subnet": 16}),
        json!({"subnet": 0, "universe": 16}),
        json!({"net": 128}),
    ] {
        assert!(universes(bad.clone()).is_err(), "{bad}");
    }
}

#[cfg(feature = "artnet")]
#[test]
fn the_factory_uses_the_namespace() {
    use super::super::{create_bridge, BridgeSpec};
    let spec = |options: serde_json::Value| BridgeSpec {
        id: "a".into(),
        protocol: "artnet".into(),
        addr: "127.0.0.1:0".into(),
        options: Some(options),
        ..Default::default()
    };
    let bridge = create_bridge(spec(json!({"namespace": "lights"}))).unwrap();
    assert_eq!(bridge.namespace(), "/lights");
    let bridge = create_bridge(spec(json!({}))).unwrap();
    assert_eq!(bridge.namespace(), "/artnet");
    assert!(create_bridge(spec(json!({"namespace": "/a/*"}))).is_err());
    assert!(create_bridge(spec(json!({"subnet": 16}))).is_err());
}
