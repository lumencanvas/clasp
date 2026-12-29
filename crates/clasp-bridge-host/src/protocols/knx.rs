//! KNX building automation over KNXnet/IP.

use super::{choice, info, opt, OptionInfo, ProtocolInfo};

/// The KNX gateway, described.
pub(super) fn info_knx() -> ProtocolInfo {
    info("knx", "KNX", "device", false, "/knx", options())
}

fn options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The group addresses: name, group address and datapoint type (1/2/3 9.001), access; an ETS group address export pastes in",
        ),
        choice(
            "connection",
            &["tunnel", "tcp", "routing"],
            "Tunnelling over UDP (tunnel), over TCP, or routing on the multicast group",
        ),
        opt(
            "writes",
            "flag",
            "Let writes reach the bus (off until turned on)",
        ),
        opt(
            "read_on_start",
            "flag",
            "Ask for every readable group's value once connected (on)",
        ),
        opt(
            "read_gap_ms",
            "number",
            "The wait between those reads, in ms, so the bus is not flooded (50)",
        ),
        opt(
            "individual_address",
            "text",
            "The address routing sends as; a tunnel is given one by its interface (15.15.250)",
        ),
        opt(
            "local_ip",
            "text",
            "This computer's address to use, when it has more than one",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for the interface (5000)",
        ),
    ]
}
