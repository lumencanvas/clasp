# mtconnect

MTConnect in Rust: an async client for an agent's probe, current and sample documents, the device model and observations they hold, and a small agent in memory to test against.

MTConnect is the open, read-only standard machine tools use to say what they are doing. An agent (the machine builder's, or the reference agent in front of an adapter) serves each machine's device model and its latest values as XML over HTTP. This crate reads:

- `/probe`: devices, their components, and each data item's id, name, category (sample, event, condition), type, sub type, units and representation
- `/current`: the latest observation of every data item
- `/sample?from=&count=`: every observation since a sequence number, to follow changes without missing any
- `/sample` streamed, with `interval` and `heartbeat`: the agent keeps the request open and sends what changed as it changes, as the parts of a multipart response (`multipart/x-mixed-replace` as the standard says, or `multipart/mixed` as the reference agent sends), and an empty document as a heartbeat when nothing does
- error documents, as `Error::Agent` (`OUT_OF_RANGE` when a sample asks for what the agent no longer holds)

Values come as numbers, several numbers (a 3D position, a time series), text, a data set's or table's entries, a condition (normal, warning or fault with the controller's code and text), or `Unavailable`. Elements are matched by local name, so documents of every MTConnect version read the same; it has been read against a 2.8 agent's documents.

```rust
use std::time::Duration;
use mtconnect::{Client, Value};

let agent = Client::new("http://10.0.0.20:5000", Duration::from_secs(5))?;
let probe = agent.probe().await?;
for device in probe.devices.iter().filter(|d| !d.agent) {
    for item in &device.data_items {
        println!("{}/{} {:?} {}", device.name, item.label(), item.category, item.kind);
    }
}

// The latest of everything, then what changed since.
let now = agent.current().await?;
let mut next = now.header.next_sequence;
loop {
    let changed = agent.sample(next, 1000).await?;
    for o in &changed.observations {
        if let Value::Number(n) = o.value {
            println!("{} = {n}", o.data_item_id);
        }
    }
    next = changed.header.next_sequence;
    tokio::time::sleep(Duration::from_secs(1)).await;
}
```

When `instance_id` in a header changes, the agent restarted and its sequence numbers started over: read the probe and the current state again.

Streamed instead, on one request:

```rust
let mut stream = agent
    .stream(next, 1000, Duration::from_millis(100), Duration::from_secs(10))
    .await?;
while let Some(changed) = stream.next().await? {
    // Each document as the agent sends it; an empty one is a heartbeat.
    next = changed.header.next_sequence;
}
```

`Stream::next` gives up when the agent says nothing for the heartbeat and the client's timeout together. An agent that answers with one document gives `Error::NoStream`; ask with `sample` instead. An overrun of the agent's buffer ends the stream with `OUT_OF_RANGE`, as asking does.

## Testing

With the `server` feature, `mtconnect::server::Agent` is an agent in memory that serves probe, current and sample (streamed too) from a buffer:

```rust
use mtconnect::{server::Agent, Category, DataItem, Device};
let device = Device::new("vmc", "VMC", vec![
    DataItem::new("Xabs", Category::Sample, "POSITION").units("MILLIMETER").at(&["base", "X"]),
]);
let agent = Agent::bind("127.0.0.1:0", 1, vec![device]).await.unwrap();
agent.set("Xabs", "12.5");
```

`cargo run -p mtconnect --features server --example agent -- 127.0.0.1:5000` serves a milling machine whose axis moves, spindle starts and stops, part count goes up and spindle condition faults now and then.

## License

MIT OR Apache-2.0. Part of [CLASP](https://github.com/lumencanvas/clasp),
whose `clasp-industrial` crate uses it to bring MTConnect machines into a CLASP router.
