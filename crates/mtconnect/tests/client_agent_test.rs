//! The client against the agent in memory.

use std::time::Duration;

use mtconnect::server::Agent;
use mtconnect::{Category, Client, DataItem, Device, Error, Level, Value};

fn machine() -> Device {
    Device::new(
        "vmc",
        "VMC",
        vec![
            DataItem::new("avail", Category::Event, "AVAILABILITY"),
            DataItem::new("Xabs", Category::Sample, "POSITION")
                .named("Xact")
                .units("MILLIMETER")
                .at(&["base", "X"]),
            DataItem::new("Yabs", Category::Sample, "POSITION").at(&["base", "Y"]),
            DataItem::new("limits", Category::Event, "SPECIFICATION_LIMIT")
                .representation("DATA_SET"),
            DataItem::new("travel", Category::Condition, "POSITION").at(&["base", "X"]),
        ],
    )
}

fn client(agent: &Agent) -> Client {
    Client::new(&agent.url(), Duration::from_secs(2)).unwrap()
}

#[tokio::test]
async fn probe_gives_the_model_the_agent_serves() {
    let agent = Agent::bind("127.0.0.1:0", 7, vec![machine()])
        .await
        .unwrap();
    let probe = client(&agent).probe().await.unwrap();
    assert_eq!(probe.instance_id, 7);
    // Items come grouped by component, and the uuid defaults to the id.
    let mut served = probe.devices[0].clone();
    let mut given = machine();
    given.uuid = Some("vmc".into());
    served.data_items.sort_by(|a, b| a.id.cmp(&b.id));
    given.data_items.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(served, given);
}

#[tokio::test]
async fn current_then_sample_follow_every_change() {
    let agent = Agent::bind("127.0.0.1:0", 7, vec![machine()])
        .await
        .unwrap();
    let c = client(&agent);
    let now = c.current().await.unwrap();
    assert_eq!(now.observations.len(), 5);
    assert!(now
        .observations
        .iter()
        .filter(|o| o.category != Category::Condition)
        .all(|o| o.value == Value::Unavailable));
    agent.set("avail", "AVAILABLE");
    agent.set("Xabs", "12.5");
    agent.set("Xabs", "13");
    agent.set("limits", "upper=10 lower=-10");
    agent.set_condition("travel", Level::Fault, "Over travel");
    let changed = c.sample(now.header.next_sequence, 100).await.unwrap();
    let seen: Vec<(&str, &Value)> = changed
        .observations
        .iter()
        .map(|o| (o.data_item_id.as_str(), &o.value))
        .collect();
    assert_eq!(seen.len(), 5);
    assert_eq!(seen[0], ("avail", &Value::Text("AVAILABLE".into())));
    assert_eq!(seen[1], ("Xabs", &Value::Number(12.5)));
    assert_eq!(seen[2], ("Xabs", &Value::Number(13.0)));
    assert_eq!(
        seen[3].1,
        &Value::Entries(vec![
            ("upper".into(), "10".into()),
            ("lower".into(), "-10".into())
        ])
    );
    match seen[4].1 {
        Value::Condition(cond) => assert_eq!(
            (cond.level, cond.text.as_deref()),
            (Level::Fault, Some("Over travel"))
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(changed.header.next_sequence, agent.next_sequence());
    // Nothing new: an empty answer that says where to ask next.
    let none = c.sample(changed.header.next_sequence, 100).await.unwrap();
    assert!(none.observations.is_empty());
    // A count takes that many, and says where the rest start.
    let two = c.sample(now.header.next_sequence, 2).await.unwrap();
    assert_eq!(two.observations.len(), 2);
    assert_eq!(two.header.next_sequence, now.header.next_sequence + 2);
}

#[tokio::test]
async fn a_sample_the_agent_no_longer_holds_is_out_of_range() {
    let agent = Agent::bind("127.0.0.1:0", 7, vec![machine()])
        .await
        .unwrap();
    agent.set_capacity(4);
    for i in 0..10 {
        agent.set("Xabs", &i.to_string());
    }
    let e = client(&agent).sample(1, 10).await.unwrap_err();
    assert!(e.out_of_range(), "{e}");
}

#[tokio::test]
async fn an_agent_not_there_is_an_http_error() {
    let agent = Agent::bind("127.0.0.1:0", 7, vec![machine()])
        .await
        .unwrap();
    let url = agent.url();
    drop(agent);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let c = Client::new(&url, Duration::from_millis(500)).unwrap();
    assert!(matches!(c.probe().await, Err(Error::Http(_))));
    let bare = Client::new("10.0.0.20:5000/", Duration::from_secs(1)).unwrap();
    assert_eq!(bare.url(), "http://10.0.0.20:5000");
}
