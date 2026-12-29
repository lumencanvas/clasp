//! The MQTT profiles: devices that Zigbee2MQTT, Z-Wave JS UI, ChirpStack
//! and The Things Stack put on a broker.

use super::{broker_options, info, opt, secret, OptionInfo, ProtocolInfo};

/// Each profile, described.
pub(super) fn infos() -> Vec<ProtocolInfo> {
    vec![
        info(
            "zigbee2mqtt",
            "Zigbee2MQTT",
            "broker",
            false,
            "/zigbee",
            broker_options(vec![
                opt(
                    "base_topic",
                    "text",
                    "Zigbee2MQTT's base topic (zigbee2mqtt)",
                ),
                opt(
                    "writes",
                    "flag",
                    "Let writes reach the devices and groups (off until turned on)",
                ),
                opt(
                    "read_on_start",
                    "flag",
                    "Ask mains powered devices not heard from for their state (on)",
                ),
            ]),
        ),
        info(
            "zwave-js-ui",
            "Z-Wave JS UI",
            "broker",
            false,
            "/zwave",
            broker_options(vec![
                opt("prefix", "text", "Z-Wave JS UI's MQTT prefix (zwave)"),
                opt(
                    "gateway_name",
                    "text",
                    "The Name in its MQTT settings (learned, or tried as zwave-js-ui)",
                ),
                opt(
                    "writes",
                    "flag",
                    "Let writes reach the nodes (off until turned on)",
                ),
            ]),
        ),
        info(
            "chirpstack",
            "ChirpStack (LoRaWAN)",
            "broker",
            false,
            "/lorawan",
            broker_options(vec![
                opt(
                    "application",
                    "text",
                    "One application's id to listen to (all of them)",
                ),
                stale(),
                downlinks(),
            ]),
        ),
        info(
            "ttn",
            "The Things Stack (LoRaWAN)",
            "broker",
            false,
            "/ttn",
            vec![
                opt(
                    "username",
                    "text",
                    "The application's username, such as my-app@ttn",
                ),
                secret(
                    "password",
                    "An API key from the application's MQTT integration page",
                ),
                opt(
                    "application",
                    "text",
                    "The application as its topics name it (the username)",
                ),
                stale(),
                downlinks(),
                opt("client_id", "text", "Its client id at the broker"),
                opt("keep_alive", "number", "Seconds between keep-alives (30)"),
                opt(
                    "tls_ca",
                    "text",
                    "A PEM file of the CAs to trust, when not the system's",
                ),
            ],
        ),
    ]
}

fn downlinks() -> OptionInfo {
    opt(
        "writes",
        "flag",
        "Let writes of lorawan/downlink queue downlinks (off until turned on)",
    )
}

fn stale() -> OptionInfo {
    opt(
        "stale_minutes",
        "number",
        "Mark a device's points uncertain after this many minutes with no uplink (off)",
    )
}
