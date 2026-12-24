//! `clasp bridge`: run a protocol bridge against a CLASP router.
//!
//! The bridge is built by `clasp_bridge::create_bridge`, the same factory the
//! Bridge app's service uses, so a protocol takes the same options in both.
//! What the bridge receives from its protocol goes to the router; SETs and
//! events the router delivers under the bridge's namespace go to the bridge.

use anyhow::{bail, Context, Result};
use clasp_bridge::{Bridge, BridgeEvent, BridgeSpec};
use clasp_client::Clasp;
use clasp_core::{Message, SetMessage, SignalType, Value};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

/// Parse `key=value` options into a JSON object. A value that is a JSON
/// array, object, `true`, `false` or `null` is taken as JSON, and so is a
/// number written the way JSON writes it back (`7`, `0.5`, `-3`), and a JSON
/// string in double quotes is taken without its quotes. Anything else is the
/// text as given, so `password=007` or `password=1e3` stays a string.
pub fn parse_options(opts: &[String]) -> Result<serde_json::Value> {
    let mut map = serde_json::Map::new();
    for opt in opts {
        let Some((key, value)) = opt.split_once('=') else {
            bail!("option '{}' is not key=value", opt);
        };
        let key = key.trim();
        if key.is_empty() {
            bail!("option '{}' has no key", opt);
        }
        map.insert(key.to_string(), option_value(value));
    }
    Ok(serde_json::Value::Object(map))
}

fn option_value(text: &str) -> serde_json::Value {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Number(n)) if n.to_string() == text => serde_json::Value::Number(n),
        Ok(serde_json::Value::Number(_)) | Err(_) => serde_json::Value::String(text.to_string()),
        Ok(other) => other,
    }
}

/// The protocol address used when `--addr` is not given, or None when the
/// protocol has no sensible default.
pub fn default_addr(protocol: &str) -> Option<&'static str> {
    Some(match protocol {
        "osc" => "0.0.0.0:9000",
        "midi" => "default",
        "artnet" => "0.0.0.0:6454",
        "sacn" => "",
        "mqtt" => "localhost:1883",
        // Clients of these two can write to the router with the bridge's
        // token, so they listen on this machine only unless told otherwise.
        "websocket" => "127.0.0.1:8080",
        "http" => "127.0.0.1:3000",
        _ => return None,
    })
}

/// Build the spec for `clasp bridge`. `options_json` is a JSON object of
/// options (from `CLASP_BRIDGE_OPTIONS`); `opts` override its keys.
pub fn spec(
    protocol: &str,
    addr: Option<String>,
    output: Option<String>,
    options_json: Option<&str>,
    opts: &[String],
) -> Result<BridgeSpec> {
    let mut options = match options_json.map(str::trim).filter(|s| !s.is_empty()) {
        Some(json) => match serde_json::from_str(json) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => bail!("CLASP_BRIDGE_OPTIONS must be a JSON object"),
        },
        None => serde_json::Map::new(),
    };
    if let serde_json::Value::Object(given) = parse_options(opts)? {
        options.extend(given);
    }
    let addr = match addr {
        Some(a) => a,
        None => match default_addr(protocol) {
            Some(a) => a.to_string(),
            None => bail!("the {} bridge needs --addr", protocol),
        },
    };
    let (target, target_addr) = match output {
        // OSC, MIDI and Art-Net send to an output of their own protocol.
        Some(out) => (protocol.to_string(), out),
        None => ("clasp".to_string(), "router".to_string()),
    };
    Ok(BridgeSpec {
        id: format!("cli-{}", std::process::id()),
        protocol: protocol.to_string(),
        addr,
        target,
        target_addr,
        options: Some(serde_json::Value::Object(options)),
    })
}

/// Values the bridge SET on the router and has not seen come back yet, per
/// address. The router delivers a SET to every subscriber, the writer
/// included (a PUBLISH skips its sender); each delivery that matches one of
/// these is the bridge's own input and is dropped once, so it is not sent
/// back out through the protocol. A later write of the same value by someone
/// else still goes out.
///
/// The router does not echo every SET: it refuses some (a lock, a scope, a
/// rule) and may coalesce Params under backpressure. So an entry only lasts
/// [`ECHO_WINDOW`]; one that never came back cannot hide a real value later.
#[derive(Default)]
struct Echoes(Mutex<HashMap<String, VecDeque<(Value, Instant)>>>);

/// At most this many unanswered values are kept per address.
const MAX_PENDING_ECHOES: usize = 64;

/// How long the bridge waits for the router to echo a SET.
const ECHO_WINDOW: Duration = Duration::from_secs(3);

impl Echoes {
    fn sent(&self, address: &str, value: &Value) {
        self.sent_at(address, value, Instant::now());
    }

    fn sent_at(&self, address: &str, value: &Value, now: Instant) {
        let mut map = self.0.lock().unwrap();
        if map.len() > 1024 {
            map.retain(|_, pending| {
                pending.retain(|(_, at)| now.duration_since(*at) < ECHO_WINDOW);
                !pending.is_empty()
            });
        }
        let pending = map.entry(address.to_string()).or_default();
        if pending.len() == MAX_PENDING_ECHOES {
            pending.pop_front();
        }
        pending.push_back((value.clone(), now));
    }

    /// True when `value` at `address` is the echo of a value the bridge sent.
    fn is_echo(&self, address: &str, value: &Value) -> bool {
        self.is_echo_at(address, value, Instant::now())
    }

    fn is_echo_at(&self, address: &str, value: &Value, now: Instant) -> bool {
        let mut map = self.0.lock().unwrap();
        let Some(pending) = map.get_mut(address) else {
            return false;
        };
        pending.retain(|(_, at)| now.duration_since(*at) < ECHO_WINDOW);
        let found = pending.iter().position(|(v, _)| v == value);
        if let Some(i) = found {
            pending.remove(i);
        }
        if pending.is_empty() {
            map.remove(address);
        }
        found.is_some()
    }
}

/// Run `bridge` against `client` until `shutdown` completes or the bridge
/// ends.
pub async fn forward(
    mut bridge: Box<dyn Bridge>,
    client: &Clasp,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    let mut events = bridge.start().await.context("starting the bridge")?;
    let namespace = bridge.namespace().trim_end_matches('/').to_string();
    let pattern = format!("{}/**", namespace);

    let echoes = Arc::new(Echoes::default());
    let (to_bridge, mut from_router) = mpsc::channel::<(String, Value)>(1024);
    let seen = echoes.clone();
    client
        .subscribe(&pattern, move |value, address| {
            if seen.is_echo(address, &value) {
                return;
            }
            if to_bridge.try_send((address.to_string(), value)).is_err() {
                warn!("bridge output queue full; dropped {}", address);
            }
        })
        .await
        .context("subscribing to the bridge's namespace")?;
    info!("Forwarding {} between the bridge and the router", pattern);

    // A bridge with no output (OSC or Art-Net without --output) fails every
    // send; say so once.
    let mut output_warned = false;
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(BridgeEvent::ToClasp(message)) => {
                    if let Err(e) = to_router(client, *message, &echoes).await {
                        warn!("router: {}", e);
                    }
                }
                Some(BridgeEvent::Connected) => info!("bridge connected"),
                Some(BridgeEvent::Disconnected { reason }) => {
                    warn!("bridge disconnected: {}", reason.unwrap_or_default())
                }
                Some(BridgeEvent::Error(e)) => warn!("bridge: {}", e),
                None => {
                    warn!("bridge stopped");
                    break;
                }
            },
            Some((address, value)) = from_router.recv() => {
                let set = Message::Set(SetMessage {
                    address,
                    value,
                    revision: None,
                    lock: false,
                    unlock: false,
                    ttl: None,
                });
                if let Err(e) = bridge.send(set).await {
                    if output_warned {
                        debug!("bridge output: {}", e);
                    } else {
                        warn!("bridge output: {} (further output errors are logged at debug)", e);
                        output_warned = true;
                    }
                }
            }
            _ = &mut shutdown => break,
        }
    }
    bridge.stop().await.context("stopping the bridge")?;
    Ok(())
}

/// Send what a bridge received to the router.
async fn to_router(client: &Clasp, message: Message, echoes: &Echoes) -> Result<()> {
    match message {
        Message::Set(set) => {
            echoes.sent(&set.address, &set.value);
            client.set(&set.address, set.value).await?;
        }
        Message::Publish(publish) => {
            let value = publish.value.or(publish.payload).unwrap_or(Value::Null);
            // The router does not deliver a PUBLISH to its sender, so there
            // is no echo to expect.
            match publish.signal {
                Some(SignalType::Stream) => client.stream(&publish.address, value).await?,
                _ => client.emit(&publish.address, value).await?,
            }
        }
        // Sent whole, so it stays atomic and keeps its time (an OSC timetag).
        Message::Bundle(bundle) => {
            for message in &bundle.messages {
                if let Message::Set(set) = message {
                    echoes.sent(&set.address, &set.value);
                }
            }
            match bundle.timestamp {
                Some(time) => client.bundle_at(bundle.messages, time).await?,
                None => client.bundle(bundle.messages).await?,
            }
        }
        other => debug!("not forwarded: {:?}", other),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use clasp_bridge::BridgeConfig;
    use clasp_test_utils::{TestRouter, ValueCollector};
    use std::time::Duration;

    #[test]
    fn options_are_json_or_strings() {
        let opts: Vec<String> = [
            "universe=3",
            "universes=[1,2]",
            "multicast=false",
            "interface=enttec-pro",
            "url=ws://host:1/a=b",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let parsed = parse_options(&opts).unwrap();
        assert_eq!(parsed["universe"], 3);
        assert_eq!(parsed["universes"], serde_json::json!([1, 2]));
        assert_eq!(parsed["multicast"], false);
        assert_eq!(parsed["interface"], "enttec-pro");
        assert_eq!(parsed["url"], "ws://host:1/a=b");
        assert!(parse_options(&["novalue".into()]).is_err());
        assert!(parse_options(&["=1".into()]).is_err());
    }

    /// A number only stays a number if JSON writes it back the same way, so
    /// a password or an id keeps its exact text.
    #[test]
    fn number_like_text_keeps_its_text() {
        let opts: Vec<String> = [
            "password=007",
            "pin=1e3",
            "ratio=1.50",
            "count=12",
            "level=-0.5",
            "name=\"42\"",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let parsed = parse_options(&opts).unwrap();
        assert_eq!(parsed["password"], "007");
        assert_eq!(parsed["pin"], "1e3");
        assert_eq!(parsed["ratio"], "1.50");
        assert_eq!(parsed["count"], 12);
        assert_eq!(parsed["level"], -0.5);
        assert_eq!(parsed["name"], "42");
    }

    /// An echo that never comes back (a refused or coalesced SET) expires,
    /// so it cannot swallow the same value written later by someone else.
    #[test]
    fn an_unanswered_echo_expires() {
        let echoes = Echoes::default();
        let t0 = Instant::now();
        echoes.sent_at("/fake/x", &Value::Int(5), t0);
        assert!(
            !echoes.is_echo_at("/fake/x", &Value::Int(5), t0 + ECHO_WINDOW),
            "an expired entry must not drop a real value"
        );
        echoes.sent_at("/fake/x", &Value::Int(5), t0);
        assert!(echoes.is_echo_at("/fake/x", &Value::Int(5), t0 + Duration::from_millis(5)));
        assert!(!echoes.is_echo_at("/fake/x", &Value::Int(5), t0 + Duration::from_millis(6)));
    }

    #[test]
    fn a_spec_uses_the_protocol_default_address_or_asks_for_one() {
        let s = spec("osc", None, None, None, &[]).unwrap();
        assert_eq!(s.addr, "0.0.0.0:9000");
        assert_eq!(s.target, "clasp");
        let s = spec("osc", None, Some("10.0.0.2:8000".into()), None, &[]).unwrap();
        assert_eq!(
            (s.target.as_str(), s.target_addr.as_str()),
            ("osc", "10.0.0.2:8000")
        );
        assert!(spec("dmx", None, None, None, &[]).is_err());
        let s = spec(
            "dmx",
            Some("/dev/ttyUSB0".into()),
            None,
            None,
            &["universe=1".into()],
        )
        .unwrap();
        assert_eq!(s.options.unwrap()["universe"], 1);
    }

    #[test]
    fn options_json_is_overridden_by_dash_o() {
        let json = r#"{"universe": 2, "interface": "open-dmx"}"#;
        let s = spec(
            "dmx",
            Some("p".into()),
            None,
            Some(json),
            &["universe=5".into()],
        )
        .unwrap();
        let options = s.options.unwrap();
        assert_eq!(options["universe"], 5);
        assert_eq!(options["interface"], "open-dmx");
        assert!(spec("dmx", Some("p".into()), None, Some("[1]"), &[]).is_err());
        assert!(spec("osc", None, None, Some("  "), &[]).is_ok());
    }

    /// A bridge driven by the test: `input` is what it "receives" from its
    /// protocol, `output` records what it is asked to send.
    struct FakeBridge {
        config: BridgeConfig,
        input: Option<mpsc::Receiver<BridgeEvent>>,
        output: Arc<Mutex<Vec<(String, Value)>>>,
    }

    #[async_trait]
    impl Bridge for FakeBridge {
        fn config(&self) -> &BridgeConfig {
            &self.config
        }
        async fn start(&mut self) -> clasp_bridge::Result<mpsc::Receiver<BridgeEvent>> {
            Ok(self.input.take().expect("started once"))
        }
        async fn stop(&mut self) -> clasp_bridge::Result<()> {
            Ok(())
        }
        async fn send(&self, message: Message) -> clasp_bridge::Result<()> {
            if let Message::Set(set) = message {
                self.output.lock().unwrap().push((set.address, set.value));
            }
            Ok(())
        }
        fn is_running(&self) -> bool {
            true
        }
        fn namespace(&self) -> &str {
            "/fake"
        }
    }

    fn set(address: &str, value: Value) -> BridgeEvent {
        BridgeEvent::ToClasp(Box::new(Message::Set(SetMessage {
            address: address.into(),
            value,
            revision: None,
            lock: false,
            unlock: false,
            ttl: None,
        })))
    }

    async fn until(check: impl Fn() -> bool) -> bool {
        for _ in 0..500 {
            if check() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    #[tokio::test]
    async fn signals_flow_both_ways_through_the_router() {
        let router = TestRouter::start().await;
        let bridge_client = router.connect_client().await.unwrap();
        let other = router.connect_client().await.unwrap();
        let seen = ValueCollector::new();
        other
            .subscribe("/fake/**", seen.callback_ref())
            .await
            .unwrap();

        let (input, input_rx) = mpsc::channel(16);
        let output: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let bridge = FakeBridge {
            config: BridgeConfig::default(),
            input: Some(input_rx),
            output: output.clone(),
        };
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let run = tokio::spawn(async move {
            forward(Box::new(bridge), &bridge_client, async {
                let _ = stopped.await;
            })
            .await
        });

        // Protocol input reaches other clients.
        input.send(set("/fake/in", Value::Int(1))).await.unwrap();
        assert!(seen.wait_for_count(1, Duration::from_secs(5)).await);
        assert_eq!(seen.values()[0], ("/fake/in".to_string(), Value::Int(1)));

        // Protocol events reach other clients too.
        input
            .send(BridgeEvent::ToClasp(Box::new(Message::Publish(
                clasp_core::PublishMessage {
                    address: "/fake/hit".into(),
                    signal: Some(SignalType::Event),
                    value: None,
                    payload: Some(Value::Int(7)),
                    samples: None,
                    rate: None,
                    id: None,
                    phase: None,
                    timestamp: None,
                    timeline: None,
                },
            ))))
            .await
            .unwrap();
        assert!(seen.wait_for_count(2, Duration::from_secs(5)).await);

        // A bundle (OSC sends these) arrives whole.
        let bundled = match set("/fake/b", Value::Int(4)) {
            BridgeEvent::ToClasp(m) => *m,
            _ => unreachable!(),
        };
        input
            .send(BridgeEvent::ToClasp(Box::new(Message::Bundle(
                clasp_core::BundleMessage {
                    timestamp: None,
                    messages: vec![bundled],
                },
            ))))
            .await
            .unwrap();
        assert!(seen.wait_for_count(3, Duration::from_secs(5)).await);
        assert!(seen
            .values()
            .contains(&("/fake/b".to_string(), Value::Int(4))));

        // Router writes under the namespace reach the protocol; others do not.
        other.set("/elsewhere", Value::Int(9)).await.unwrap();
        other.set("/fake/out", Value::Int(2)).await.unwrap();
        other.emit("/fake/hit", Value::Int(8)).await.unwrap();
        assert!(until(|| output.lock().unwrap().iter().any(|(a, _)| a == "/fake/hit")).await);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let out = output.lock().unwrap().clone();
        assert!(
            !out.contains(&("/fake/in".to_string(), Value::Int(1)))
                && !out.contains(&("/fake/hit".to_string(), Value::Int(7)))
                && !out.iter().any(|(a, _)| a == "/fake/b"),
            "the bridge's own input is not sent back to it: {out:?}"
        );
        assert!(out.iter().all(|(a, _)| a.starts_with("/fake/")), "{out:?}");
        assert!(out.contains(&("/fake/out".to_string(), Value::Int(2))));
        assert!(out.contains(&("/fake/hit".to_string(), Value::Int(8))));

        // Once its echo has passed, the same value from someone else goes out,
        // for SETs and for events.
        other.emit("/fake/hit", Value::Int(7)).await.unwrap();
        other.set("/fake/in", Value::Int(3)).await.unwrap();
        other.set("/fake/in", Value::Int(1)).await.unwrap();
        assert!(
            until(|| output
                .lock()
                .unwrap()
                .contains(&("/fake/in".to_string(), Value::Int(1))))
            .await,
            "{:?}",
            output.lock().unwrap()
        );
        assert!(output
            .lock()
            .unwrap()
            .contains(&("/fake/hit".to_string(), Value::Int(7))));

        stop.send(()).unwrap();
        run.await.unwrap().unwrap();
    }
}
