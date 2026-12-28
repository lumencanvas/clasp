# opcua-pubsub

OPC UA PubSub (Part 14) in Rust: the UADP and JSON network messages a publisher sends without a session, the data set messages inside them in every field encoding, DataSetMetaData and discovery. It does no I/O of its own: hand it what a UDP socket or an MQTT broker gave you.

PubSub is how OPC UA devices broadcast values: a PLC, a drive or a gateway sends its data sets to a multicast group (`opc.udp://239.0.0.1:4840`) or publishes them to a broker, and any number of subscribers read them without opening a session. This crate reads and writes:

- UADP network messages: the publisher id (of every type), the data set class, the writer group header, the payload header, timestamps and promoted fields
- data set messages: key frames, delta frames, events and keep alives, with their sequence numbers, status and configuration versions
- fields in each of the three encodings: Variant, DataValue (status and source time per field) and RawData (bare values, typed by the data set's metadata, with strings padded to their maximum length and arrays with their dimensions)
- every built-in type, arrays and matrices, nested Variants and DataValues, DiagnosticInfo
- chunks: a message too large for one datagram split into chunk messages (`NetworkMessage::split`) and put back together from them in any order (`Reassembler`), within limits on size, count, memory and time, since a chunk can come from anyone
- discovery: a request for a writer's metadata, and the publisher's DataSetMetaData announcement, with its fields, their types, units and the structure, enumeration and simple type descriptions
- JSON messages (feature `json`, on by default): fields by name as plain JSON, from any of the forms publishers send: the reversible Variants of version 1.04 (`{"Type":6,"Body":42}`) and 1.05 (`{"UaType":6,"Value":42}`), DataValues with `Status` or `StatusCode`, and plain values; `ua-metadata` messages with each field's unit

Status codes come with their names (`BadSensorFailure`, `UncertainLastUsableValue`), from the OPC Foundation's list.

```rust
use opcua_pubsub::{Body, DataSetMetaData, DiscoveryResponse, NetworkMessage};
use std::collections::HashMap;

let socket = std::net::UdpSocket::bind("0.0.0.0:4840")?;
socket.join_multicast_v4(&"239.0.0.1".parse()?, &std::net::Ipv4Addr::UNSPECIFIED)?;
let mut metadata: HashMap<u16, DataSetMetaData> = HashMap::new();
let mut buf = [0u8; 65536];
loop {
    let n = socket.recv(&mut buf)?;
    let Ok(message) = NetworkMessage::decode(&buf[..n]) else { continue };
    match message.body {
        Body::DataSets(sets) => {
            for set in sets {
                let id = set.writer_id.unwrap_or(0);
                let meta = metadata.get(&id).cloned().unwrap_or_default();
                // Variant and DataValue fields read alone; RawData needs the metadata.
                let Ok(values) = set.values(&meta) else { continue };
                for (i, value) in values.iter().enumerate() {
                    let name = meta.fields.get(i).map_or("?", |f| f.name.as_str());
                    println!("{id} {name} = {:?} {}", value.value, value.status());
                }
            }
        }
        Body::DiscoveryResponse(DiscoveryResponse::MetaData { writer_id, metadata: m, .. }) => {
            metadata.insert(writer_id, *m);
        }
        _ => {}
    }
}
```

A publisher sends its metadata when it starts and when the data set changes; to have it sooner, send `DiscoveryRequest::metadata(vec![writer_id]).into_message().encode()?` to the group.

JSON from a broker:

```rust
use opcua_pubsub::json::{decode, JsonMessage};

for message in decode(payload)? {
    if let JsonMessage::Data(data) = message {
        for set in data.messages {
            for field in set.fields {
                println!("{} = {} {:?}", field.name, field.value, field.status);
            }
        }
    }
}
```

## What it does not do

Signed and encrypted messages need keys from a security key service: they read as far as their header, as `Body::Secured`, with the security header's token id and nonce. A secured chunk is a secured message here. RawData fields of a structure type are refused, since reading them needs the structure's layout.

Every length a message gives is checked against what is left of it before anything is kept, and nesting is limited, so a stranger's datagram cannot make a reader recurse without end, or allocate more than the values it actually holds (a few dozen bytes for each, however small it was on the wire).

## Tested against

- open62541's publisher: a message from its test suite reads and writes back byte for byte
- the OPC Foundation's .NET stack: its fuzzing corpus messages in each field encoding, byte for byte
- zerodds-opcua-pubsub: 61 messages covering every header option and built-in type round trip through it byte for byte, and in 200,000 mutated messages the two agree on every one both accept, apart from what Part 14 says to ignore (a data set message whose valid bit is off)
- the JSON samples of open62541's test suite, in both versions' forms
- chunks: a chunk laid out by hand from Part 14's tables 154, 158 and 159 reads and writes back byte for byte; the layout is the one the .NET stack's chunker writes (read from its source, not run against it)

## Examples

`cargo run -p opcua-pubsub --example publish -- 127.0.0.1:4840 [--raw]` publishes a small data set (a counter, a temperature, a run flag and a name) and its metadata; `cargo run -p opcua-pubsub --example listen -- 127.0.0.1:4840` prints what comes, naming the fields once their metadata has arrived. Both take a multicast group too.

## License

MIT OR Apache-2.0. Part of [CLASP](https://github.com/lumencanvas/clasp), whose `clasp-industrial` crate uses it to bring OPC UA PubSub publishers into a CLASP router. The status code names come from the OPC Foundation's UA-Nodeset (MIT); its notice is in `src/status_names.rs`.
