//! OPC UA PubSub: the data sets publishers send over UDP multicast or an
//! MQTT broker, taken without a session.

use super::{broker_options, info, opt, OptionInfo, ProtocolInfo};

/// The PubSub gateway, described.
pub(super) fn info_pubsub() -> ProtocolInfo {
    info(
        "opcua-pubsub",
        "OPC UA PubSub",
        "url",
        false,
        "/pubsub",
        options(),
    )
}

fn options() -> Vec<OptionInfo> {
    broker_options(vec![
        opt(
            "interface",
            "text",
            "For a multicast group: the address of the interface to join it on (every one)",
        ),
        opt(
            "topics",
            "text",
            "For a broker: the topic filters to take, comma separated (opcua/#)",
        ),
        opt(
            "publishers",
            "json",
            "The publishers taken, by id, such as [2234, \"urn:press\"] (all)",
        ),
        opt(
            "datasets",
            "json",
            "Metadata for publishers that send none: [{\"publisher\": 2234, \"writer\": 1, \"name\": \"Boiler\", \"fields\": [\"Counter\", {\"name\": \"Temp\", \"type\": \"Double\", \"unit\": \"°C\"}]}]; RawData needs each field's type",
        ),
        opt(
            "discovery",
            "flag",
            "Over UDP, ask a publisher for the metadata of a data set it has not sent (on)",
        ),
        opt(
            "stale_ms",
            "number",
            "How long a data set may be silent before its fields are uncertain, in ms; 0 never (three times how often it comes, at least 1000)",
        ),
        opt(
            "browse_ms",
            "number",
            "How long Browse listens, in ms (5000)",
        ),
    ])
}
