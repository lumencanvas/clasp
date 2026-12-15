//! Rules run for the SETs and PUBLISHes inside a BUNDLE as they do for a
//! SET or PUBLISH on its own.
#![cfg(feature = "rules")]

use std::time::Duration;

use clasp_client::Clasp;
use clasp_core::{Message, PublishMessage, SetMessage, SignalType, Value};
use clasp_router::{Router, RouterConfig};
use clasp_rules::{Rule, RuleAction, RulesEngine, Trigger};
use clasp_test_utils::{TestRouter, ValueCollector};

fn rule(id: &str, trigger: Trigger, out: &str) -> Rule {
    Rule {
        id: id.to_string(),
        name: id.to_string(),
        enabled: true,
        trigger,
        conditions: vec![],
        actions: vec![RuleAction::Set {
            address: out.to_string(),
            value: Value::Int(7),
        }],
        cooldown: None,
    }
}

#[tokio::test]
async fn rules_fire_for_a_bundle() {
    let mut engine = RulesEngine::new();
    let on_change = Trigger::OnChange {
        pattern: "/in/param".to_string(),
    };
    let on_event = Trigger::OnEvent {
        pattern: "/in/event".to_string(),
    };
    engine
        .add_rule(rule("param", on_change, "/out/param"))
        .unwrap();
    engine
        .add_rule(rule("event", on_event, "/out/event"))
        .unwrap();
    let router =
        TestRouter::start_with_router(Router::new(RouterConfig::default()).with_rules(engine))
            .await;

    let client = Clasp::connect_to(&router.url()).await.unwrap();
    let collector = ValueCollector::new();
    client
        .subscribe("/out/*", collector.callback_ref())
        .await
        .unwrap();
    client
        .bundle(vec![
            Message::Set(SetMessage {
                address: "/in/param".to_string(),
                value: Value::Int(1),
                revision: None,
                lock: false,
                unlock: false,
                ttl: None,
            }),
            Message::Publish(PublishMessage {
                address: "/in/event".to_string(),
                signal: Some(SignalType::Event),
                value: Some(Value::Int(1)),
                payload: None,
                samples: None,
                rate: None,
                id: None,
                phase: None,
                timestamp: None,
                timeline: None,
            }),
        ])
        .await
        .unwrap();

    assert!(
        collector.wait_for_count(2, Duration::from_secs(3)).await,
        "got {:?}",
        collector.values()
    );
    let mut got: Vec<String> = collector.values().into_iter().map(|(a, _)| a).collect();
    got.sort();
    assert_eq!(got, vec!["/out/event", "/out/param"]);
}
