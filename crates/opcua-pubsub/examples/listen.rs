//! Print the UADP messages that come to an address.
//!
//! ```text
//! cargo run -p opcua-pubsub --example listen -- 239.0.0.1:4840
//! ```
//!
//! A multicast group is joined on every interface; any other address is
//! bound as it is. Metadata announcements name the fields of what follows,
//! and RawData from a writer whose metadata has not come is met with a
//! discovery request for it.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

use opcua_pubsub::{
    Body, DataSetMetaData, DiscoveryRequest, DiscoveryResponse, Fields, NetworkMessage,
};

fn main() -> std::io::Result<()> {
    let at: SocketAddr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:4840".into())
        .parse()
        .expect("an address such as 239.0.0.1:4840");
    let socket = match at {
        SocketAddr::V4(v4) if v4.ip().is_multicast() => {
            let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, v4.port()))?;
            socket.join_multicast_v4(v4.ip(), &Ipv4Addr::UNSPECIFIED)?;
            socket
        }
        other => UdpSocket::bind(other)?,
    };
    println!("listening on {at}");
    let mut known: HashMap<u16, DataSetMetaData> = HashMap::new();
    let mut buf = vec![0u8; 65536];
    loop {
        let (n, from) = socket.recv_from(&mut buf)?;
        let message = match NetworkMessage::decode(&buf[..n]) {
            Ok(m) => m,
            Err(e) => {
                println!("{from}: {e}");
                continue;
            }
        };
        let publisher = message
            .publisher_id
            .as_ref()
            .map_or("?".to_string(), |p| p.to_string());
        match &message.body {
            Body::DataSets(sets) => {
                for set in sets {
                    let writer = set.writer_id.unwrap_or(0);
                    let meta = known.get(&writer).cloned().unwrap_or_default();
                    if matches!(set.fields, Fields::Raw(_)) && meta.fields.is_empty() {
                        // Ask for the metadata that says what the bytes are.
                        let ask = DiscoveryRequest::metadata(vec![writer]).into_message();
                        socket.send_to(&ask.encode().expect("encodes"), at)?;
                        println!("{publisher}/{writer}: RawData; asked for its metadata");
                        continue;
                    }
                    let values = match set.values(&meta) {
                        Ok(v) => v,
                        Err(e) => {
                            println!("{publisher}/{writer}: {e}");
                            continue;
                        }
                    };
                    let mut line = format!("{publisher}/{writer} {:?}", set.kind);
                    for (i, v) in values.iter().enumerate() {
                        let name = meta
                            .fields
                            .get(i)
                            .map_or(format!("field{i}"), |f| f.name.clone());
                        line.push_str(&format!(" {name}={:?}", v.value));
                    }
                    if let Fields::Changes(changes) = &set.fields {
                        for (i, v) in changes {
                            line.push_str(&format!(" [{i}]={:?}", v.value));
                        }
                    }
                    println!("{line}");
                }
            }
            Body::DiscoveryResponse(DiscoveryResponse::MetaData {
                writer_id,
                metadata,
                ..
            }) => {
                println!(
                    "{publisher}/{writer_id} metadata {:?}: {} fields",
                    metadata.name,
                    metadata.fields.len()
                );
                known.insert(*writer_id, (**metadata).clone());
            }
            other => println!("{publisher}: {other:?}"),
        }
    }
}
