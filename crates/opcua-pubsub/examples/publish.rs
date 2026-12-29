//! Publish a small data set over UDP: a counter, a temperature, a run
//! flag and a name, from publisher 2234, writer group 100, writer 62541,
//! with its metadata announced every five seconds.
//!
//! ```text
//! cargo run -p opcua-pubsub --example publish -- 127.0.0.1:4840 [--raw]
//! ```
//!
//! `--raw` sends the fields as RawData, which needs the metadata to read.
//! A multicast group is sent to with a TTL of 0, so it stays on this
//! machine.

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use opcua_pubsub::{
    raw_fields, Body, BuiltinType, ConfigurationVersion, DataSetMessage, DataSetMetaData, DateTime,
    DiscoveryResponse, FieldEncoding, FieldMetaData, Fields, NetworkMessage, PublisherId,
    StatusCode, Variant,
};

const PUBLISHER: u16 = 2234;
const GROUP: u16 = 100;
const WRITER: u16 = 62541;

fn metadata() -> DataSetMetaData {
    DataSetMetaData {
        name: "Boiler".into(),
        fields: vec![
            FieldMetaData::scalar("Counter", BuiltinType::UInt32),
            FieldMetaData::scalar("Temperature", BuiltinType::Double),
            FieldMetaData::scalar("Running", BuiltinType::Boolean),
            FieldMetaData::scalar("Name", BuiltinType::String),
        ],
        version: ConfigurationVersion { major: 1, minor: 0 },
        ..DataSetMetaData::default()
    }
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let to: SocketAddr = args
        .next()
        .unwrap_or_else(|| "127.0.0.1:4840".into())
        .parse()
        .expect("an address such as 127.0.0.1:4840");
    let raw = args.any(|a| a == "--raw");
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_multicast_ttl_v4(0)?;
    let meta = metadata();
    let mut announced = Instant::now() - Duration::from_secs(10);
    let mut sequence: u16 = 0;
    println!("publishing to {to}{}", if raw { " as RawData" } else { "" });
    loop {
        if announced.elapsed() >= Duration::from_secs(5) {
            announced = Instant::now();
            let announce = NetworkMessage {
                body: Body::DiscoveryResponse(DiscoveryResponse::MetaData {
                    sequence,
                    writer_id: WRITER,
                    metadata: Box::new(meta.clone()),
                    status: StatusCode::GOOD,
                }),
                group: None,
                payload_header: false,
                ..NetworkMessage::data(PublisherId::UInt16(PUBLISHER), GROUP, Vec::new())
            };
            socket.send_to(&announce.encode().expect("encodes"), to)?;
        }
        let t = f64::from(sequence) / 10.0;
        let values = vec![
            Variant::UInt32(u32::from(sequence)),
            Variant::Double(60.0 + 5.0 * t.sin()),
            Variant::Boolean(sequence % 20 < 15),
            Variant::String("Plant room".into()),
        ];
        let mut set = DataSetMessage::key_frame(WRITER, values.clone());
        set.sequence = Some(sequence);
        set.timestamp = Some(DateTime::from_unix_micros(unix_micros()));
        set.major_version = Some(meta.version.major);
        if raw {
            set.encoding = FieldEncoding::RawData;
            set.fields = Fields::Raw(raw_fields(&values, &meta).expect("fits"));
        }
        let message = NetworkMessage::data(PublisherId::UInt16(PUBLISHER), GROUP, vec![set]);
        socket.send_to(&message.encode().expect("encodes"), to)?;
        sequence = sequence.wrapping_add(1);
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn unix_micros() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as i64)
}
